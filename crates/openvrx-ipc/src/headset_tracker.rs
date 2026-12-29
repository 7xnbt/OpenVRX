//! The headset tracker as the app and the dashboard show it: a lighthouse
//! device that is fixed to a headset which tracks itself, by which the runtime
//! lines up the base stations' room with the headset's.
//!
//! Asked for and changed with [`ToolRequest`](crate::tools::ToolRequest).  The
//! words are here too, so that both say the same.

use openvrx_core::device::DeviceClass;
use serde::{Deserialize, Serialize};

#[doc(hidden)]
pub mod sample;

/// What it is for, in words for the user.
pub const PURPOSE: &str = "Use Vive and Index controllers and trackers with a headset that base stations don't track. One of them has to be fixed to it.";
/// What to do during a calibration.
pub const HOW_TO_MOVE: &str = "Put the headset on and look around: turn your head, look up and down, and tilt it.";
/// What nobody has to do.
pub const BY_ITSELF: &str = "It calibrates itself while you look around, and gets better the more you move.";
/// What to connect while base stations track nothing that could be fixed to
/// the headset.
pub const WHAT_TO_CONNECT: &str = "There is no controller or tracker that base stations track. \
     Turn on the base stations and a Vive or Index controller or tracker that is paired with a dongle on this PC.";

/// Everything there is to show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeadsetTrackerStatus {
    /// What it does.
    pub state: HeadsetTrackerState,
    /// The user turned it on.  Whether it can do anything is in `state`.
    pub enabled: bool,
    /// Serial number of the device that is fixed to the headset, once one was
    /// chosen.  It stays when the calibration is forgotten, and may not be
    /// among `devices` at the moment.
    pub device: Option<String>,
    /// The controllers and trackers that could be fixed to the headset, by
    /// serial number.
    pub devices: Vec<HeadsetTrackerDevice>,
    /// The calibration in use.
    pub calibration: Option<HeadsetTrackerCalibration>,
    /// How far the headset and the device are off each other now, while both
    /// are tracked.
    pub disagreement: Option<HeadsetTrackerDisagreement>,
    /// Why it can't be turned on or calibrated now, in words for the user.
    pub refusal: Option<String>,
    /// Why there is no calibration so far, or why the headset and the device
    /// don't fit it any more, in words for the user.
    pub problem: Option<String>,
}

