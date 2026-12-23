//! What the headset shows, for others: the VR View on the desktop, and the
//! textures programs can open.
//!
//! The VR View gets its picture through shared memory, so it has to come back
//! from the graphics card.  Nothing waits for that: the card copies it into
//! memory the processor can read, some refreshes later it is there, and a
//! thread of its own puts it into the shared block.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use openvrx_ipc::shared::{MirrorBlock, MirrorRequest, SharedBlock, MIRROR_LEFT, MIRROR_MAX_HEIGHT, MIRROR_MAX_WIDTH, MIRROR_RIGHT};
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11RenderTargetView, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use super::paint::targets::Image;
use super::paint::tools::{missing, target_view};
use super::paint::{Canvas, Painter};
use crate::gpu::Gpu;

/// Pictures that can be on their way back at the same time.
const SLOTS: usize = 3;
/// Fastest the VR View gets pictures, whatever it asks for.
const MOST_FPS: u32 = 240;

/// A texture programs have opened, with what an eye sees.
#[derive(Clone)]
pub struct MirrorTarget {
    texture: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    size: [u32; 2],
}

impl MirrorTarget {
    /// For a texture of `R8G8B8A8`, typeless.  May be called on any thread.
    pub fn new(gpu: &Gpu, texture: &ID3D11Texture2D, size: [u32; 2]) -> Result<Self> {
        Ok(Self { texture: texture.clone(), target: target_view(gpu, texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?, size })
    }

    /// Bring it up to date.
    pub fn update(&self, painter: &Painter, image: &Image) -> Result<()> {
        if self.size == image.size {
            // SAFETY: plain COM call on the context of this thread, between
            // two textures of the same size and format.
            unsafe { painter.gpu().context.CopyResource(&self.texture, &image.texture) };
            return Ok(());
        }
        // The display's resolution was changed since a program opened it.
        painter.copy(image, [0.0, 0.0, 1.0, 1.0], &self.target, [0.0, 0.0, self.size[0] as f32, self.size[1] as f32])
    }
}

/// A picture the processor can read by now.
struct Parcel {
    /// Keeps the memory alive that `data` points to.
    _texture: ID3D11Texture2D,
    data: *const u8,
    pitch: usize,
    size: [u32; 2],
    slot: usize,
    shown_ns: u64,
    /// Where to say that it was copied.
    done: Sender<usize>,
}

// SAFETY: the pointer is to memory that stays mapped until `done` was told,
// and that only the thread reads that gets this.
unsafe impl Send for Parcel {}

/// Copies finished pictures into the shared block.
pub struct Courier {
    parcels: Option<Sender<Parcel>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Courier {
    /// Start it.
    pub fn start(block: Arc<SharedBlock<MirrorBlock>>) -> std::io::Result<Self> {
        let (parcels, received) = channel::<Parcel>();
        let thread = std::thread::Builder::new().name("compositor-view".into()).spawn(move || {
            let block: &MirrorBlock = &block;
            for parcel in received {
                let [width, height] = parcel.size;
                let row = width as usize * 4;
                // A picture nobody has room for is left out; the next one
                // comes soon.
                block.publish(width, height, parcel.shown_ns, |rgba| {
                    for (y, into) in rgba.chunks_exact_mut(row).enumerate() {
                        // SAFETY: the mapped picture has `height` rows of
                        // `pitch` bytes, at least `row` of which are pixels.
                        let from = unsafe { std::slice::from_raw_parts(parcel.data.add(y * parcel.pitch), row) };
                        into.copy_from_slice(from);
                    }
                });
                // Nobody waits any more when the viewer has changed its
                // size; the texture goes with the parcel then.
                let _ = parcel.done.send(parcel.slot);
            }
        })?;
        Ok(Self { parcels: Some(parcels), thread: Some(thread) })
    }
}

impl Drop for Courier {
    fn drop(&mut self) {
        self.parcels = None;
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("the thread that supplies the VR View has failed");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    /// The card copies a picture into it.
    Drawn {
        shown_ns: u64,
    },
    /// The courier reads it.
    Read,
}

/// Pictures of one size on their way to the VR View.
struct Ring {
    size: [u32; 2],
    small: Image,
    slots: [(ID3D11Texture2D, Slot); SLOTS],
    next: usize,
    oldest: usize,
    done: Receiver<usize>,
    sender: Sender<usize>,
}

impl Ring {
    fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let staging = || {
            let mut texture = None;
            // SAFETY: plain COM call; the result is checked.
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
            texture.ok_or_else(missing)
        };
        let (sender, done) = channel();
        Ok(Self {
            size,
            small: Image::new(gpu, size)?,
            slots: [(staging()?, Slot::Free), (staging()?, Slot::Free), (staging()?, Slot::Free)],
            next: 0,
            oldest: 0,
            done,
            sender,
        })
    }
}

/// The VR View's side of the frame loop.
#[derive(Default)]
pub struct View {
    ring: Option<Ring>,
    due_ns: u64,
}

impl View {
    /// What the VR View wants to see at this refresh, if anything.
    pub fn wanted(&mut self, block: &MirrorBlock, now_ns: u64, refresh_ns: u64) -> Option<MirrorRequest> {
        let Some(request) = block.wanted(now_ns) else {
            self.ring = None;
            return None;
        };
        // Half a refresh early is closer than half a refresh late.
        (now_ns + refresh_ns / 2 >= self.due_ns).then_some(request)
    }

