//! What the headset shows, for others: the VR View on the desktop, and the
//! textures programs can open.
//!
//! The VR View gets its picture through shared memory, so it has to come back
//! from the graphics card.  Nothing waits for that: the card copies it into
//! memory the processor can read, some refreshes later it is there, and a
//! thread of its own puts it into the shared block.

mod framing;
mod steady;

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use glam::Quat;
use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::shared::{
    MirrorBlock, MirrorRequest, SharedBlock, MIRROR_BOTH, MIRROR_COMBINED, MIRROR_LEFT, MIRROR_MAX_HEIGHT, MIRROR_MAX_WIDTH, MIRROR_RIGHT,
    MIRROR_STEADY, MIRROR_SYMMETRIC,
};
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11RenderTargetView, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use self::framing::{scaled, Eye, Pair, Window};
use self::steady::{middle, Held, Steady, Tuning};
use super::paint::joined::Closeness;
use super::paint::targets::Image;
use super::paint::tools::{missing, target_view};
use super::paint::{Canvas, Painter};
use crate::gpu::Gpu;

/// Pictures that can be on their way back at the same time.
const SLOTS: usize = 3;
/// Fastest the VR View gets pictures, whatever it asks for.
const MOST_FPS: u32 = 240;
/// Longest a picture may wait ([`MirrorRequest::latency_ms`]), and how many wait
/// at the most.
const MOST_LATENCY_MS: u32 = 200;
const MOST_WAITING: u64 = 12;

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

    /// Whether another picture can be sent on its way.
    fn has_room(&self) -> bool {
        self.slots[self.next].1 == Slot::Free
    }
}

/// The VR View's side of the frame loop.
#[derive(Default)]
pub struct View {
    ring: Option<Ring>,
    due_ns: u64,
    /// The eyes of the display it was last drawn for.
    eyes: Option<Known>,
    /// How close things are where both eyes' images meet in one picture.
    closeness: Option<Closeness>,
    steady: Steady,
    /// What the eyes would see without what the viewer doesn't want.
    apart: Option<[Image; 2]>,
    waiting: Waiting,
}

/// The eyes of a display.
struct Known {
    of: Arc<DisplayGeometry>,
    eyes: [Eye; 2],
    pair: Pair,
}

impl Known {
    fn new(geometry: &Arc<DisplayGeometry>) -> Self {
        let eyes = Eye::both(geometry);
        Self { of: Arc::clone(geometry), pair: Pair::new(&eyes), eyes }
    }
}

/// Pictures that are shown later, so that it is known by then where the head
/// goes.
#[derive(Default)]
struct Waiting {
    /// What they were made for: the view, and the size of each eye's image.
    of: (u32, [u32; 2]),
    kept: VecDeque<Kept>,
    /// Images to use again.
    spare: Vec<Image>,
}

struct Kept {
    images: Vec<Image>,
    head: Quat,
    at_ns: u64,
}

/// What the picture is made from.
struct Source<'a> {
    images: Vec<&'a Image>,
    /// Where the head was, and where the camera should look.
    head: Quat,
    goal: Quat,
    at_ns: u64,
}

impl View {
    /// What the VR View wants to see at this refresh, if anything.  Nothing
    /// while all pictures are still on their way: it would be thrown away.
    pub fn wanted(&mut self, block: &MirrorBlock, now_ns: u64, refresh_ns: u64) -> Option<MirrorRequest> {
        let Some(request) = block.wanted(now_ns) else {
            // Nobody looks: nothing of it stays.
            *self = Self::default();
            return None;
        };
        let room = self.ring.as_ref().is_none_or(Ring::has_room);
        // Half a refresh early is closer than half a refresh late.
        (room && now_ns + refresh_ns / 2 >= self.due_ns).then_some(request)
    }

    /// Images for what the headset shows in another way than the VR View, as
    /// large as those of the canvas.
    pub fn apart(&mut self, gpu: &Gpu, size: [u32; 2]) -> Result<&[Image; 2]> {
        if self.apart.as_ref().is_none_or(|images| images[0].size != size) {
            self.apart = None;
        }
        match &mut self.apart {
            Some(images) => Ok(images),
            empty => Ok(empty.insert([Image::new(gpu, size)?, Image::new(gpu, size)?])),
        }
    }

