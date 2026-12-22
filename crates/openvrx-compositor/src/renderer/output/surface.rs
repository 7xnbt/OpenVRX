//! The images of a window, and the display's reports about them.

use std::collections::VecDeque;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use openvrx_core::time::performance_counter_to_ns;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HANDLE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;

use super::host::Host;
use super::{Feedback, Refused, Shown};
use crate::gpu::Gpu;
use crate::renderer::paint::tools::target_view;
use crate::renderer::paint::{Canvas, Painter};
use crate::timing::{Recent, Vsync};

/// Images of the window.  One is on the display, one on its way there, and
/// one is drawn to.
const BUFFERS: u32 = 3;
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
}

/// How long pictures take to the display.
///
/// A display that gets them directly shows them at the refresh they are meant
/// for.  When Windows puts the desktop together first, every one of them
/// appears a refresh or two later.  That is the way they go, and only what
/// takes longer than the others is late.
struct Way {
    /// Refreshes by which the last ones appeared later than planned.
    delays: Recent,
}

impl Way {
    fn new() -> Self {
        Self { delays: Recent::new(JUDGED) }
    }

    /// A picture meant for `planned_ns` appeared at `shown_ns`.  Says whether
    /// that was later than usual.
    fn took(&mut self, planned_ns: u64, shown_ns: u64, period_ns: u64) -> bool {
        let delay = (shown_ns.saturating_sub(planned_ns) + period_ns / 2) / period_ns.max(1);
        self.delays.push(delay);
        delay > u64::from(self.usual())
    }

    /// Refreshes by which every picture appears later than planned.
    fn usual(&self) -> u32 {
        self.delays.low().unwrap_or(0).min(u64::from(u32::MAX)) as u32
    }
}

struct Images {
    swapchain: IDXGISwapChain3,
    size: [u32; 2],
    /// Set while there is room for another picture.
    room: OwnedHandle,
    has_room: bool,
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
            // One picture waits at most: every further one would be a
            // refresh older when it is seen.  On the desktop nothing waits,
            // the newer picture replaces the older.
            swapchain.SetMaximumFrameLatency(if synced { 1 } else { BUFFERS - 1 })?;
            let room = OwnedHandle::from_raw_handle(swapchain.GetFrameLatencyWaitableObject().0);
            Ok(Self { swapchain, size, room, has_room: false })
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
        Self { synced, images: None, handed: VecDeque::new(), way: Way::new(), reported_ns: 0 }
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

    /// Hand the picture over, without ever waiting.
    pub fn present(&mut self, vsync: Vsync) -> std::result::Result<Shown, Refused> {
        let Some(images) = &mut self.images else { return Ok(Shown::Busy) };
        // SAFETY: the handle lives as long as `images`.  It counts the room
        // in the queue, so it is looked at once per picture.
        images.has_room = images.has_room || unsafe { WaitForSingleObject(HANDLE(images.room.as_raw_handle()), 0) } == WAIT_OBJECT_0;
        if !images.has_room {
            return Ok(Shown::Busy);
        }
        // SAFETY: plain COM call on the thread that draws.
        let result = unsafe { images.swapchain.Present(u32::from(self.synced), DXGI_PRESENT_DO_NOT_WAIT) };
        if result == DXGI_ERROR_WAS_STILL_DRAWING {
            return Ok(Shown::Busy);
        }
        result.ok()?;
        images.has_room = false;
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
        Some(Feedback { vsync_ns: Some(vsync_ns), late, behind: self.way.usual() })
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
        // A direct way is noticed at once.
        assert_eq!(judge(&mut way, &[0, 1]), [false, true]);
        assert_eq!(way.usual(), 0);
        // So are pictures that appear a little early.
        assert!(!way.took(7 * PERIOD, 7 * PERIOD - 100_000, PERIOD));
    }

    #[test]
    fn a_way_that_stays_longer_becomes_the_usual_one() {
        let mut way = Way::new();
        judge(&mut way, &[0; 3]);
        let late = judge(&mut way, &[2; JUDGED]);
        assert!(late[..JUDGED - 1].iter().all(|l| *l));
        assert!(!late[JUDGED - 1]);
        assert_eq!(way.usual(), 2);
    }
}
