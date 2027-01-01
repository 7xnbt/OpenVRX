//! How a display says when it refreshes.
//!
//! There are three ways, and which one works is up to the driver:
//!
//! 1. Pictures have numbers, and one can wait until a picture is on the display
//!    (`VK_KHR_present_wait`).  That says the most.
//! 2. A fence is set when the display starts over (`VK_EXT_display_control`).
//!    Which picture it shows then follows from when they were finished.
//! 3. The driver lets go of an image when the display shows the next one, so
//!    the moment is measured.  For that every other image has to be on its way,
//!    which costs a refresh of delay when there are three of them.  A desktop
//!    that copies images lets go of them at once, and then nothing is known.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use openvrx_core::time::shared_now_ns;
use openvrx_vulkan::ash::{ext, khr, vk};
use openvrx_vulkan::{Device, Error};

use super::chain::Chain;
use super::locked;
use crate::renderer::output::Refused;

/// The longest that anything here waits, so that its thread notices when it
/// has to end.
pub const PATIENCE: Duration = Duration::from_millis(200);

/// What a display has said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// It has started over at this time.
    Refreshed { at_ns: u64 },
    /// It shows this picture since then.
    Shown { number: u64, at_ns: u64 },
    /// It has let go of what was before this picture, but not when.
    LetGo { number: u64 },
    /// Nothing for now.
    Nothing,
    /// There is nothing to ask it before it gets another picture.
    Idle,
}

/// Listens to a display.
pub trait Refreshes: Send {
    /// Its name, for the log.
    fn name(&self) -> &'static str;

    /// It only says something about pictures it was given.
    fn only_of_pictures(&self) -> bool;

    /// Wait for the next refresh.  `awaited` is the picture that should appear
    /// next, `given` the last one that was handed over.  An error means that this
    /// way doesn't work here.
    fn wait(&mut self, awaited: Option<u64>, given: u64) -> Result<Said, String>;
}

/// The first way.
pub struct PresentWait {
    device: Arc<Device>,
    calls: khr::present_wait::Device,
    chain: Arc<Mutex<Chain>>,
}

impl PresentWait {
    /// `None` when the driver doesn't have it.
    pub fn new(device: &Arc<Device>, chain: &Arc<Mutex<Chain>>) -> Option<Self> {
        let calls = || khr::present_wait::Device::new(device.instance().raw(), device.raw());
        locked(chain).is_numbered().then(|| Self { device: Arc::clone(device), calls: calls(), chain: Arc::clone(chain) })
    }
}

impl Refreshes for PresentWait {
    fn name(&self) -> &'static str {
        "waiting for pictures by their numbers"
    }

    fn only_of_pictures(&self) -> bool {
        true
    }

    fn wait(&mut self, awaited: Option<u64>, given: u64) -> Result<Said, String> {
        let (Some(number), Some(raw)) = (awaited, locked(&self.chain).raw()) else { return Ok(Said::Idle) };
        // SAFETY: the images of a chain whose pictures have numbers are made once,
        // and stay as long as this holds on to it.
        newest_shown(number, given, |number, longest| {
            match self.device.noted(unsafe { self.calls.wait_for_present(raw, number, longest.as_nanos() as u64) }) {
                // The second means that new images would suit the display better.
                Ok(()) | Err(vk::Result::SUBOPTIMAL_KHR) => Ok(true),
                Err(vk::Result::TIMEOUT) => Ok(false),
                Err(error) => Err(format!("{error:?}")),
            }
        })
    }
}

/// Wait for a picture.  A desktop may leave some out, and this thread may be held
/// up: then the display is further already.  `is_shown` waits for a picture that
/// long, or for one after it.
fn newest_shown(awaited: u64, given: u64, is_shown: impl Fn(u64, Duration) -> Result<bool, String>) -> Result<Said, String> {
    if !is_shown(awaited, PATIENCE)? {
        return Ok(Said::Nothing);
    }
    let at_ns = shared_now_ns();
    let mut number = awaited;
    while number < given && is_shown(number + 1, Duration::ZERO)? {
        number += 1;
    }
    Ok(Said::Shown { number, at_ns })
}

