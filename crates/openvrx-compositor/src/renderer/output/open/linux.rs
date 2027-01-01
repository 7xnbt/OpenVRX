//! The ways to a display that Linux has.

use openvrx_config::OutputChoice;
use openvrx_core::display::{DisplayGeometry, HeadsetOutput};

use super::linux::session::{not_found, Findings};
use super::linux::{card_of, Cover, Panel, Window};
use super::{choice, Output, Refused, Wanted};
use crate::gpu::{self, Card, Gpu};

pub use super::linux::{OF_DEVICE, OF_INSTANCE};

/// What calls drivers that show pictures themselves.  Nothing does on Linux yet.
#[derive(Default)]
pub struct Runners;

/// Open the output that fits.  `Ok(None)` when the user wants none.  May take a
/// while, so it isn't called in the frame loop.
pub fn open(gpu: &Gpu, wanted: &Wanted, _runners: &mut Runners) -> Result<Option<Box<dyn Output>>, Refused> {
    let (headset, geometry) = (&wanted.headset, &wanted.geometry);
    let panel = [geometry.window.width, geometry.window.height];
    Ok(Some(match &wanted.choice {
        OutputChoice::Nothing => return Ok(None),
        OutputChoice::Window => Box::new(Window::open(gpu, headset, panel)?),
        OutputChoice::Monitor(name) => Box::new(Cover::open_named(gpu, name)?),
        OutputChoice::Automatic => match &wanted.output {
            HeadsetOutput::Display if !geometry.real => Box::new(Window::open(gpu, headset, panel)?),
            HeadsetOutput::Display => own_panel(gpu, headset, geometry)?,
            HeadsetOutput::DriverDirect(_) | HeadsetOutput::Virtual(_) => {
                return Err(Refused::for_good(format!(
                    "The driver of the {headset} wants to show the pictures itself, which isn't available on Linux yet. Programs run, and \
                     the VR View shows what they draw."
                )))
            }
        },
    }))
}

/// The headset's own display, whichever way it is reached.
fn own_panel(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry) -> Result<Box<dyn Output>, Refused> {
    // The first way fills it in, and is always tried first.
    let findings = std::cell::RefCell::new(Findings::default());
    let lent = || {
        let panel = Panel::open_for(gpu, headset, geometry, &mut findings.borrow_mut())?;
        Ok(panel.map(|panel| Box::new(panel) as Box<dyn Output>))
    };
    let covered = || Ok(Cover::open_for(gpu, headset, geometry)?.map(|cover| Box::new(cover) as Box<dyn Output>));
    let ways: Vec<choice::Way<'_, Box<dyn Output>>> =
        vec![("a display that the desktop lends", Box::new(lent)), ("a monitor of the desktop", Box::new(covered))];
    choice::first_that_opens(ways, || {
        let vendors = gpu::cards().map(|cards| cards.iter().map(|card| card.vendor).collect());
        findings.borrow_mut().vendors = vendors.unwrap_or_default();
        not_found(headset, &findings.borrow())
    })
}

/// The graphics card the compositor should draw on for the headset's panel, when
/// that is another one than the card of `gpu`.  Only looks; nothing is taken.
/// `None` also when it can't be told.
///
/// A panel shows only pictures of the card it is plugged into.
pub fn better_card(gpu: &Gpu, wanted: &Wanted) -> Option<Card> {
    let its_panel = matches!((&wanted.choice, &wanted.output), (OutputChoice::Automatic, HeadsetOutput::Display)) && wanted.geometry.real;
    if !its_panel {
        return None;
    }
    let file = card_of(&wanted.geometry)?;
    if gpu.device.card().display_file == Some(file) {
        return None;
    }
    let cards = gpu::cards().inspect_err(|error| tracing::debug!(%error, "the graphics cards can't be listed")).ok()?;
    cards.into_iter().find(|card| card.displays == Some(file) && card.luid != gpu.luid)
}