impl HeadsetTrackerStatus {
    /// What it does, in a word or two.
    pub fn title(&self) -> &'static str {
        match &self.state {
            HeadsetTrackerState::Off => "Off",
            HeadsetTrackerState::NeedsDevice => "No device",
            HeadsetTrackerState::Calibrating { .. } => "Calibrating",
            HeadsetTrackerState::LiningUp { .. } => "Lining up",
            HeadsetTrackerState::Working => "Lined up",
            HeadsetTrackerState::Holding { .. } => "Holding",
            HeadsetTrackerState::NotNeeded => "Not needed",
            HeadsetTrackerState::OtherDriver { .. } => "Other driver",
        }
    }

    /// The same in a sentence or two, with what the user can do about it.
    pub fn words(&self) -> String {
        match &self.state {
            HeadsetTrackerState::Off if self.calibration.is_none() => {
                format!("Fix a controller or tracker to the headset so that it can't move, choose it and turn this on. {BY_ITSELF}")
            }
            HeadsetTrackerState::Off => "It is calibrated and off. Your devices are where their driver has them.".into(),
            HeadsetTrackerState::NeedsDevice => "It is on. Choose the device that is fixed to the headset.".into(),
            HeadsetTrackerState::Calibrating { waiting_for: Some(TrackedPart::Headset), .. } => {
                "The headset isn't tracked. The calibration goes on as soon as it is.".into()
            }
            HeadsetTrackerState::Calibrating { waiting_for: Some(TrackedPart::Device), .. } => {
                "The device on the headset isn't tracked. The calibration goes on as soon as the base stations see it.".into()
            }
            HeadsetTrackerState::Calibrating { missing, .. } if missing.is_empty() => {
                "That is enough of every movement. Keep looking around until it is calibrated.".into()
            }
            HeadsetTrackerState::Calibrating { .. } => HOW_TO_MOVE.into(),
            HeadsetTrackerState::LiningUp { waiting_for: None } => "The headset and the device on it have to be tracked together for a moment.".into(),
            HeadsetTrackerState::LiningUp { waiting_for: Some(TrackedPart::Headset) } => {
                "The headset isn't tracked. Your devices are lined up as soon as it is.".into()
            }
            HeadsetTrackerState::LiningUp { waiting_for: Some(TrackedPart::Device) } => {
                "The device on the headset isn't tracked. Turn it on where the base stations see it.".into()
            }
            HeadsetTrackerState::Working => "Your controllers, trackers and base stations are lined up with the headset.".into(),
            HeadsetTrackerState::Holding { lost: TrackedPart::Headset } => {
                "The headset isn't tracked at the moment. Everything stays lined up as it was.".into()
            }
            HeadsetTrackerState::Holding { lost: TrackedPart::Device } => {
                "The device on the headset isn't tracked at the moment. Everything stays lined up as it was.".into()
            }
            HeadsetTrackerState::NotNeeded => "Base stations track this headset itself, so everything is lined up already.".into(),
            HeadsetTrackerState::OtherDriver { driver } => {
                format!("The driver {driver} already lines up the base stations with the headset. Turn that driver off to use this instead.")
            }
        }
    }

    /// Whether the user can calibrate now: nothing else does the same, and
    /// the headset needs it.
    pub fn can_calibrate(&self) -> bool {
        let in_the_way = matches!(self.state, HeadsetTrackerState::NotNeeded | HeadsetTrackerState::OtherDriver { .. });
        self.refusal.is_none() && !in_the_way
    }

    /// The device to use: the one the user `chose`, otherwise the one that is
    /// used, otherwise the first that is on.
    /// What the user chose doesn't count while one is used: picking another
    /// one then changes that at once, and it may be changed elsewhere too.
    pub fn choice(&self, chose: Option<&str>) -> Option<&HeadsetTrackerDevice> {
        let chose = chose.filter(|_| !self.enabled || self.device.is_none());
        let named = |serial: Option<&str>| self.devices.iter().find(|device| Some(device.serial.as_str()) == serial);
        let on = || self.devices.iter().find(|device| device.connected);
        named(chose).or_else(|| named(self.device.as_deref())).or_else(on).or_else(|| self.devices.first())
    }

    /// The device the calibration was made with, when it is another one than
    /// `serial`.
    pub fn calibrated_with_other(&self, serial: &str) -> Option<&str> {
        self.device.as_deref().filter(|device| self.calibration.is_some() && *device != serial)
    }
}

/// A distance and an angle, in words.
fn apart(mm: f64, degrees: f64) -> String {
    if mm < 10.0 {
        format!("{mm:.1} mm and {degrees:.1}°")
    } else {
        format!("{mm:.0} mm and {degrees:.1}°")
    }
}

/// A device that could be fixed to the headset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadsetTrackerDevice {
    /// Its serial number.
    pub serial: String,
    /// Its model, or its kind when the driver doesn't say.
    pub name: String,
    /// [`DeviceClass::Controller`] or [`DeviceClass::GenericTracker`].
    pub class: DeviceClass,
    /// It is on.  Only then it can be calibrated.
    pub connected: bool,
}

/// How the device is fixed, as far as is known.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadsetTrackerCalibration {
    /// The tracking system of the headset it was made with, as its driver
    /// names it.
    pub headset_system: String,
    /// How far the poses were off, in millimetres.
    pub error_mm: f64,
    /// The same for their rotation, in degrees.
    pub error_degrees: f64,
    /// When it was made, in seconds since 1970.
    pub made_at: u64,
}

impl HeadsetTrackerCalibration {
    /// How good it is, in words.
    pub fn words(&self) -> String {
        let quality = match (self.error_mm, self.error_degrees) {
            (mm, degrees) if mm <= 8.0 && degrees <= 1.0 => "Good",
            (mm, degrees) if mm <= 20.0 && degrees <= 2.0 => "Fair",
            _ => "Rough",
        };
        format!("{quality}, {}", apart(self.error_mm, self.error_degrees))
    }
}

