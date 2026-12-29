//! What the PC app's device tools ask the runtime: pairing controllers and
//! trackers with the `lighthouse` driver's radio dongles, the base stations
//! (their Bluetooth power management, blinking and channels), which devices
//! need a firmware update, and the headset tracker ([`HeadsetTrackerStatus`]).
//!
//! The runtime does the work because it has the drivers and the devices;
//! the app only shows it.  Everything is one [`Request::Tool`] with a
//! [`ToolRequest`] inside, answered by a [`Response::Tool`] with a
//! [`ToolResponse`], or by [`Response::Error`] with what went wrong.
//!
//! [`Request::Tool`]: crate::Request::Tool
//! [`Response::Tool`]: crate::Response::Tool
//! [`Response::Error`]: crate::Response::Error

use serde::{Deserialize, Serialize};

pub use crate::headset_tracker::{
    HeadMovement, HeadsetTrackerCalibration, HeadsetTrackerDevice, HeadsetTrackerDisagreement, HeadsetTrackerState, HeadsetTrackerStatus, TrackedPart,
};

/// What a device tool asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum ToolRequest {
    /// The `lighthouse` driver's dongles, and how pairing goes.  Answered by
    /// [`ToolResponse::Pairing`].
    Pairing,
    /// Have a dongle wait for a controller or tracker that is in pairing
    /// mode, as SteamVR's "Pair controller" does.  Answered by
    /// [`ToolResponse::Pairing`] once the driver was asked.
    StartPairing {
        /// The dongle's serial.
        dongle: String,
        /// How long it waits.
        seconds: u32,
    },
    /// The base stations: those heard over Bluetooth and those the headset
    /// sees.  Answered by [`ToolResponse::BaseStations`].
    BaseStations,
    /// Listen for base stations over Bluetooth for a few seconds, and
    /// remember those heard.  Answered by [`ToolResponse::BaseStations`].
    ListenForBaseStations,
    /// Wake one base station or put it to rest.  Answered by
    /// [`ToolResponse::BaseStationPower`].
    BaseStationPower {
        /// Its Bluetooth address.
        address: u64,
        /// What it should do.
        power: StationPower,
    },
    /// Make a base station 2.0 blink its light.  Answered by
    /// [`crate::Response::Ok`].
    IdentifyBaseStation {
        /// Its Bluetooth address.
        address: u64,
    },
    /// The channel a base station 2.0 is on.  Answered by
    /// [`ToolResponse::BaseStationChannel`].
    BaseStationChannel {
        /// Its Bluetooth address.
        address: u64,
    },
    /// Put a base station 2.0 on another channel.  Answered by
    /// [`ToolResponse::BaseStationChannel`] with the channel it is on after.
    SetBaseStationChannel {
        /// Its Bluetooth address.
        address: u64,
        /// 1 to 16.
        channel: u8,
    },
    /// Stop waking and resting a base station until it is heard again.
    /// Answered by [`ToolResponse::BaseStations`].
    ForgetBaseStation {
        /// Its Bluetooth address.
        address: u64,
    },
    /// Which devices need a firmware update, and how.  Answered by
    /// [`ToolResponse::Firmware`].
    Firmware,
    /// The device that is fixed to the headset, and how lining up the rooms
    /// goes.  Cheap enough to ask several times a second.  Answered by
    /// [`ToolResponse::HeadsetTracker`], as are the next four.
    HeadsetTracker,
    /// Turn the headset tracker on with this device and find out anew how it
    /// is fixed to the headset, while the user moves.
    CalibrateHeadsetTracker {
        /// The device's serial number.
        serial: String,
    },
    /// Give up a calibration that runs.  The one before is used again;
    /// without one, the headset tracker is turned off.
    CancelHeadsetTrackerCalibration,
    /// Turn the headset tracker off and forget its calibration.
    ForgetHeadsetTrackerCalibration,
    /// Turn the headset tracker on or off.  Refused with the reason when
    /// another driver does the same.  It calibrates itself while the user
    /// moves.
    UseHeadsetTracker {
        /// On.
        on: bool,
        /// Serial number of the device that is fixed to the headset, when it
        /// is another one than before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        serial: Option<String>,
    },
}

