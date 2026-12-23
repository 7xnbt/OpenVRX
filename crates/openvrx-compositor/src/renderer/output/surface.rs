//! The images of a window, and the display's reports about them.

use std::collections::VecDeque;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use openvrx_core::time::performance_counter_to_ns;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HANDLE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{ID3D11Fence, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_FENCE_FLAG_NONE};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;

use super::host::Host;
use super::queue::Stopwatch;
use super::{Feedback, Refused, Shown};
use crate::gpu::Gpu;
use crate::renderer::paint::tools::target_view;
use crate::renderer::paint::{Canvas, Painter};
use crate::timing::{Recent, Vsync};

/// Images of the window.  One is on the display, one on its way there, and
/// one is drawn to.
const BUFFERS: u32 = 3;
/// Pictures that can be on their way at the same time.
pub const DEEPEST: u32 = BUFFERS - 1;
/// Pictures that show how long the way to the display usually is.
const JUDGED: usize = 90;
const FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

/// A window's images.  They are made when the first picture is drawn, because
/// DXGI uses the device's context for that, which belongs to whoever draws.
pub struct Surface {
    /// Pictures are shown at the display's refreshes, in order; otherwise
    /// each one replaces the last whenever the desktop is put together.
    synced: bool,
    images: Option<Images>,
    /// Pictures handed over, with the time of the refresh each was meant for.
    handed: VecDeque<(u32, u64)>,
    way: Way,
    reported_ns: u64,
    /// Refreshes and pictures the display had counted at the last report.
    counted: Option<(u32, u32)>,
}

/// How long pictures take to the display.
///
/// A display that gets them directly shows them at the refresh they are meant
/// for.  When Windows puts the desktop together first, every one of them
/// appears a refresh or two later.  That is the way they go, and only what
/// takes longer than the others is late.  One that is quicker once in a while
/// doesn't make the others late: a quarter of them has to be.
pub(super) struct Way {
    /// Refreshes by which the last ones appeared later than planned.
    delays: Recent,
}

impl Way {
    pub fn new() -> Self {
        Self { delays: Recent::new(JUDGED) }
    }

    /// A picture meant for `planned_ns` appeared at `shown_ns`.  Says whether
    /// that was later than usual.
    pub fn took(&mut self, planned_ns: u64, shown_ns: u64, period_ns: u64) -> bool {
        let delay = (shown_ns.saturating_sub(planned_ns) + period_ns / 2) / period_ns.max(1);
        self.delays.push(delay);
        delay > u64::from(self.usual())
    }

    /// Refreshes by which every picture appears later than planned.
    fn usual(&self) -> u32 {
        self.delays.lower_quarter().unwrap_or(0).min(u64::from(u32::MAX)) as u32
    }
}

struct Images {
    swapchain: IDXGISwapChain3,
    size: [u32; 2],
    /// Counts the pictures there is room for.
    room: OwnedHandle,
    /// As many of them were taken off that count already.
    free: u32,
    watch: Option<Watch>,
}

/// Measures how long the card takes for the pictures.
struct Watch {
    gpu: Gpu,
    fence: ID3D11Fence,
    number: u64,
    stopwatch: Stopwatch,
}

impl Watch {
    fn new(gpu: &Gpu) -> std::result::Result<Self, String> {
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: plain COM call; the result is checked.
        unsafe { gpu.device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence) }.map_err(|e| e.to_string())?;
        let fence = fence.ok_or("the graphics driver made no fence")?;
        let stopwatch = Stopwatch::new(fence.clone()).map_err(|e| e.to_string())?;
        Ok(Self { gpu: gpu.clone(), fence, number: 0, stopwatch })
    }
}

