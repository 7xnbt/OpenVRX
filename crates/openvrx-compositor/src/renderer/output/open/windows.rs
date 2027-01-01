//! The ways to a display that Windows has.

use openvrx_config::OutputChoice;
use openvrx_core::display::{DisplayGeometry, HeadsetOutput};

use super::{choice, driver_direct, monitor, nvidia_direct, reserved, virtual_display, window, Output, Refused, Runners, Wanted};
use crate::gpu::{self, Card, Gpu, Vendor};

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
        ("the desktop", Box::new(|| monitor::Monitor::open_for(headset, geometry).map(boxed))),
    ];
    choice::first_that_opens(ways, || {
        let vendors = gpu::cards().map(|cards| cards.iter().map(|card| card.vendor).collect::<Vec<_>>());
        choice::not_found(headset, &vendors.unwrap_or_default())
    })
}

/// The graphics card the compositor should draw on for the headset's panel, or
/// for a driver that wants the finished picture on one, when that is another
/// one than the card of `gpu`.  Only looks; nothing is taken.  `None` also when
/// it can't be told.
///
/// Where a driver that shows the pictures itself wants them, its textures tell
/// ([`Refused::card`]).  The card it names doesn't count, as in SteamVR: if that
/// is another one, its textures can't be opened there.
pub fn better_card(gpu: &Gpu, wanted: &Wanted) -> Option<Card> {
    let geometry = &wanted.geometry;
    if !matches!(wanted.choice, OutputChoice::Automatic) {
        return None;
    }
    let asked = match &wanted.output {
        HeadsetOutput::Display if geometry.real => None,
        HeadsetOutput::Display | HeadsetOutput::DriverDirect(_) => return None,
        HeadsetOutput::Virtual(_) => Some(wanted.display.graphics_card()?),
    };
    let cards = gpu::cards().inspect_err(|e| tracing::debug!("Windows doesn't list the graphics cards: {e}")).ok()?;
    // Microsoft's software renderer isn't listed: it is only used when no card
    // works.
    let unlisted = || Card { luid: gpu.luid, name: gpu.name.clone(), vendor: gpu.vendor, memory: 0, made_up: false };
    let current = cards.iter().find(|card| card.luid == gpu.luid).cloned().unwrap_or_else(unlisted);
    if let Some(luid) = asked {
        return choice::card_to_use(&current, choice::Seen::Driver(luid), &cards).cloned();
    }
    let looked = |found: Result<Option<u64>, Refused>| found.inspect_err(|e| tracing::debug!("{}", e.problem)).ok().flatten();
    let seen = looked(reserved::Reserved::adapter_of(geometry))
        .map(choice::Seen::Reserved)
        .or_else(|| (current.vendor != Vendor::Nvidia && nvidia_direct::NvidiaDirect::keeps(geometry)).then_some(choice::Seen::NvidiaDirect))
        .or_else(|| looked(monitor::Monitor::adapter_of(geometry)).map(choice::Seen::Monitor));
    choice::card_instead_of(&current, seen, &cards).cloned()
}