/// What the runtime answers a [`ToolRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum ToolResponse {
    /// How pairing goes.
    Pairing {
        /// The state.
        status: PairingStatus,
    },
    /// The base stations.
    BaseStations {
        /// The state.
        status: BaseStationsStatus,
    },
    /// What a base station was told.
    BaseStationPower {
        /// Base stations 1.0 sleep when standby is wanted.
        power: StationPower,
    },
    /// The channel of a base station 2.0.
    BaseStationChannel {
        /// 1 to 16.
        channel: u8,
    },
    /// The devices and their firmware.
    Firmware {
        /// The state.
        status: FirmwareStatus,
    },
    /// The headset tracker.
    HeadsetTracker {
        /// The state.
        status: HeadsetTrackerStatus,
    },
}

/// What a base station does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StationPower {
    /// On, sweeping the room.
    On,
    /// Off until woken; takes a while to start again.
    Sleep,
    /// Only base stations 2.0: motor running, laser off, so they are ready
    /// at once.
    Standby,
}

/// A radio dongle of the `lighthouse` driver, as it describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dongle {
    /// Its serial.
    pub serial: String,
    /// The controller or tracker paired with it; empty for none.
    pub connected_serial: String,
    /// Its firmware version, in the driver's words.
    pub firmware_version: String,
    /// The kind of controller it is meant for, in the driver's words
    /// (empty when any).
    pub expected_controller_type: String,
    /// It is waiting for a device in pairing mode now.
    pub is_pairing: bool,
}

/// How pairing goes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingStatus {
    /// The `lighthouse` driver runs and can pair.  Without it, nothing
    /// else here means anything.
    pub available: bool,
    /// Its dongles, as it last said.  Empty until it answered.
    pub dongles: Vec<Dongle>,
    /// A dongle is waiting for a device.
    pub pairing: bool,
    /// How the last pairing ended, once it did.
    pub result: Option<PairingResult>,
    /// What went wrong talking to the driver.
    pub problem: Option<String>,
}

/// How a pairing ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingResult {
    /// The driver's word: `success`, `timeout`, `failed_to_start`,
    /// `canceled`, or another it may have.
    pub result: String,
    /// The device that was paired, on success.
    pub connected_serial: String,
}

impl PairingResult {
    /// It worked.
    pub fn succeeded(&self) -> bool {
        self.result == "success"
    }

    /// In words for the user.
    pub fn words(&self) -> String {
        match self.result.as_str() {
            "success" if self.connected_serial.is_empty() => "Paired.".to_owned(),
            "success" => format!("Paired with {}.", self.connected_serial),
            "timeout" => "No device in pairing mode was found in time.".to_owned(),
            "failed_to_start" => "The dongle couldn't start pairing.".to_owned(),
            "canceled" => "Pairing was stopped.".to_owned(),
            other => format!("Pairing ended: {other}."),
        }
    }
}

/// The base stations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseStationsStatus {
    /// Why the PC's Bluetooth can't reach base stations, when it can't.
    pub bluetooth_problem: Option<String>,
    /// Each base station once.
    pub stations: Vec<BaseStationRow>,
}

/// A base station.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseStationRow {
    /// The name it advertises, or its serial when it was never heard.
    pub name: String,
    /// `1.0` or `2.0`, when known.
    pub model: Option<String>,
    /// Its model in the headset driver's words.
    pub driver_model: Option<String>,
    /// Its Bluetooth address, when it was heard.
    pub address: Option<u64>,
    /// Its serial in the headset's driver.
    pub serial: Option<String>,
    /// It can be woken and put to rest over Bluetooth.
    pub can_power: bool,
    /// It has standby, a channel and a light to blink (a base station 2.0
    /// that was heard).
    pub is_v2: bool,
    /// The headset sees it now.
    pub tracked: bool,
    /// Heard during the last search.
    pub heard_now: bool,
    /// For base stations 1.0 that can't be told anything: why.
    pub note: Option<String>,
}

/// The devices and their firmware.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareStatus {
    /// The SteamVR folder whose updater and files would be used.
    pub steamvr: Option<String>,
    /// Why nothing can be updated, when nothing can.
    pub problem: Option<String>,
    /// Each device with firmware.
    pub devices: Vec<FirmwareDevice>,
}

/// A device and its firmware.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareDevice {
    /// Device id.
    pub device: u32,
    /// What it is.
    pub name: String,
    /// Its serial.
    pub serial: String,
    /// Its driver says an update is available.
    pub driver_says_update: bool,
    /// The updates it needs, in order; empty when none can be run here.
    pub steps: Vec<FirmwareStep>,
    /// Why it can't be updated here.
    pub problem: Option<String>,
    /// Where the device's maker says how to update it by hand.
    pub manual_url: Option<String>,
    /// Files the update needs that aren't there.
    pub missing: Vec<String>,
}