impl Images {
    fn new(gpu: &Gpu, window: HWND, size: [u32; 2], synced: bool) -> Result<Self> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size[0],
            Height: size[1],
            // The images of such a swapchain can't be `_SRGB`; they are
            // drawn to through a view that is.
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: FLAGS.0 as u32,
            ..Default::default()
        };
        // SAFETY: plain COM calls whose results are checked; the waitable
        // handle belongs to whoever asked for it.
        unsafe {
            let factory: IDXGIFactory2 = gpu.device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let swapchain: IDXGISwapChain3 = factory.CreateSwapChainForHwnd(&gpu.device, window, &desc, None, None)?.cast()?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES)?;
            // How many of them may wait is up to `present`.
            swapchain.SetMaximumFrameLatency(DEEPEST)?;
            let room = OwnedHandle::from_raw_handle(swapchain.GetFrameLatencyWaitableObject().0);
            let watch = synced.then(|| Watch::new(gpu)).and_then(|made| {
                made.inspect_err(|e| tracing::warn!("nobody can tell when pictures are ready ({e}); some may come late")).ok()
            });
            Ok(Self { swapchain, size, room, free: 0, watch })
        }
    }

    /// Follow the window to another size.
    fn resize(&mut self, size: [u32; 2]) -> Result<()> {
        if size != self.size {
            // SAFETY: plain COM call; nobody holds one of the old images,
            // because views of them only live as long as `draw`.
            unsafe { self.swapchain.ResizeBuffers(0, size[0], size[1], DXGI_FORMAT_UNKNOWN, FLAGS)? };
            self.size = size;
        }
        Ok(())
    }
}

impl Surface {
    /// For a window that will be drawn to.
    pub fn new(synced: bool) -> Self {
        Self { synced, images: None, handed: VecDeque::new(), way: Way::new(), reported_ns: 0, counted: None }
    }