    /// Draw the picture it wants and send it on its way.
    pub fn draw(&mut self, painter: &Painter, canvas: &Canvas, request: MirrorRequest, now_ns: u64) -> Result<()> {
        let first = if request.view == MIRROR_RIGHT { 1 } else { 0 };
        let size = supplied(request, canvas.eye(first).size);
        if self.ring.as_ref().is_none_or(|r| r.size != size) {
            // Pictures that are still on their way are for the old size.
            self.ring = None;
            self.ring = Some(Ring::new(painter.gpu(), size)?);
        }
        let Some(ring) = &mut self.ring else { return Ok(()) };
        if ring.slots[ring.next].1 != Slot::Free {
            return Ok(());
        }
        let [width, height] = size.map(|s| s as f32);
        let eyes = match request.view {
            MIRROR_LEFT => vec![(0, [0.0, 0.0, width, height])],
            MIRROR_RIGHT => vec![(1, [0.0, 0.0, width, height])],
            _ => {
                let half = (size[0] / 2) as f32;
                vec![(0, [0.0, 0.0, half, height]), (1, [half, 0.0, width - half, height])]
            }
        };
        for (eye, into) in eyes {
            let image = canvas.eye(eye);
            painter.copy(image, cropped(image.size, [into[2], into[3]]), &ring.small.target, into)?;
        }
        let slot = &mut ring.slots[ring.next];
        // SAFETY: plain COM call on the context of this thread, between two
        // textures of the same size and format.
        unsafe { painter.gpu().context.CopyResource(&slot.0, &ring.small.texture) };
        slot.1 = Slot::Drawn { shown_ns: now_ns };
        ring.next = (ring.next + 1) % SLOTS;
        self.due_ns = now_ns + 1_000_000_000 / u64::from(request.fps.clamp(1, MOST_FPS));
        Ok(())
    }

