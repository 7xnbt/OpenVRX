//! VR hardware that is plugged into the PC.
//!
//! [`HardwareWatcher`] notices headsets, wired and Bluetooth controllers,
//! wired trackers and radio receivers when they are connected, before any
//! driver runs. For each it knows the product, the SteamVR driver that runs it,
//! and for a headset how its display can be reached. [`explain`] says in words
//! for the user what that means and what to do when something is missing.
//!
//! ```no_run
//! # fn main() -> Result<(), openvrx_hardware::HardwareError> {
//! let watcher = openvrx_hardware::HardwareWatcher::start(Vec::new(), |change| {
//!     for item in &change.appeared {
//!         println!("{}", openvrx_hardware::explain(item).text);
//!     }
//! })?;
//! for headset in watcher.report().headsets() {
//!     println!("{} ({})", headset.name, headset.key);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # How a look at the PC works
//!
//! 1. Windows or Linux lists its USB devices and the input devices that are
//!    connected by Bluetooth.
//! 2. Devices in the same housing become one product. A table has the numbers
//!    of the known ones, each with its source; other devices count when an
//!    installed driver claims them.
//! 3. Each product gets the driver that claims it, or the name of the one that
//!    is missing.
//! 4. Each headset gets its display, if it's clear which one that is. A display
//!    never decides which headset is there, because the name it gives itself can
//!    be changed, and people do that.
//!
//! Everything is only read. Nothing here changes a display, a driver, or the
//! direct mode that can hide a headset's display from Windows.
//!
//! On Linux `connectors` also tells where on which graphics card a headset's
//! display is, for whoever draws on it, and [`HardwareItem::blocked`] says when
//! the user isn't allowed to use a headset.
//!
//! [`HardwareItem::blocked`]: openvrx_core::hardware::HardwareItem::blocked
//!
//! # What it can't see
//!
//! * A headset whose display is hidden by AMD's or Intel's graphics driver.
//!   Only NVIDIA's is asked. Such a display counts as missing.
//! * On Linux, a headset's display that neither says it's one nor is in the
//!   table. It counts as missing.
//! * Headsets that aren't connected to this PC, such as a Quest on Wi-Fi, and
//!   controllers behind a radio receiver. Their drivers know about them.

mod drivers;
mod edid;
mod identify;
mod ids;
#[cfg(not(windows))]
mod linux;
mod panel;
mod pending;
mod products;
mod scan;
mod state;
mod watcher;
#[cfg(windows)]
mod windows;
mod words;

#[cfg(test)]
mod testing;

#[cfg(not(windows))]
use linux as system;
#[cfg(windows)]
use windows as system;

pub use drivers::KnownDriver;
#[cfg(not(windows))]
pub use linux::{connector_of, connector_with, connectors, Card, Connector, ConnectorError, DeviceNumber, PciAddress};
pub use state::HardwareChange;
pub use watcher::HardwareWatcher;
pub use words::{explain, Explanation};

/// Whether a VR program should find a headset, decided the way SteamVR's
/// `VR_IsHmdPresent` decides it before its server runs: a headset of the
/// product table, or one that an installed driver names by its USB numbers,
/// is plugged in; or an installed driver says it is for every headset
/// (`*.*`), as drivers that stream to wireless headsets do.  SteamVR's
/// `null` driver, which is off unless someone turns it on, doesn't count.
pub fn headset_is_present(installed: Vec<KnownDriver>) -> std::io::Result<bool> {
    let drivers = drivers::Drivers::new(installed);
    let for_any = drivers
        .usable
        .iter()
        .any(|driver| !driver.name.eq_ignore_ascii_case("null") && driver.hmd_presence.iter().any(|p| p.trim() == "*.*"));
    if for_any {
        return Ok(true);
    }
    let mut state = state::State::new(drivers);
    let change = state.look(&mut system::OneLook::default(), state::How::default())?;
    Ok(change.is_some_and(|change| change.report.headsets().next().is_some()))
}

/// Why the hardware can't be watched.
#[derive(Debug, thiserror::Error)]
pub enum HardwareError {
    /// The system didn't say which devices there are.
    #[error("{system} can't list the devices that are plugged in: {0}", system = words::SYSTEM)]
    Devices(std::io::Error),
    /// The thread that watches isn't running.
    #[error("the thread that watches the hardware didn't start: {0}")]
    Thread(std::io::Error),
}