/// How far the two are off each other.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HeadsetTrackerDisagreement {
    /// In millimetres.
    pub mm: f64,
    /// In degrees.
    pub degrees: f64,
}

impl HeadsetTrackerDisagreement {
    /// In words.
    pub fn words(&self) -> String {
        apart(self.mm, self.degrees)
    }
}

/// A movement of the head that a calibration needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadMovement {
    /// Turning left and right.
    Turn,
    /// Looking up and down.
    LookUpAndDown,
    /// Tilting towards the shoulders.
    Tilt,
}

impl HeadMovement {
    /// All of them.
    pub const ALL: [HeadMovement; 3] = [HeadMovement::Turn, HeadMovement::LookUpAndDown, HeadMovement::Tilt];

    /// What to do, in words for the user.
    pub fn words(self) -> &'static str {
        match self {
            HeadMovement::Turn => "Turn your head to both sides",
            HeadMovement::LookUpAndDown => "Look up and down",
            HeadMovement::Tilt => "Tilt your head to both sides",
        }
    }
}

/// One of the two that are fixed to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedPart {
    /// The headset.
    Headset,
    /// The device on it.
    Device,
}

/// What the headset tracker does.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum HeadsetTrackerState {
    /// It is off.
    #[default]
    Off,
    /// It is on, but nobody said which device is fixed to the headset.
    NeedsDevice,
    /// It finds out how the device is fixed, while the user moves.
    Calibrating {
        /// From 0 to 1.
        progress: f32,
        /// The movements that would help.
        missing: Vec<HeadMovement>,
        /// What isn't tracked, so that it can't go on.
        waiting_for: Option<TrackedPart>,
    },
    /// It hasn't seen both together since it was turned on.  Until then the
    /// devices aren't lined up.
    LiningUp {
        /// What isn't tracked, if that is why.
        waiting_for: Option<TrackedPart>,
    },
    /// The rooms are lined up, and kept so.
    Working,
    /// One of the two isn't tracked now.  Everything stays lined up as it was.
    Holding {
        /// Which one.
        lost: TrackedPart,
    },
    /// Base stations track the headset itself.
    NotNeeded,
    /// Another driver that runs does the same.
    OtherDriver {
        /// Its name.
        driver: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{decode, encode, IpcMessage, Response};
    use crate::tools::ToolResponse;

    #[test]
    fn every_state_survives_the_frame() {
        let states = [
            HeadsetTrackerState::Off,
            HeadsetTrackerState::NeedsDevice,
            HeadsetTrackerState::Calibrating {
                progress: 0.5,
                missing: vec![HeadMovement::LookUpAndDown, HeadMovement::Tilt],
                waiting_for: Some(TrackedPart::Device),
            },
            HeadsetTrackerState::LiningUp { waiting_for: None },
            HeadsetTrackerState::LiningUp { waiting_for: Some(TrackedPart::Headset) },
            HeadsetTrackerState::Working,
            HeadsetTrackerState::Holding { lost: TrackedPart::Device },
            HeadsetTrackerState::NotNeeded,
            HeadsetTrackerState::OtherDriver { driver: "beaconbridge".into() },
        ];
        for state in states {
            let status = HeadsetTrackerStatus {
                state,
                enabled: true,
                device: Some("LHR-00000001".into()),
                devices: vec![HeadsetTrackerDevice {
                    serial: "LHR-00000001".into(),
                    name: "Tracker".into(),
                    class: DeviceClass::GenericTracker,
                    connected: true,
                }],
                calibration: Some(HeadsetTrackerCalibration {
                    headset_system: "one".into(),
                    error_mm: 1.5,
                    error_degrees: 0.25,
                    made_at: 1_800_000_000,
                }),
                disagreement: Some(HeadsetTrackerDisagreement { mm: 2.5, degrees: 0.5 }),
                refusal: Some("why".into()),
                problem: None,
            };
            let message = IpcMessage::Response { id: 1, response: Response::Tool { tool: ToolResponse::HeadsetTracker { status } } };
            let (decoded, _) = decode(&encode(&message).unwrap()).unwrap().unwrap();
            assert_eq!(decoded, message);
        }
    }

    #[test]
    fn every_state_has_words_of_its_own() {
        let samples = sample::headset_trackers();
        let mut words: Vec<String> = samples.iter().filter(|(name, _)| !matches!(*name, "no-device" | "failed" | "rough" | "loose")).map(|(_, s)| s.words()).collect();
        assert!(words.iter().all(|words| words.ends_with('.') && words.len() < 240), "{words:?}");
        let count = words.len();
        words.sort();
        words.dedup();
        assert_eq!(words.len(), count, "{words:?}");
    }

    fn device(serial: &str, connected: bool) -> HeadsetTrackerDevice {
        HeadsetTrackerDevice { serial: serial.into(), name: "Tracker".into(), class: DeviceClass::GenericTracker, connected }
    }

    fn calibration() -> HeadsetTrackerCalibration {
        HeadsetTrackerCalibration { headset_system: "one".into(), error_mm: 1.74, error_degrees: 0.25, made_at: 1_800_000_000 }
    }

    #[test]
    fn the_device_is_the_chosen_then_the_calibrated_then_one_that_is_on() {
        let mut status = HeadsetTrackerStatus { devices: vec![device("LHR-00000001", false), device("LHR-00000002", true)], ..Default::default() };
        let choice = |status: &HeadsetTrackerStatus, chose| status.choice(chose).map(|device| device.serial.clone());
        assert_eq!(choice(&status, None).unwrap(), "LHR-00000002");
        assert_eq!(choice(&status, Some("LHR-00000001")).unwrap(), "LHR-00000001");
        assert_eq!(choice(&status, Some("LHR-00000009")).unwrap(), "LHR-00000002", "that one is gone");
        (status.device, status.calibration) = (Some("LHR-00000001".into()), Some(calibration()));
        assert_eq!(choice(&status, None).unwrap(), "LHR-00000001");
        assert_eq!(status.calibrated_with_other("LHR-00000002"), Some("LHR-00000001"));
        assert_eq!(status.calibrated_with_other("LHR-00000001"), None);
        assert_eq!(choice(&status, Some("LHR-00000002")).unwrap(), "LHR-00000002");
        status.enabled = true;
        assert_eq!(choice(&status, Some("LHR-00000002")).unwrap(), "LHR-00000001", "that is the one in use");
        status.calibration = None;
        assert_eq!(status.calibrated_with_other("LHR-00000002"), None, "there is nothing to lose");
        assert_eq!(HeadsetTrackerStatus::default().choice(None), None);
    }

    #[test]
    fn off_says_whether_there_is_a_calibration() {
        let mut status = HeadsetTrackerStatus::default();
        assert!(status.title() == "Off" && status.can_calibrate() && status.words().contains(BY_ITSELF));
        status.calibration = Some(calibration());
        assert!(status.title() == "Off" && status.words().contains("calibrated and off"));
        status.refusal = Some("why".into());
        assert!(!status.can_calibrate());
        let status = HeadsetTrackerStatus { state: HeadsetTrackerState::NotNeeded, ..Default::default() };
        assert!(!status.can_calibrate());
    }

    #[test]
    fn distances_are_as_exact_as_they_are_useful() {
        assert_eq!(calibration().words(), "Good, 1.7 mm and 0.2°");
        let worse = |error_mm, error_degrees| HeadsetTrackerCalibration { error_mm, error_degrees, ..calibration() }.words();
        assert_eq!((worse(12.3, 0.5), worse(4.0, 1.5)), ("Fair, 12 mm and 0.5°".into(), "Fair, 4.0 mm and 1.5°".into()));
        assert_eq!(worse(23.2, 0.7), "Rough, 23 mm and 0.7°");
        assert_eq!(HeadsetTrackerDisagreement { mm: 123.4, degrees: 12.0 }.words(), "123 mm and 12.0°");
    }
}