/// The second way, for a panel that Vulkan controls itself.
pub struct FirstPixel {
    device: Arc<Device>,
    register: vk::PFN_vkRegisterDisplayEventEXT,
    display: vk::DisplayKHR,
    /// The images are on the display, which has to stay with them.
    _chain: Arc<Mutex<Chain>>,
    failed: u32,
}

/// Right after a display was switched on, a driver may not know its refreshes
/// yet.
const FAILURES: u32 = 10;

impl FirstPixel {
    /// `None` when the driver doesn't have it.
    ///
    /// # Safety
    /// `display` belongs to the device's card, and is what the chain is on.
    pub unsafe fn new(device: &Arc<Device>, display: vk::DisplayKHR, chain: &Arc<Mutex<Chain>>) -> Option<Self> {
        device.has(ext::display_control::NAME).then(|| {
            let calls = ext::display_control::Device::new(device.instance().raw(), device.raw());
            let register = calls.fp().register_display_event_ext;
            Self { device: Arc::clone(device), register, display, _chain: Arc::clone(chain), failed: 0 }
        })
    }
}

impl Refreshes for FirstPixel {
    fn name(&self) -> &'static str {
        "fences at the first pixel"
    }

    fn only_of_pictures(&self) -> bool {
        false
    }

    fn wait(&mut self, _: Option<u64>, _: u64) -> Result<Said, String> {
        let event = vk::DisplayEventInfoEXT::default().display_event(vk::DisplayEventTypeEXT::FIRST_PIXEL_OUT);
        let raw = self.device.raw();
        // SAFETY: the structure and the fence outlive the calls, and nobody else
        // has the fence.
        let waited = unsafe {
            let mut fence = vk::Fence::null();
            match self.device.noted((self.register)(raw.handle(), self.display, &event, std::ptr::null(), &mut fence).result()) {
                Err(error) => Err(error),
                Ok(()) => {
                    let waited = self.device.noted(raw.wait_for_fences(&[fence], true, PATIENCE.as_nanos() as u64));
                    raw.destroy_fence(fence, None);
                    waited
                }
            }
        };
        match waited {
            Ok(()) => {
                self.failed = 0;
                Ok(Said::Refreshed { at_ns: shared_now_ns() })
            }
            Err(vk::Result::TIMEOUT) => Ok(Said::Nothing),
            Err(_) if self.failed < FAILURES => {
                self.failed += 1;
                std::thread::sleep(Duration::from_millis(20));
                Ok(Said::Nothing)
            }
            Err(error) => Err(format!("{error:?}")),
        }
    }
}

/// How often the third way looks.
const LOOK: Duration = Duration::from_micros(200);

/// What the third way needs of the images.
pub trait Images: Send {
    /// One waits to be drawn to.
    fn has_image(&self) -> bool;
    /// Take one if there is one now.
    fn take(&self) -> Result<bool, Refused>;
}

impl Images for Arc<Mutex<Chain>> {
    fn has_image(&self) -> bool {
        locked(self).has_image()
    }

    fn take(&self) -> Result<bool, Refused> {
        locked(self).take()
    }
}

/// The third way.  It takes the images itself: the frame loop draws to the one
/// it has got.
pub struct Measured<I> {
    images: I,
    /// Refreshes by which pictures appear later than planned.
    behind: u64,
}

/// Refreshes by which pictures appear later than planned when the refreshes are
/// measured with so many images: one is on the display, one is drawn to, and the
/// others wait.
pub fn measured_behind(images: u32) -> u32 {
    images.saturating_sub(2)
}

impl<I: Images> Measured<I> {
    pub fn new(images: I, count: u32) -> Self {
        Self { images, behind: u64::from(measured_behind(count)) }
    }
}

impl<I: Images> Refreshes for Measured<I> {
    fn name(&self) -> &'static str {
        "measuring when images are let go of"
    }

    fn only_of_pictures(&self) -> bool {
        true
    }

    fn wait(&mut self, _: Option<u64>, given: u64) -> Result<Said, String> {
        if self.images.has_image() {
            return Ok(Said::Idle);
        }
        let start = std::time::Instant::now();
        let mut waited = false;
        while start.elapsed() < PATIENCE {
            if self.images.take().map_err(|refused| refused.problem)? {
                // Nothing was given meanwhile: the frame loop had no image.
                let shown = given.checked_sub(self.behind).filter(|number| *number > 0);
                return Ok(match shown {
                    // One that was free already says nothing about when.
                    Some(number) if !waited => Said::LetGo { number },
                    Some(number) => Said::Shown { number, at_ns: shared_now_ns() },
                    None => Said::Nothing,
                });
            }
            waited = true;
            std::thread::sleep(LOOK);
        }
        Ok(Said::Nothing)
    }
}

