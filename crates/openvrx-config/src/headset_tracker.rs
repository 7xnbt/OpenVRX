//! The lighthouse device that is fixed to a headset which tracks itself.
//!
//! With its help the runtime lines up the base stations' room with the
//! headset's (`openvrx_tracking::bridge` has the arithmetic).  The section is
//! written by the runtime when the user turns it on or off or forgets the
//! calibration, and whenever that got better; settings that a program sends as a whole leave it
//! as it is.

use serde::{Deserialize, Serialize};

use openvrx_tracking::bridge::MAX_MOUNT_METRES;

/// The headset tracker.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeadsetTrackerConfig {
    /// Whether the base stations' devices are lined up with the headset.
    pub enabled: bool,
    /// Serial number of the device that is fixed to the headset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// How that device is fixed, as far as is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibration: Option<HeadsetTrackerCalibration>,
}

/// What a calibration found out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadsetTrackerCalibration {
    /// The tracking system of the headset it was made with, as its driver
    /// names it.  With any other headset the calibration isn't used.
    pub headset_system: String,
    /// Where the headset is as seen from the device, in metres.
    pub position: [f64; 3],
    /// How the headset is turned against the device: x, y, z, w.
    pub rotation: [f64; 4],
    /// How much later than the headset's the device's poses are, in seconds.
    #[serde(default)]
    pub delay: f64,
    /// How far the position may be off, in millimetres.
    #[serde(default = "unsure_mm")]
    pub unsure_mm: f64,
    /// How far the rotation may be off, in degrees.
    #[serde(default = "unsure_degrees")]
    pub unsure_degrees: f64,
    /// How far the poses were off, in millimetres.
    pub error_mm: f64,
    /// The same for their rotation, in degrees.
    pub error_degrees: f64,
    /// When it was made, in seconds since 1970.
    pub made_at: u64,
}

/// How sure a calibration is that doesn't say: hardly.
fn unsure_mm() -> f64 {
    50.0
}

fn unsure_degrees() -> f64 {
    5.0
}

impl HeadsetTrackerConfig {
    /// Check the values.
    pub fn validate(&self) -> Result<(), String> {
        if self.device.as_deref().is_some_and(|serial| serial.trim().is_empty()) {
            return Err("the headset tracker's device has an empty serial number".into());
        }
        self.calibration.as_ref().map_or(Ok(()), HeadsetTrackerCalibration::validate)
    }
}

impl HeadsetTrackerCalibration {
    fn validate(&self) -> Result<(), String> {
        let wrong = |what: &str| Err(format!("the headset tracker's calibration has {what}"));
        let length = |numbers: &[f64]| numbers.iter().map(|n| n * n).sum::<f64>().sqrt();
        if self.headset_system.trim().is_empty() {
            return wrong("no headset");
        }
        // Not a number is in no range.
        if !(0.0..=MAX_MOUNT_METRES).contains(&length(&self.position)) {
            return wrong("an impossible position");
        }
        if !(0.99..=1.01).contains(&length(&self.rotation)) {
            return wrong("an impossible rotation");
        }
        if !(-1.0..=1.0).contains(&self.delay) {
            return wrong("an impossible delay");
        }
        if ![self.error_mm, self.error_degrees, self.unsure_mm, self.unsure_degrees].iter().all(|error| error.is_finite() && *error >= 0.0) {
            return wrong("an impossible error");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calibrated() -> HeadsetTrackerConfig {
        let calibration = HeadsetTrackerCalibration {
            headset_system: "oculus".into(),
            position: [0.01, 0.06, 0.12],
            rotation: [0.1, 0.7, -0.1, 0.7],
            delay: 0.000_049,
            unsure_mm: 1.5,
            unsure_degrees: 0.3,
            error_mm: 1.234_567_890_123,
            error_degrees: 0.2,
            made_at: 1_800_000_000,
        };
        HeadsetTrackerConfig { enabled: true, device: Some("LHR-00000001".into()), calibration: Some(calibration) }
    }

    #[test]
    fn it_is_off_by_default_and_old_files_still_load() {
        let config = crate::parse("[ipd]\nmanual = false\n").unwrap();
        assert_eq!(config.headset_tracker, HeadsetTrackerConfig::default());
        assert!(!config.headset_tracker.enabled && config.headset_tracker.calibration.is_none());
    }

    #[test]
    fn a_calibration_is_the_same_after_saving_and_loading() {
        let config = crate::RuntimeConfig { headset_tracker: calibrated(), ..crate::RuntimeConfig::default() };
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(crate::parse(&text).unwrap(), config);
    }

    #[test]
    fn a_calibration_that_says_less_still_loads() {
        let config = crate::RuntimeConfig { headset_tracker: calibrated(), ..crate::RuntimeConfig::default() };
        let text = toml::to_string_pretty(&config).unwrap();
        let older: Vec<&str> = text.lines().filter(|line| !line.starts_with("delay = ") && !line.starts_with("unsure_")).collect();
        assert_eq!(older.len() + 3, text.lines().count());
        let made = crate::parse(&older.join("\n")).unwrap().headset_tracker.calibration.unwrap();
        assert_eq!((made.delay, made.unsure_mm, made.unsure_degrees), (0.0, 50.0, 5.0));
    }

    #[test]
    fn impossible_calibrations_are_refused() {
        assert_eq!(calibrated().validate(), Ok(()));
        let with = |change: fn(&mut HeadsetTrackerCalibration)| {
            let mut config = calibrated();
            change(config.calibration.as_mut().unwrap());
            config.validate()
        };
        assert!(with(|c| c.position = [0.0, 0.6, 0.0]).is_err());
        assert!(with(|c| c.position[1] = f64::NAN).is_err());
        assert!(with(|c| c.rotation = [0.0; 4]).is_err());
        assert!(with(|c| c.delay = f64::NAN).is_err());
        assert!(with(|c| c.error_mm = f64::INFINITY).is_err());
        assert!(with(|c| c.headset_system.clear()).is_err());
        assert!(HeadsetTrackerConfig { device: Some(" ".into()), ..calibrated() }.validate().is_err());
    }
}
