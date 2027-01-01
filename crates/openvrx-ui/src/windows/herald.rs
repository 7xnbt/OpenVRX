//! For the windows that show pictures from the runtime, the VR View and the
//! headset's camera: they are drawn again when there is another picture, and
//! hardly ever otherwise.  Drawing them takes the card's time, which a game
//! needs, and a frame of one draws them all.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use egui::{Context, ViewportId};
use openvrx_ipc::shared::{MirrorBlock, SharedBlock};

use super::WindowKind;
use crate::platform;

/// How often the thread that waits for a new image looks for it.  What it is
/// late by shows as an uneven movement.
const LOOK: Duration = Duration::from_millis(1);
/// How soon after the last one it begins to look, of the time between two.
const REST: f64 = 0.6;
/// egui draws twice when it is asked to draw at once, and once when it is
/// asked to draw soon.
const ONCE: Duration = Duration::from_millis(1);

/// How often a window without a new picture is drawn, in seconds.  Each time it
/// asks for pictures again: the runtime stops making them when nobody has for
/// half a second.  One that nobody sees looks as often whether it is seen again.
pub const WAITING_S: f64 = 0.25;

/// Has the windows drawn again when another image has been supplied, and only
/// then.
pub struct Herald {
    stop: Arc<AtomicBool>,
    /// Images per second that are asked for.
    fps: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Herald {
    /// For the windows of `ctx`.  Who starts it then looks at the newest image,
    /// so that one isn't told.
    pub fn of(block: &Arc<SharedBlock<MirrorBlock>>, ctx: &Context) -> std::io::Result<Self> {
        let ctx = ctx.clone();
        Self::start(Arc::clone(block), move || ctx.request_repaint_after_for(ONCE, ViewportId::ROOT))
    }

    fn start(block: Arc<SharedBlock<MirrorBlock>>, new: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let fps = Arc::new(AtomicU32::new(60));
        let asked = Arc::clone(&fps);
        let mut seen = block.newest_number();
        let wait = move || {
            while !stopped.load(Ordering::Acquire) {
                let newest = block.newest_number();
                let another = newest != seen;
                if another {
                    seen = newest;
                    new();
                }
                let rest = Duration::from_secs_f64(REST / f64::from(asked.load(Ordering::Relaxed).max(1)));
                std::thread::sleep(if another { rest.max(LOOK) } else { LOOK });
            }
        };
        let thread = std::thread::Builder::new().name("new pictures".into()).spawn(wait)?;
        Ok(Self { stop, fps, thread: Some(thread) })
    }

    /// How many images a second are asked for.
    pub fn set_rate(&self, fps: u32) {
        self.fps.store(fps, Ordering::Relaxed);
    }
}

impl Drop for Herald {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.thread.take().is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("the thread that waits for new pictures has panicked");
        }
    }
}

/// Whether another window covers one, as a game's on the desktop may.
#[derive(Default)]
pub struct Cover {
    /// When it was looked, and what was seen.
    looked: Option<(f64, bool)>,
}

impl Cover {
    /// Whether nothing of the window can be seen.
    pub fn hides(&mut self, window: WindowKind, now: f64) -> bool {
        self.hides_titled(window.title(), now, WAITING_S * 0.8)
    }

    /// The same for the window with this title.  What was seen counts for
    /// `lasts` seconds.
    pub fn hides_titled(&mut self, title: &str, now: f64, lasts: f64) -> bool {
        match self.looked {
            Some((at, hidden)) if (0.0..lasts).contains(&(now - at)) => hidden,
            _ => self.looked.insert((now, platform::own_window_is_covered(title))).1,
        }
    }

    /// One that was looked for at this time and found.
    #[cfg(test)]
    pub fn found(now: f64) -> Self {
        Self { looked: Some((now, true)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_are_drawn_again_for_a_new_image_and_not_without() {
        let name = format!("Local\\OpenVRX.Test.Herald.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let told = Arc::new(AtomicU32::new(0));
        let teller = Arc::clone(&told);
        let view = Arc::new(SharedBlock::open(&name, true).unwrap());
        let herald = Herald::start(view, move || _ = teller.fetch_add(1, Ordering::AcqRel)).unwrap();
        for number in 1..=3 {
            let time = openvrx_core::time::shared_now_ns();
            assert!(MirrorBlock::publish(&block, 4, 2, time, |pixels| pixels.fill(90)));
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while told.load(Ordering::Acquire) < number {
                assert!(std::time::Instant::now() < deadline, "image {number} isn't told");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        std::thread::sleep(Duration::from_millis(100));
        drop(herald);
        assert_eq!(told.load(Ordering::Acquire), 3, "once for each");
    }
}
