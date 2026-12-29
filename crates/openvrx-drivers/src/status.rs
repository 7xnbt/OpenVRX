//! What the program around the host hears about drivers.

use std::path::PathBuf;

use openvrx_core::device::DeviceId;

use crate::find::DriverSource;

/// Something a driver did that concerns the whole program.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// A driver started, stopped or failed; see
    /// [`DriverHost::drivers`](crate::DriverHost::drivers).
    StateChanged {
        /// The driver.
        driver: String,
    },
    /// A driver wants OpenVRX to start again, for instance because it
    /// changed something that only counts after that.
    RestartRequested {
        /// The driver.
        driver: String,
        /// Why, in the driver's words.
        reason: String,
        /// A program that should run in between; may be empty.
        executable: String,
        /// Its arguments.
        arguments: String,
        /// The folder it should run in.
        folder: String,
    },
    /// A driver wants OpenVRX to end.
    QuitRequested {
        /// The driver.
        driver: String,
    },
    /// The headset's IPD knob or slider was moved: its driver reports another
    /// distance between the lenses than before.  It is the headset's own
    /// distance, also while the user's IPD override stands in for it; the
    /// first value a headset reports isn't a move.
    HeadsetIpd {
        /// The new distance in metres.
        metres: f32,
    },
    /// The headset tracker is calibrated, or better than before, and that is
    /// used from now on.
    /// The settings are to be kept, and given to
    /// [`DriverHost::set_bridge`](crate::DriverHost::set_bridge) at the next
    /// start.
    BridgeCalibrated {
        /// The settings with the new calibration, turned on.
        settings: crate::bridge::BridgeSettings,
    },
    /// Steam Link's driver is ready for a headset to connect, and has filed
    /// how to reach it under `/steam/vr_connection_ready`.  SteamVR's server
    /// hands that to the Steam client, which tells the headset; without its
    /// own channel to Steam it opens `steam://vr_connection_ready/` with the
    /// text after it, as [`crate::steam::hand_to_steam`] does.  The text
    /// holds a key for the connection: it isn't to be logged.
    SteamLinkReady {
        /// The driver.
        driver: String,
        /// What it filed.
        connection: String,
    },
    /// A driver reported something about a device that applications may want
    /// to know (`VendorSpecificEvent`).
    DeviceEvent {
        /// The driver.
        driver: String,
        /// The device.
        device: DeviceId,
        /// `EVREventType`.
        event: u32,
        /// `VREvent_Data_t`.
        data: [u8; 48],
    },
}

/// Where a driver is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverState {
    /// It isn't loaded.
    Stopped,
    /// It's waiting for its turn; drivers are started one after the other.
    Waiting,
    /// It's getting ready.  Some take many seconds.
    Starting,
    /// It's running.
    Running,
    /// It's ending.
    Stopping,
    /// It ended because of a problem.
    Failed,
}

/// What can be told about a driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverStatus {
    /// Its name.
    pub name: String,
    /// Its folder.
    pub root: PathBuf,
    /// Who installed it.
    pub source: DriverSource,
    /// It has no code to load.
    pub resource_only: bool,
    /// Where it is in its life.
    pub state: DriverState,
    /// The same in words, with the reason when something went wrong.
    pub message: String,
    /// The interfaces it says it was built with.  Empty before it has been
    /// loaded.
    pub interfaces: Vec<String>,
    /// The interfaces it asked for that OpenVRX doesn't have.  Many drivers
    /// ask for some they can do without.
    pub refused_interfaces: Vec<String>,
    /// It was to start again, but something still uses its library since the
    /// last time.  It can start after a restart of the runtime.
    pub needs_restart: bool,
    /// How many devices it has.
    pub device_count: usize,
}

impl DriverStatus {
    /// Whether the driver's code is running.
    pub fn loaded(&self) -> bool {
        matches!(self.state, DriverState::Starting | DriverState::Running | DriverState::Stopping)
    }
}