impl FirmwareDevice {
    /// It needs an update that can be run here.
    pub fn can_update(&self) -> bool {
        !self.steps.is_empty() && self.missing.is_empty()
    }
}

/// One run of SteamVR's updater.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareStep {
    /// What is updated, in words.
    pub part: String,
    /// The version it has.
    pub existing: u64,
    /// The version it gets.
    pub required: u64,
    /// The program.
    pub program: String,
    /// What it is given.
    pub arguments: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{decode, encode, IpcMessage, Request, Response};

    fn round_trip(message: IpcMessage) {
        let frame = encode(&message).unwrap();
        let (decoded, _) = decode(&frame).unwrap().unwrap();
        assert_eq!(decoded, message);
    }

    #[test]
    fn every_tool_request_survives_the_frame() {
        let requests = [
            ToolRequest::Pairing,
            ToolRequest::StartPairing { dongle: "AB-1".into(), seconds: 10 },
            ToolRequest::BaseStations,
            ToolRequest::ListenForBaseStations,
            ToolRequest::BaseStationPower { address: 0xE0_12_34_56_78_9A, power: StationPower::Standby },
            ToolRequest::IdentifyBaseStation { address: 1 },
            ToolRequest::BaseStationChannel { address: 2 },
            ToolRequest::SetBaseStationChannel { address: 3, channel: 16 },
            ToolRequest::ForgetBaseStation { address: 4 },
            ToolRequest::Firmware,
            ToolRequest::HeadsetTracker,
            ToolRequest::CalibrateHeadsetTracker { serial: "LHR-00000001".into() },
            ToolRequest::CancelHeadsetTrackerCalibration,
            ToolRequest::ForgetHeadsetTrackerCalibration,
            ToolRequest::UseHeadsetTracker { on: true, serial: None },
            ToolRequest::UseHeadsetTracker { on: true, serial: Some("LHR-00000001".into()) },
        ];
        for (id, tool) in requests.into_iter().enumerate() {
            round_trip(IpcMessage::Request { id: id as u32, request: Request::Tool { tool } });
        }
    }

    #[test]
    fn every_tool_response_survives_the_frame() {
        let responses = [
            ToolResponse::Pairing {
                status: PairingStatus {
                    available: true,
                    dongles: vec![Dongle { serial: "D".into(), is_pairing: true, ..Dongle::default() }],
                    pairing: true,
                    result: Some(PairingResult { result: "timeout".into(), connected_serial: String::new() }),
                    problem: None,
                },
            },
            ToolResponse::BaseStations {
                status: BaseStationsStatus {
                    bluetooth_problem: Some("Bluetooth is off".into()),
                    stations: vec![BaseStationRow { name: "LHB-1".into(), model: Some("2.0".into()), address: Some(9), is_v2: true, ..BaseStationRow::default() }],
                },
            },
            ToolResponse::BaseStationPower { power: StationPower::Sleep },
            ToolResponse::BaseStationChannel { channel: 7 },
            ToolResponse::Firmware {
                status: FirmwareStatus {
                    steamvr: Some("S".into()),
                    problem: None,
                    devices: vec![FirmwareDevice {
                        device: 3,
                        name: "Tracker".into(),
                        steps: vec![FirmwareStep { part: "Main firmware".into(), existing: 1, required: 2, program: "u.exe".into(), arguments: vec!["-s".into()] }],
                        ..FirmwareDevice::default()
                    }],
                },
            },
        ];
        for (id, tool) in responses.into_iter().enumerate() {
            round_trip(IpcMessage::Response { id: id as u32, response: Response::Tool { tool } });
        }
    }

    #[test]
    fn pairing_results_are_said_in_words() {
        let result = |word: &str, serial: &str| PairingResult { result: word.into(), connected_serial: serial.into() };
        assert_eq!(result("success", "LHR-1").words(), "Paired with LHR-1.");
        assert!(result("success", "").succeeded());
        assert!(!result("timeout", "").succeeded());
        assert_eq!(result("something_new", "").words(), "Pairing ended: something_new.");
    }

    #[test]
    fn a_device_with_missing_files_is_not_updated() {
        let mut device = FirmwareDevice { steps: vec![FirmwareStep::default()], ..FirmwareDevice::default() };
        assert!(device.can_update());
        device.missing.push("file".into());
        assert!(!device.can_update());
        assert!(!FirmwareDevice::default().can_update());
    }
}