/// So that callers can turn both kinds of errors into words.
impl From<String> for Refused {
    fn from(problem: String) -> Self {
        Self::for_now(problem)
    }
}

/// Switch a panel on or off, as far as its driver does that.
///
/// # Safety
/// `display` belongs to the device's card, and this program has it.
pub unsafe fn power(device: &Device, display: vk::DisplayKHR, on: bool) {
    if !device.has(ext::display_control::NAME) {
        return;
    }
    let calls = ext::display_control::Device::new(device.instance().raw(), device.raw());
    let state = if on { vk::DisplayPowerStateEXT::ON } else { vk::DisplayPowerStateEXT::OFF };
    let wanted = vk::DisplayPowerInfoEXT::default().power_state(state);
    if let Err(result) = (calls.fp().display_power_control_ext)(device.raw().handle(), display, &wanted).result() {
        // Showing pictures switches it on as well, and it goes dark when
        // whoever lent it takes it back.
        let error = Error::Vulkan { what: "switching the panel", result };
        tracing::debug!(%error, on, "the driver doesn't switch the panel");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A display that lets go of an image after it was asked so many times.
    struct Fake {
        holds: AtomicU32,
        refuses: bool,
        has: bool,
    }

    impl Images for Arc<Fake> {
        fn has_image(&self) -> bool {
            self.has
        }

        fn take(&self) -> Result<bool, Refused> {
            if self.refuses {
                return Err(Refused::for_now("gone"));
            }
            Ok(self.holds.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_err())
        }
    }

    fn measured(holds: u32, count: u32) -> Measured<Arc<Fake>> {
        Measured::new(Arc::new(Fake { holds: AtomicU32::new(holds), refuses: false, has: false }), count)
    }

    #[test]
    fn a_refresh_is_measured_only_when_an_image_had_to_be_waited_for() {
        assert_eq!(measured(0, 2).wait(None, 5), Ok(Said::LetGo { number: 5 }));
        assert!(matches!(measured(3, 2).wait(None, 5), Ok(Said::Shown { number: 5, .. })));
        // With three images, one waits behind the one that appears.
        assert!(matches!(measured(3, 3).wait(None, 5), Ok(Said::Shown { number: 4, .. })));
        assert_eq!(measured(3, 3).wait(None, 1), Ok(Said::Nothing), "that was the black one from the beginning");
        assert_eq!(measured(u32::MAX, 2).wait(None, 5), Ok(Said::Nothing), "it ends without one");
    }

    #[test]
    fn the_newest_picture_on_the_display_counts() {
        let on_display = |shown: u64| move |number: u64, _: Duration| Ok(number <= shown);
        assert_eq!(newest_shown(3, 5, on_display(2)), Ok(Said::Nothing));
        assert!(matches!(newest_shown(3, 5, on_display(3)), Ok(Said::Shown { number: 3, .. })));
        assert!(matches!(newest_shown(3, 5, on_display(4)), Ok(Said::Shown { number: 4, .. })), "the desktop has left one out");
        assert!(matches!(newest_shown(3, 5, on_display(9)), Ok(Said::Shown { number: 5, .. })), "nobody asks for one that wasn't given");
        assert_eq!(newest_shown(3, 5, |_, _| Err("gone".into())), Err("gone".into()));
    }

    #[test]
    fn nothing_is_taken_while_an_image_waits_for_its_picture() {
        let fake = Arc::new(Fake { holds: AtomicU32::new(7), refuses: false, has: true });
        assert_eq!(Measured::new(Arc::clone(&fake), 2).wait(None, 5), Ok(Said::Idle));
        assert_eq!(fake.holds.load(Ordering::Relaxed), 7);
        let gone = Fake { holds: AtomicU32::new(0), refuses: true, has: false };
        assert_eq!(Measured::new(Arc::new(gone), 2).wait(None, 5), Err("gone".into()));
    }
}
