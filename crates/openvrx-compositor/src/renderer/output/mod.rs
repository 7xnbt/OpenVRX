//! Where the picture goes.
//!
//! * [`window`]: a window on the desktop, for a simulated headset and for
//!   testing,
//! * [`reserved`]: on the panel itself, when Windows keeps it for headsets,
//!   on any maker's graphics card,
//! * [`nvidia_direct`]: on the panel itself, when NVIDIA's driver hides it
//!   from Windows,
//! * [`monitor`]: full screen on the monitor Windows shows for the headset
//!   (extended mode), on any maker's graphics card,
//! * [`driver_direct`]: to a driver that shows the images of the eyes itself,
//! * [`virtual_display`]: to a driver that passes the finished picture on.
//!
//! [`choice`] says in which order the ways to a panel are tried, and on which
//! graphics card the compositor has to draw for them.
//!
//! `open` has the ways of one system.  Those above are Windows'; `linux` has the
//! others: a window, a monitor of the desktop, and the headset's own display,
//! which the desktop lends to the compositor.
//!
//! Without any of them the compositor still runs: programs get their tickets,
//! and the VR View shows what the headset would.

mod choice;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod driver_direct;
#[cfg(windows)]
mod errands;
#[cfg(all(test, windows))]
pub mod fakes;
#[cfg(all(test, windows))]
pub use monitor::tests::first_monitor;
#[cfg(windows)]
mod host;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod monitor;
#[cfg(windows)]
mod nvidia_direct;
#[cfg_attr(windows, path = "open/windows.rs")]
#[cfg_attr(target_os = "linux", path = "open/linux.rs")]
mod open;
mod queue;
#[cfg(all(test, windows))]
mod race;
#[cfg(windows)]
mod reserved;
#[cfg(windows)]
mod scanout;
#[cfg(windows)]
mod shared;
#[cfg(windows)]
mod surface;
#[cfg(all(test, windows))]
mod tests;
#[cfg(windows)]
mod virtual_display;
mod way;
#[cfg(windows)]
mod window;

use std::sync::Arc;

use openvrx_config::OutputChoice;
use openvrx_core::display::{DisplayGeometry, HeadsetDisplay, HeadsetOutput};
use openvrx_ipc::shared::Placement;

use super::backend::Error;
use super::paint::{Canvas, Painter};
use crate::gpu::{Card, Rank};
use crate::timing::{Given, Vsync};

#[cfg(windows)]
pub use errands::Runners;
pub use open::{better_card, open};
#[cfg(target_os = "linux")]
pub use linux::{connectors, describe_session};
#[cfg(target_os = "linux")]
pub use open::{Runners, OF_DEVICE, OF_INSTANCE};

/// What became of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// It is on its way to the display.
    Yes,
    /// The display hasn't taken the last one yet, so there was no room for
    /// it.
    Busy,
}

/// Why an output can't be used (any more).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// What is wrong, in words for the user.
    pub problem: String,
    /// It may work later without anybody changing a setting.
    pub retry: bool,
    /// It would work if the compositor drew on this graphics card.
    pub card: Option<Card>,
}

impl Refused {
    /// Nothing changes until the user changes something.
    pub fn for_good(problem: impl Into<String>) -> Self {
        Self { problem: problem.into(), retry: false, card: None }
    }

    /// It is worth another try.
    pub fn for_now(problem: impl Into<String>) -> Self {
        Self { problem: problem.into(), retry: true, card: None }
    }

    /// The same, but it works on that graphics card.
    fn but_on(self, card: Option<Card>) -> Self {
        Self { card, ..self }
    }

    /// The panel is there, but not in the size its driver asks for.  One that
    /// is still waking up or changing its mode gets it a moment later.
    fn no_mode(headset: &str, [width, height]: [u32; 2]) -> Self {
        Self::for_now(format!("The display of the {headset} has no mode with {width} x {height} pixels, which its driver asks for."))
    }

    /// The headset's driver hasn't come back from a call.
    #[cfg(windows)]
    fn silent(headset: &str) -> Self {
        Self::for_now(format!(
            "The driver of the {headset} doesn't answer, so the headset gets no pictures. Programs run, and the VR View shows what they draw. \
             If this doesn't change by itself, restart OpenVRX."
        ))
    }
}

impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        Self::for_now(format!("the graphics driver refused to show the picture: {error}"))
    }
}

/// What a display says about its refreshes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Feedback {
    /// A refresh happened at this time, on the shared clock.
    pub vsync_ns: Option<u64>,
    /// A picture appeared at a later refresh than the others do.
    pub late: bool,
    /// Refreshes by which every picture appears later than the one it was
    /// drawn for.  That is how it is when Windows puts the desktop together
    /// first instead of handing the pictures to the display directly.
    pub behind: u32,
    /// How long a picture took from [`Output::present`] until the display
    /// could show it: the longest since the last time, `None` when no
    /// picture has got there or the output can't tell.
    pub way_ns: Option<u64>,
    /// Refreshes since the last time that showed the same picture as the one
    /// before; `None` when the output can't tell.
    pub repeated: Option<u32>,
    /// Pictures since the last time that were shown at another refresh than the
    /// others are ([`Self::behind`]): the head was somewhere else than they
    /// were drawn for.
    pub mistimed: u32,
    /// The longest call since the last time that gave the display's driver a
    /// picture; `None` when there was none or the output doesn't measure it.
    pub call_ns: Option<u64>,
    /// When the driver was given a picture that came too late for its refresh.
    /// The newest since the last time, if there was one and the output knows.
    pub late_given: Option<Given>,
}

/// What a picture was drawn for.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    /// The refresh it is for.
    pub vsync: Vsync,
    /// When it lights up.
    // Only drivers that show pictures themselves ask, and none does on Linux yet.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub lights_up_ns: u64,
    /// Where the head is then, in the tracking space.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub head: Placement,
    /// Pictures that may be on their way at the same time, this one included:
    /// one, or as many as [`Output::deepest`] allows while the graphics card is
    /// too busy to get one to the display within a refresh.
    pub under_way: u32,
}

/// The refresh rates of modes, each once and in order.  Two that differ by
/// less than a tenth are the same one, written down in two ways.
fn distinct_rates(rates: impl IntoIterator<Item = f64>) -> Vec<f32> {
    let mut rates: Vec<f32> = rates.into_iter().map(|hz| hz as f32).filter(|hz| hz.is_finite() && *hz > 1.0).collect();
    rates.sort_unstable_by(f32::total_cmp);
    rates.dedup_by(|a, b| *a - *b < 0.1);
    rates
}

/// A place the picture goes to.  Only the frame loop uses it, and nothing
/// here may make that wait.
pub trait Output: Send {
    /// What it is, in words for the user.
    fn name(&self) -> String;

    /// Time between two of its refreshes, when that isn't up to the headset's
    /// driver.
    fn refresh_ns(&self) -> Option<u64> {
        None
    }

    /// Every refresh rate the display could run at in this size, when that is
    /// known.  Another one is used the next time it is opened.
    fn rates(&self) -> Vec<f32> {
        Vec::new()
    }

    /// It turns the pictures itself, from the head pose they were drawn for
    /// to where the head is when they light up.
    fn turns_pictures(&self) -> bool {
        false
    }

    /// The most pictures it can have on their way at the same time, each for a
    /// refresh of its own.
    fn deepest(&self) -> u32 {
        1
    }

    /// The rank on the graphics card the process may have while this is open.
    /// The highest is for a panel, whose refreshes wait for nobody.
    fn rank(&self) -> Rank {
        Rank::High
    }

    /// Draw the finished eye images where they have to go.
    fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused>;

    /// Hand the picture over.
    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused>;

    /// What the display has said since the last call, if it says anything.
    /// `period_ns` is the time between two refreshes.
    fn feedback(&mut self, period_ns: u64) -> Option<Feedback>;
}

/// What the output has to fit.
#[derive(Clone)]
pub struct Wanted {
    /// The user's choice.
    pub choice: OutputChoice,
    /// The headset's name.
    pub headset: String,
    /// Its display.
    pub display: Arc<dyn HeadsetDisplay>,
    /// How its driver takes pictures.
    pub output: HeadsetOutput,
    /// What its display looks like.
    pub geometry: Arc<DisplayGeometry>,
}
