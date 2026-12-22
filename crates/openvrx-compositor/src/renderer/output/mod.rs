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
//! Without any of them the compositor still runs: programs get their tickets,
//! and the VR View shows what the headset would.

mod choice;
mod driver_direct;
mod errands;
#[cfg(test)]
pub mod fakes;
#[cfg(test)]
pub use monitor::tests::first_monitor;
mod host;
mod monitor;
mod nvidia_direct;
mod reserved;
mod shared;
mod surface;
#[cfg(test)]
mod tests;
mod virtual_display;
mod window;

use std::sync::Arc;

use openvrx_config::OutputChoice;
use openvrx_core::display::{DisplayGeometry, HeadsetDisplay, HeadsetOutput};
use openvrx_ipc::shared::Placement;

use super::paint::{Canvas, Painter};
use crate::gpu::{self, Card, Gpu, Vendor};
use crate::timing::Vsync;

pub use errands::Runners;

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
}

impl Refused {
    /// Nothing changes until the user changes something.
    pub fn for_good(problem: impl Into<String>) -> Self {
        Self { problem: problem.into(), retry: false }
    }

    /// It is worth another try.
    pub fn for_now(problem: impl Into<String>) -> Self {
        Self { problem: problem.into(), retry: true }
    }

    /// The panel is there, but not in the size its driver asks for.  One that
    /// is still waking up or changing its mode gets it a moment later.
    fn no_mode(headset: &str, [width, height]: [u32; 2]) -> Self {
        Self::for_now(format!("The display of the {headset} has no mode with {width} x {height} pixels, which its driver asks for."))
    }

    /// The headset's driver hasn't come back from a call.
    fn silent(headset: &str) -> Self {
        Self::for_now(format!(
            "The driver of the {headset} doesn't answer, so the headset gets no pictures. Programs run, and the VR View shows what they draw. \
             If this doesn't change by itself, restart OpenVRX."
        ))
    }
}

impl From<windows::core::Error> for Refused {
    fn from(error: windows::core::Error) -> Self {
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
}

/// What a picture was drawn for.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    /// The refresh it is for.
    pub vsync: Vsync,
    /// When it lights up.
    pub lights_up_ns: u64,
    /// Where the head is then, in the tracking space.
    pub head: Placement,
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

/// Open the output that fits.  `Ok(None)` when the user wants none.  May take
/// a while, so it isn't called in the frame loop.
pub fn open(gpu: &Gpu, wanted: &Wanted, runners: &mut Runners) -> Result<Option<Box<dyn Output>>, Refused> {
    let geometry = &wanted.geometry;
    let panel = [geometry.window.width, geometry.window.height];
    Ok(Some(match &wanted.choice {
        OutputChoice::Nothing => return Ok(None),
        OutputChoice::Window => Box::new(window::Window::open(&wanted.headset, panel)?),
        OutputChoice::Monitor(name) => Box::new(monitor::Monitor::open_named(name)?),
        OutputChoice::Automatic => match &wanted.output {
            HeadsetOutput::Display if !geometry.real => Box::new(window::Window::open(&wanted.headset, panel)?),
            HeadsetOutput::Display => own_panel(gpu, &wanted.headset, geometry)?,
            HeadsetOutput::DriverDirect(driver) => Box::new(driver_direct::DriverDirect::open(gpu, wanted, driver, runners)?),
            HeadsetOutput::Virtual(driver) => Box::new(virtual_display::Virtual::open(gpu, wanted, driver, runners)?),
        },
    }))
}

/// The headset's own display, whichever way it is reached.
fn own_panel(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry) -> Result<Box<dyn Output>, Refused> {
    fn boxed<T: Output + 'static>(found: Option<T>) -> Option<Box<dyn Output>> {
        found.map(|output| Box::new(output) as Box<dyn Output>)
    }
    let ways: Vec<choice::Way<'_, Box<dyn Output>>> = vec![
        ("Windows' interface for headsets", Box::new(|| reserved::Reserved::open_for(gpu, headset, geometry).map(boxed))),
        ("NVIDIA's direct mode", Box::new(|| nvidia_direct::NvidiaDirect::open_for(gpu, headset, geometry).map(boxed))),
        ("the desktop", Box::new(|| monitor::Monitor::open_for(geometry).map(boxed))),
    ];
    choice::first_that_opens(ways, || {
        let vendors = gpu::cards().map(|cards| cards.iter().map(|card| card.vendor).collect::<Vec<_>>());
        choice::not_found(headset, &vendors.unwrap_or_default())
    })
}

/// The graphics card the compositor should draw on for the headset's panel,
/// when that is another one than the card of `gpu`.  Only looks; nothing is
/// taken.  `None` also when it can't be told.
pub fn better_card(gpu: &Gpu, wanted: &Wanted) -> Option<Card> {
    let geometry = &wanted.geometry;
    let panel = matches!(wanted.choice, OutputChoice::Automatic) && matches!(wanted.output, HeadsetOutput::Display) && geometry.real;
    if !panel {
        return None;
    }
    let cards = gpu::cards().inspect_err(|e| tracing::debug!("Windows doesn't list the graphics cards: {e}")).ok()?;
    // Microsoft's software renderer isn't listed: it is only used when no card
    // works.
    let unlisted = || Card { luid: gpu.luid, name: gpu.name.clone(), vendor: gpu.vendor, memory: 0 };
    let current = cards.iter().find(|card| card.luid == gpu.luid).cloned().unwrap_or_else(unlisted);
    let looked = |found: Result<Option<u64>, Refused>| found.inspect_err(|e| tracing::debug!("{}", e.problem)).ok().flatten();
    let seen = looked(reserved::Reserved::adapter_of(geometry))
        .map(choice::Seen::Reserved)
        .or_else(|| (current.vendor != Vendor::Nvidia && nvidia_direct::NvidiaDirect::keeps(geometry)).then_some(choice::Seen::NvidiaDirect))
        .or_else(|| looked(monitor::Monitor::adapter_of(geometry)).map(choice::Seen::Monitor));
    choice::card_instead_of(&current, seen, &cards).cloned()
}