    /// Pass on what has come back.  Returns whether more is on its way.
    pub fn collect(&mut self, gpu: &Gpu, courier: &Courier) -> bool {
        let Some(ring) = &mut self.ring else { return false };
        while let Ok(slot) = ring.done.try_recv() {
            // SAFETY: plain COM call on the context of this thread; the
            // courier doesn't read it any more.
            unsafe { gpu.context.Unmap(&ring.slots[slot].0, 0) };
            ring.slots[slot].1 = Slot::Free;
        }
        while let Slot::Drawn { shown_ns } = ring.slots[ring.oldest].1 {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            let (texture, state) = &mut ring.slots[ring.oldest];
            // SAFETY: plain COM call on the context of this thread.  It
            // fails while the picture isn't there yet, and on a lost device,
            // which the loop finds out by itself.
            let there = unsafe { gpu.context.Map(&*texture, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut mapped)) };
            if there.is_err() {
                break;
            }
            *state = Slot::Read;
            let parcel = Parcel {
                _texture: texture.clone(),
                data: mapped.pData.cast::<u8>(),
                pitch: mapped.RowPitch as usize,
                size: ring.size,
                slot: ring.oldest,
                shown_ns,
                done: ring.sender.clone(),
            };
            if let Some(parcels) = &courier.parcels {
                // The courier only stops after the frame loop has.
                let _ = parcels.send(parcel);
            }
            ring.oldest = (ring.oldest + 1) % SLOTS;
        }
        ring.slots.iter().any(|(_, state)| *state != Slot::Free)
    }
}

/// The size of the picture for a viewer, when an eye sees `image`.  It has the
/// shape the viewer asked for, but no more pixels than there are: the viewer
/// enlarges it as well as the card would, and every pixel has to come back
/// from the card while a game needs it.
fn supplied(request: MirrorRequest, image: [u32; 2]) -> [u32; 2] {
    let wanted = [request.width.max(1) as f32, request.height.max(1) as f32];
    let eyes = if matches!(request.view, MIRROR_LEFT | MIRROR_RIGHT) { 1.0 } else { 2.0 };
    let into = [wanted[0] / eyes, wanted[1]];
    let seen = cropped(image, into)[2] * image[0] as f32;
    let room = (MIRROR_MAX_WIDTH as f32 / wanted[0]).min(MIRROR_MAX_HEIGHT as f32 / wanted[1]);
    let scale = (seen / into[0]).min(room).min(1.0);
    let side = |side: f32, most: usize| ((side * scale).round() as u32).clamp(1, most as u32);
    [side(wanted[0], MIRROR_MAX_WIDTH), side(wanted[1], MIRROR_MAX_HEIGHT)]
}

/// The largest part from the middle of an image that fills a rectangle of
/// another shape, as u, v, width and height.
fn cropped(image: [u32; 2], into: [f32; 2]) -> [f32; 4] {
    let image = image.map(|s| s.max(1) as f32);
    let shape = (into[0].max(1.0) / into[1].max(1.0)) / (image[0] / image[1]);
    let (width, height) = if shape < 1.0 { (shape, 1.0) } else { (1.0, 1.0 / shape) };
    [(1.0 - width) / 2.0, (1.0 - height) / 2.0, width, height]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_more_pixels_come_back_than_there_are() {
        let ask = |view, width, height| supplied(MirrorRequest { view, width, height, fps: 45 }, [1512, 1680]);
        // A maximized window shows the middle of the eye.
        assert_eq!(ask(MIRROR_RIGHT, 1920, 1080), [1512, 851]);
        assert_eq!(ask(MIRROR_LEFT, 800, 600), [800, 600], "a small one gets what it shows");
        assert_eq!(ask(MIRROR_LEFT, 1000, 5000), [240, 1200], "the shared memory has no more room, and the shape stays");
        assert_eq!(ask(0, 1920, 1080), [1920, 1080], "side by side both fit");
        assert_eq!(supplied(MirrorRequest { view: MIRROR_LEFT, width: 0, height: 0, fps: 45 }, [0, 0]), [1, 1]);
    }

    #[test]
    fn the_middle_is_kept_when_the_shape_differs() {
        assert_eq!(cropped([100, 100], [50.0, 50.0]), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(cropped([100, 100], [200.0, 100.0]), [0.0, 0.25, 1.0, 0.5]);
        assert_eq!(cropped([100, 200], [100.0, 100.0]), [0.0, 0.25, 1.0, 0.5]);
        assert_eq!(cropped([200, 100], [100.0, 100.0]), [0.25, 0.0, 0.5, 1.0]);
        assert!(cropped([0, 0], [0.0, 0.0]).iter().all(|v| v.is_finite()));
    }
}
