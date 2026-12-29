//! What the program around the host tells the bridge, and hears of it.

use openvrx_core::device::DeviceClass;
use openvrx_tracking::bridge::{Disagreement, Known, Lost, Movement};

/// How the lighthouse device is fixed to the headset, as far as is known.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeCalibration {
    /// Where the headset is as seen from the device, how much later the
    /// device's poses are, and how sure that is.
    pub known: Known,
    /// The tracking system of the headset it was made with
    /// (`Prop_TrackingSystemName`).  It counts for no other.
    pub headset_system: String,
    /// How far the poses were off, in millimetres.
    pub error_mm: f64,
    /// The same for their rotation, in degrees.
    pub error_degrees: f64,
}

/// What the user chose.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BridgeSettings {
    /// Whether it is on.
    pub enabled: bool,
    /// Serial number of the device that is fixed to the headset.
    pub device: Option<String>,
    /// How that is fixed.
    pub calibration: Option<BridgeCalibration>,
}

/// A device that can be fixed to the headset.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeDevice {
    /// Its serial number.
    pub serial: String,
    /// Its model, or its kind when the driver doesn't say.
    pub name: String,
    /// A controller or a tracker.
    pub class: DeviceClass,
    /// Whether it is on.
    pub connected: bool,
}

/// What the bridge does.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeState {
    /// It is off.
    Off,
    /// It is on, but nobody said which device is fixed to the headset.
    NeedsDevice,
    /// It finds out how the device is fixed, while the user moves.
    Calibrating {
        /// From 0 to 1.
        progress: f32,
        /// The movements that would help.
        missing: Vec<Movement>,
        /// What isn't tracked, so that it can't go on.
        waiting_for: Option<Lost>,
    },
    /// It hasn't seen the headset and the device together yet since it was
    /// turned on.  The devices are where their driver says.
    LiningUp {
        /// What isn't tracked, if that is why.
        waiting_for: Option<Lost>,
    },
    /// The rooms are lined up, and kept so.
    Working,
    /// One of the two isn't tracked.  The devices stay lined up as they were.
    Holding {
        /// Which one.
        lost: Lost,
    },
    /// Base stations track the headset itself, so there is nothing to do.
    NotNeeded,
    /// Another driver that runs does the same, so it does nothing.
    OtherDriver {
        /// Its name.
        driver: String,
    },
}

/// Everything there is to know about the bridge.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeStatus {
    /// What it does.
    pub state: BridgeState,
    /// What the user chose, with the calibration as it was last reported.
    pub settings: BridgeSettings,
    /// Whether that calibration counts for the headset there is now.
    pub is_for_this_headset: bool,
    /// The devices that could be fixed to the headset.
    pub devices: Vec<BridgeDevice>,
    /// How far the two are off each other, while both are tracked.
    pub disagreement: Option<Disagreement>,
    /// Why the calibration gives nothing so far, or isn't used any more.
    pub problem: Option<String>,
}

/// Why the bridge can't be turned on or calibrated, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BridgeRefusal {
    /// There is no headset.
    #[error("There is no headset. Connect it first.")]
    NoHeadset,
    /// The headset is tracked by base stations.
    #[error("Base stations track this headset itself. It needs no headset tracker.")]
    LighthouseHeadset,
    /// A driver that does the same runs.
    #[error("The driver {0} already lines up the base stations with the headset. Turn that driver off first.")]
    OtherDriver(String),
    /// Base stations track no such device.
    #[error("There is no controller or tracker {0} that base stations track.")]
    UnknownDevice(String),
    /// It is off.
    #[error("{0} is off. Turn it on first.")]
    NotConnected(String),
}
