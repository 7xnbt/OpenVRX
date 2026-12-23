//! Pictures for drivers that pass the finished one on (`IVRVirtualDisplay`),
//! such as those of wireless adapters.
//!
//! They get what the panel would: both eyes, corrected for the lenses, in a
//! texture of the compositor.  There are three of these, because the driver
//! may still be reading the last one while the next is drawn.
//!
//! How the driver opens the texture isn't written down anywhere.  This follows
//! what is known of Valve's example: the old kind of shared handle and a
//! keyed mutex with the key 0.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use openvrx_core::display::VirtualDisplay;
use openvrx_core::time::shared_now_ns;
use windows::Win32::Graphics::Direct3D11::ID3D11RenderTargetView;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::errands::{Errands, Runners, STUCK_NS};
use super::queue::Stopwatch;
use super::shared::{Finish, Guarded};
use super::surface::Way;
use super::{Feedback, Moment, Output, Refused, Shown, Wanted};
use crate::gpu::Gpu;
use crate::renderer::paint::tools::target_view;
use crate::renderer::paint::{Canvas, Painter};

/// The driver may read one and have another one waiting, while the next is
/// drawn to.
const FRAMES: usize = 3;
const DEEPEST: u32 = FRAMES as u32 - 1;

/// A texture the finished picture goes to.
struct Frame {
    image: Guarded,
    target: ID3D11RenderTargetView,
}

/// The driver.
pub struct Virtual {
    headset: String,
    driver: Arc<dyn VirtualDisplay>,
    errands: Errands,
    size: [u32; 2],
    frames: [Frame; FRAMES],
    finish: Finish,
    stopwatch: Stopwatch,
    /// The frame to draw to next.
    next: usize,
    /// There is a finished picture in it.
    drawn: bool,
    /// Pictures handed over so far.
    count: u64,
    /// Those the driver isn't done with, and since when it has the first one.
    under_way: u32,
    waiting_since: Option<u64>,
    /// For the driver's thread.
    sender: Sender<Answer>,
    answers: Receiver<Answer>,
    vsync_ns: Option<u64>,
    /// How many refreshes the driver usually takes, and the pictures since the
    /// last report that took more.
    way: Way,
    late: u32,
    period_ns: u64,
}

/// The driver is done with a picture.
struct Answer {
    /// The refresh it was meant for.
    planned_ns: u64,
    /// When the driver's last refresh was, if it knows: the one that showed the
    /// picture.
    vsync_ns: Option<u64>,
}

impl Virtual {
    /// Make the textures for a headset.
    pub fn open(gpu: &Gpu, wanted: &Wanted, driver: &Arc<dyn VirtualDisplay>, runners: &mut Runners) -> Result<Self, Refused> {
        let size = [wanted.geometry.window.width, wanted.geometry.window.height];
        let address = Arc::as_ptr(driver).cast::<()>() as usize;
        let no_thread = |e: std::io::Error| Refused::for_now(format!("Windows has no thread left for the driver of the {}: {e}", wanted.headset));
        let errands = runners.working_for(address).map_err(no_thread)?.ok_or_else(|| Refused::silent(&wanted.headset))?;
        let frame = || {
            let image = Guarded::new(gpu, size)?;
            let target = target_view(gpu, &image.texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?;
            Ok::<_, windows::core::Error>(Frame { image, target })
        };
        let (sender, answers) = channel();
        let finish = Finish::new(gpu)?;
        Ok(Self {
            headset: wanted.headset.clone(),
            driver: Arc::clone(driver),
            errands,
            size,
            frames: [frame()?, frame()?, frame()?],
            stopwatch: Stopwatch::new(finish.fence().clone()).map_err(no_thread)?,
            finish,
            next: 0,
            drawn: false,
            count: 0,
            under_way: 0,
            waiting_since: None,
            sender,
            answers,
            vsync_ns: None,
            way: Way::new(),
            late: 0,
            period_ns: 0,
        })
    }

    fn listen(&mut self) {
        while let Ok(Answer { planned_ns, vsync_ns }) = self.answers.try_recv() {
            if let Some(at_ns) = vsync_ns.filter(|_| self.period_ns != 0) {
                self.late += u32::from(self.way.took(planned_ns, at_ns, self.period_ns));
            }
            self.under_way -= 1;
            self.waiting_since = (self.under_way > 0).then(shared_now_ns);
            self.vsync_ns = vsync_ns;
        }
    }
}

impl Output for Virtual {
    fn name(&self) -> String {
        format!("The driver of the {}", self.headset)
    }

    fn deepest(&self) -> u32 {
        DEEPEST
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused> {
        self.listen();
        self.drawn = false;
        let frame = &self.frames[self.next];
        // The driver still shows the last ones, or still reads this one.
        if self.under_way >= moment.under_way || !frame.image.take()? {
            return Ok(());
        }
        let drawn = painter.show(canvas, &frame.target, self.size);
        frame.image.give()?;
        drawn?;
        self.drawn = true;
        Ok(())
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        let now_ns = shared_now_ns();
        if !std::mem::take(&mut self.drawn) {
            let stuck = self.waiting_since.is_some_and(|since| now_ns.saturating_sub(since) > STUCK_NS);
            return if stuck { Err(Refused::silent(&self.headset)) } else { Ok(Shown::Busy) };
        }
        let work = self.finish.send()?;
        self.count += 1;
        self.stopwatch.start(work.number());
        self.under_way += 1;
        self.waiting_since = self.waiting_since.or(Some(now_ns));
        let (driver, image, sender) = (Arc::clone(&self.driver), self.frames[self.next].image.clone(), self.sender.clone());
        let (number, planned_ns, vsync_secs) = (self.count, moment.vsync.time_ns, moment.vsync.time_ns as f64 / 1e9);
        self.errands.leave(move || {
            let mut vsync_ns = None;
            // A picture that the card doesn't finish is left out.  A lost
            // device is noticed elsewhere.
            if matches!(work.wait(), Ok(true)) {
                driver.present(image.name(), number, vsync_secs);
                driver.wait_for_present();
                let since = driver.time_since_last_vsync();
                vsync_ns = since.map(|(seconds, _)| (shared_now_ns() as f64 - f64::from(seconds) * 1e9) as u64);
            }
            // Nobody listens any more when the output was closed meanwhile.
            let _ = sender.send(Answer { planned_ns, vsync_ns });
        });
        self.next = (self.next + 1) % FRAMES;
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, period_ns: u64) -> Option<Feedback> {
        self.period_ns = period_ns;
        self.listen();
        let vsync_ns = Some(self.vsync_ns.take()?);
        let mistimed = std::mem::take(&mut self.late);
        Some(Feedback { vsync_ns, late: mistimed > 0, way_ns: self.stopwatch.take(), mistimed, ..Feedback::default() })
    }
}