    /// Draw the panel's picture into the window.
    pub fn draw(&mut self, host: &Host, painter: &Painter, canvas: &Canvas) -> Result<()> {
        let size = host.size();
        // A minimized window has no room for a picture.
        let wanted = if size.contains(&0) { self.images.as_ref().map_or([1; 2], |i| i.size) } else { size };
        if self.images.is_none() {
            self.images = Some(Images::new(painter.gpu(), host.window(), wanted, self.synced)?);
        }
        let Some(images) = &mut self.images else { return Ok(()) };
        images.resize(wanted)?;
        // SAFETY: plain COM calls; the result is checked.
        let target: ID3D11RenderTargetView = unsafe {
            let image: ID3D11Texture2D = images.swapchain.GetBuffer(0)?;
            target_view(painter.gpu(), &image, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?
        };
        painter.show(canvas, &target, images.size)
    }

    /// Hand the picture over, without ever waiting, if there are fewer than
    /// `under_way` on their way.
    pub fn present(&mut self, vsync: Vsync, under_way: u32) -> std::result::Result<Shown, Refused> {
        let Some(images) = &mut self.images else { return Ok(Shown::Busy) };
        // SAFETY: the handle lives as long as `images`.
        while images.free < DEEPEST && unsafe { WaitForSingleObject(HANDLE(images.room.as_raw_handle()), 0) } == WAIT_OBJECT_0 {
            images.free += 1;
        }
        // Every picture that waits longer than it has to is a refresh older
        // when it is seen.  On the desktop nothing waits, the newer picture
        // replaces the older.
        let most = if self.synced { under_way.min(DEEPEST) } else { DEEPEST };
        if DEEPEST - images.free >= most {
            return Ok(Shown::Busy);
        }
        if let Some(watch) = &mut images.watch {
            watch.number += 1;
            // SAFETY: plain COM call on the thread that draws.  What is shown
            // next is sent to the card together with this.
            unsafe { watch.gpu.context.Signal(&watch.fence, watch.number)? };
        }
        // SAFETY: plain COM call on the thread that draws.
        let result = unsafe { images.swapchain.Present(u32::from(self.synced), DXGI_PRESENT_DO_NOT_WAIT) };
        if result == DXGI_ERROR_WAS_STILL_DRAWING {
            return Ok(Shown::Busy);
        }
        result.ok()?;
        images.free -= 1;
        if let Some(watch) = &images.watch {
            watch.stopwatch.start(watch.number);
        }
        if self.synced {
            // SAFETY: plain COM call.  Without the number, nobody can tell
            // later whether this picture was late; the next one will do.
            if let Ok(count) = unsafe { images.swapchain.GetLastPresentCount() } {
                if self.handed.len() == 16 {
                    self.handed.pop_front();
                }
                self.handed.push_back((count, vsync.time_ns));
            }
        }
        Ok(Shown::Yes)
    }

    /// The newest refresh the display has reported, and whether the last
    /// picture it has shown was late.
    pub fn feedback(&mut self, period_ns: u64) -> Option<Feedback> {
        let images = self.images.as_ref()?;
        let mut report = DXGI_FRAME_STATISTICS::default();
        // Right after something changed there are no reports for a while;
        // the next ones are as good.
        // SAFETY: plain COM call that fills in the struct.
        unsafe { images.swapchain.GetFrameStatistics(&mut report) }.ok()?;
        if report.SyncQPCTime <= 0 {
            return None;
        }
        let vsync_ns = performance_counter_to_ns(report.SyncQPCTime);
        if vsync_ns <= self.reported_ns {
            return None;
        }
        self.reported_ns = vsync_ns;
        let mut late = false;
        while self.handed.front().is_some_and(|(count, _)| *count <= report.PresentCount) {
            let Some((count, planned_ns)) = self.handed.pop_front() else { break };
            if count == report.PresentCount {
                // The report is about the last refresh there was; the picture
                // appeared at that one or at one before.
                let since = u64::from(report.SyncRefreshCount.saturating_sub(report.PresentRefreshCount)) * period_ns;
                late = self.way.took(planned_ns, vsync_ns.saturating_sub(since), period_ns);
            }
        }
        let counted = (report.SyncRefreshCount, report.PresentCount);
        let repeated = self.counted.replace(counted).map(|last| repeated(last, counted));
        let way_ns = images.watch.as_ref().and_then(|watch| watch.stopwatch.take());
        Some(Feedback { vsync_ns: Some(vsync_ns), late, behind: self.way.usual(), way_ns, repeated, mistimed: u32::from(late), ..Feedback::default() })
    }
}

/// Refreshes between two reports that brought no new picture.  Both count the
/// refreshes, and the pictures that were shown.
fn repeated(last: (u32, u32), now: (u32, u32)) -> u32 {
    let (refreshes, pictures) = (now.0.wrapping_sub(last.0), now.1.wrapping_sub(last.1));
    // The counts start over when the display changes.
    if refreshes < u32::MAX / 2 {
        refreshes.saturating_sub(pictures)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: u64 = 10_000_000;

    /// Judge pictures that appear so many refreshes later than planned.
    fn judge(way: &mut Way, delays: &[u64]) -> Vec<bool> {
        // The times that are reported are never quite the planned ones.
        delays.iter().zip([0, 300_000, 900_000].iter().cycle()).map(|(d, off)| way.took(7 * PERIOD, (7 + d) * PERIOD + off, PERIOD)).collect()
    }

    #[test]
    fn a_long_way_to_the_display_is_no_delay() {
        let mut way = Way::new();
        assert_eq!(way.usual(), 0);
        assert_eq!(judge(&mut way, &[1, 1, 1, 2, 1]), [false, false, false, true, false]);
        assert_eq!(way.usual(), 1);
        // A direct way is noticed as soon as a quarter of them took it.
        assert_eq!(judge(&mut way, &[0, 0, 0, 1]), [false, false, false, true]);
        assert_eq!(way.usual(), 0);
        // So are pictures that appear a little early.
        assert!(!way.took(7 * PERIOD, 7 * PERIOD - 100_000, PERIOD));
    }

    #[test]
    fn refreshes_without_a_new_picture_are_counted() {
        assert_eq!(repeated((100, 7), (101, 8)), 0);
        assert_eq!(repeated((100, 7), (103, 8)), 2);
        assert_eq!(repeated((u32::MAX, 7), (1, 7)), 2);
        assert_eq!(repeated((100, 7), (3, 1)), 0, "it was another display");
    }

    #[test]
    fn a_picture_that_is_quicker_than_the_others_does_not_make_them_late() {
        for seldom in [200, 80, 40, 10] {
            let mut way = Way::new();
            let delays: Vec<u64> = (1..=2000).map(|n| u64::from(n % seldom != 0)).collect();
            assert!(!judge(&mut way, &delays).contains(&true), "one in {seldom}");
            assert_eq!((way.usual(), judge(&mut way, &[2])), (1, vec![true]), "one in {seldom}");
        }
    }

    #[test]
    fn a_way_that_stays_longer_becomes_the_usual_one() {
        let mut way = Way::new();
        judge(&mut way, &[0; JUDGED]);
        let late = judge(&mut way, &[2; JUDGED]);
        let noticed = late.iter().position(|late| !late).expect("it becomes the usual one");
        assert!((JUDGED / 2..JUDGED).contains(&noticed) && !late[noticed..].contains(&true), "{noticed}");
        assert_eq!(way.usual(), 2);
    }
}