    /// Draw the picture it wants and send it on its way.  `head`: how it was
    /// turned for the canvas' images.  `apart`: the ones of [`Self::apart`] are
    /// to be shown instead.
    pub fn draw(&mut self, painter: &Painter, canvas: &Canvas, request: MirrorRequest, head: Quat, apart: bool, now_ns: u64) -> Result<()> {
        if self.eyes.as_ref().is_none_or(|known| !Arc::ptr_eq(&known.of, &canvas.geometry)) {
            self.eyes = Some(Known::new(&canvas.geometry));
            self.steady.forget();
        }
        let Some(Known { eyes, pair, .. }) = &self.eyes else { return Ok(()) };
        let joined = request.view == MIRROR_BOTH && request.flags & MIRROR_COMBINED != 0;
        if !joined {
            self.closeness = None;
        }
        let seen: &[usize] = match request.view {
            MIRROR_LEFT => &[0],
            MIRROR_RIGHT => &[1],
            _ => &[0, 1],
        };
        // How many pictures there are beside each other.
        let parts = if joined { 1 } else { seen.len() };
        let shape = request.width.max(1) as f32 / parts as f32 / request.height.max(1) as f32;
        let mut windows: Vec<Window> =
            if joined { vec![pair.window(eyes, &request, shape)] } else { seen.iter().map(|eye| eyes[*eye].window(&request, shape)).collect() };
        same_scale(&mut windows);
        let image = canvas.eye(seen[0]).size;
        let edges = windows[0].edges;
        let pixels = edges.width() / eyes[seen[0]].fov.width() * image[0] as f32;
        let size = supplied(&request, parts, edges.width() / edges.height(), pixels);
        if self.ring.as_ref().is_none_or(|r| r.size != size) {
            // Pictures that are still on their way are for the old size.
            self.ring = None;
            self.ring = Some(Ring::new(painter.gpu(), size)?);
        }
        let Some(ring) = &mut self.ring else { return Ok(()) };
        if !ring.has_room() {
            return Ok(());
        }
        let steadied = request.flags & MIRROR_STEADY != 0;
        let latency_ns = if steadied { u64::from(request.latency_ms.min(MOST_LATENCY_MS)) * 1_000_000 } else { 0 };
        // Those that wait take memory, so there are only so many.
        let interval_ns = (1_000_000_000 / u64::from(request.fps.clamp(1, MOST_FPS))).max(latency_ns / MOST_WAITING);
        // Counted on from when it was due, so that there are as many as were
        // asked for, also when the headset doesn't refresh in step with them.
        self.due_ns = if self.due_ns + interval_ns > now_ns { self.due_ns + interval_ns } else { now_ns + interval_ns };

        let images: Vec<&Image> = seen.iter().map(|eye| self.apart.as_ref().filter(|_| apart).map_or(canvas.eye(*eye), |apart| &apart[*eye])).collect();
        let source = if latency_ns == 0 {
            self.waiting = Waiting::default();
            Source { images, head, goal: head, at_ns: now_ns }
        } else {
            // No more texels than the picture has pixels.
            let share = (size[0] as f32 / parts as f32 / pixels).min(1.0);
            let small = image.map(|side| ((side as f32 * share).ceil() as u32).clamp(1, side));
            self.waiting.keep(painter, (request.view, small), &images, head, now_ns)?;
            match self.waiting.next(now_ns, latency_ns) {
                Some(source) => source,
                None => return Ok(()),
            }
        };

        let [width, height] = [size[0] as f32 / parts as f32, size[1] as f32];
        let into = |n: usize| {
            let left = (n as f32 * width).floor();
            [left, 0.0, if n + 1 == parts { size[0] as f32 - left } else { width.floor() }, height]
        };
        let held = if steadied {
            let fits = |turn: Quat, scale: f32| {
                if joined {
                    return pair.holds(eyes, turn * windows[0].plane, scaled(windows[0].edges, scale));
                }
                let mut eyes = seen.iter().map(|eye| &eyes[*eye]).zip(&windows);
                eyes.all(|(eye, window)| eye.holds(eye.cant.inverse() * turn * window.plane, scaled(window.edges, scale)))
            };
            self.steady.follow(source.head, source.goal, source.at_ns, &Tuning::of(&request), fits)
        } else {
            self.steady.forget();
            Held { turn: Quat::IDENTITY, scale: 1.0 }
        };
        let target = &ring.small.target;
        if joined {
            let closeness = match &mut self.closeness {
                Some(closeness) => closeness,
                empty => empty.insert(Closeness::new(painter.gpu())?),
            };
            let (images, window) = ([source.images[0], source.images[1]], &windows[0]);
            let turn = eyes[0].cant.inverse() * held.turn * window.plane;
            painter.joined(images, &pair.eyes, closeness, source.at_ns, turn, scaled(window.edges, held.scale), target, into(0))?;
        }
        for (n, (eye, window)) in seen.iter().map(|eye| &eyes[*eye]).zip(&windows).enumerate().filter(|_| !joined) {
            if !steadied && request.flags & MIRROR_SYMMETRIC == 0 {
                painter.copy(source.images[n], eye.part(window.edges), target, into(n))?;
            } else {
                let turn = eye.cant.inverse() * held.turn * window.plane;
                painter.turned(source.images[n], eye.fov, turn, scaled(window.edges, held.scale), target, into(n))?;
            }
        }
        let slot = &mut ring.slots[ring.next];
        // SAFETY: plain COM call on the context of this thread, between two
        // textures of the same size and format.
        unsafe { painter.gpu().context.CopyResource(&slot.0, &ring.small.texture) };
        slot.1 = Slot::Drawn { shown_ns: now_ns };
        ring.next = (ring.next + 1) % SLOTS;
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

impl Waiting {
    /// Copy what the eyes see now, in this size.
    fn keep(&mut self, painter: &Painter, of: (u32, [u32; 2]), images: &[&Image], head: Quat, at_ns: u64) -> Result<()> {
        if self.of != of {
            *self = Self { of, ..Self::default() };
        }
        let mut copies = Vec::with_capacity(images.len());
        for image in images {
            let copy = match self.spare.pop() {
                Some(copy) => copy,
                None => Image::new(painter.gpu(), of.1)?,
            };
            if copy.size == image.size {
                // SAFETY: plain COM call on the context of this thread, between
                // two textures of the same size and format.
                unsafe { painter.gpu().context.CopyResource(&copy.texture, &image.texture) };
            } else {
                painter.copy(image, [0.0, 0.0, 1.0, 1.0], &copy.target, copy.area())?;
            }
            copies.push(copy);
        }
        self.kept.push_back(Kept { images: copies, head, at_ns });
        Ok(())
    }

    /// The picture whose turn it is, which is the newest that has waited long
    /// enough.
    fn next(&mut self, now_ns: u64, latency_ns: u64) -> Option<Source<'_>> {
        while self.kept.get(1).is_some_and(|kept| kept.at_ns + latency_ns <= now_ns) {
            if let Some(shown) = self.kept.pop_front() {
                self.spare.extend(shown.images);
            }
        }
        let goal = middle(self.kept.iter().map(|kept| kept.head))?;
        let kept = self.kept.front().filter(|kept| kept.at_ns + latency_ns <= now_ns)?;
        Some(Source { images: kept.images.iter().collect(), head: kept.head, goal, at_ns: kept.at_ns })
    }
}

/// Both eyes see everything in the same size.
fn same_scale(windows: &mut [Window]) {
    let least = windows.iter().map(|window| window.edges.height()).fold(f32::INFINITY, f32::min);
    for window in windows {
        window.edges = scaled(window.edges, least / window.edges.height().max(1e-6));
    }
}

/// The size of the picture for a viewer who sees `eyes` side by side, each of
/// this `shape` (width by height) and with so many `pixels` of its image from
/// left to right.  It is as large as there is room for, but has no more pixels
/// than there are: the viewer enlarges it as well as the card would, and every
/// pixel has to come back from the card while a game needs it.
fn supplied(request: &MirrorRequest, eyes: usize, shape: f32, pixels: f32) -> [u32; 2] {
    let wanted = [request.width.max(1) as f32, request.height.max(1) as f32];
    let shape = (shape * eyes as f32).clamp(1e-3, 1e3);
    let whole = if wanted[0] / wanted[1] > shape { [wanted[1] * shape, wanted[1]] } else { [wanted[0], wanted[0] / shape] };
    let room = (MIRROR_MAX_WIDTH as f32 / whole[0]).min(MIRROR_MAX_HEIGHT as f32 / whole[1]);
    let scale = (pixels * eyes as f32 / whole[0]).min(room).min(1.0);
    let side = |side: f32, most: usize| ((side * scale).round() as u32).clamp(1, most as u32);
    [side(whole[0], MIRROR_MAX_WIDTH), side(whole[1], MIRROR_MAX_HEIGHT)]
}

#[cfg(test)]
mod tests;
