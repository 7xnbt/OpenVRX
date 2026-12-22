//! When devices are turned off and VR pauses by itself, and what controllers
//! may do.  Modelled on SteamVR's `power` section.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// Power settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerConfig {
    /// Let the drivers turn controllers and trackers off when OpenVRX ends
    /// (SteamVR's `powerOffOnExit`).  Not when it ends to start again.
    pub turn_off_on_exit: bool,
    /// Turn a controller or tracker off after it has been neither moved nor
    /// touched for this many minutes; 0 never (SteamVR's
    /// `turnOffControllersTimeout`, there 5 minutes).
    pub idle_off_minutes: f32,
    /// Count that time only while no VR application runs.
    pub idle_off_without_app_only: bool,
    /// Pause VR after the headset hasn't moved for this many seconds, as if
    /// nobody wore it; 0 never.  Applications are told to pause and resume
    /// as soon as it moves again.
    pub headset_idle_seconds: f32,
    /// Pause VR while Windows is locked, as if nobody wore the headset
    /// (SteamVR's "Pause VR when computer is locked").
    pub pause_when_locked: bool,
    /// End OpenVRX after no VR application has run and the headset hasn't
    /// moved for this many minutes; 0 never (SteamVR's "Exit SteamVR
    /// after").
    pub exit_after_minutes: f32,
    /// Turn the base stations on over Bluetooth while a headset that they
    /// track is in use, and into this state when OpenVRX ends (SteamVR's
    /// base station power management).
    pub base_stations: BaseStationPower,
}

/// What OpenVRX does with base stations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseStationPower {
    /// Nothing: they are turned on and off by hand.
    Manual,
    /// On while in use, then asleep: quiet, and on again in about ten
    /// seconds.
    #[default]
    Sleep,
    /// On while in use, then in standby: the motor keeps turning, on again in
    /// a second.  Only base stations 2.0 have it; 1.0 ones go to sleep.
    Standby,
}

impl Default for PowerConfig {
    fn default() -> Self {
        Self {
            turn_off_on_exit: true,
            idle_off_minutes: 0.0,
            idle_off_without_app_only: true,
            headset_idle_seconds: 0.0,
            pause_when_locked: false,
            exit_after_minutes: 0.0,
            base_stations: BaseStationPower::default(),
        }
    }
}

/// Allowed idle time before OpenVRX ends, in minutes (0 is never).
pub const EXIT_AFTER_RANGE: RangeInclusive<f32> = 0.0..=1440.0;

/// Allowed idle time of controllers in minutes (0 is never).
pub const IDLE_OFF_RANGE: RangeInclusive<f32> = 0.0..=240.0;
/// Allowed idle time of the headset in seconds (0 is never).
pub const HEADSET_IDLE_RANGE: RangeInclusive<f32> = 0.0..=3600.0;

impl PowerConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        if !IDLE_OFF_RANGE.contains(&self.idle_off_minutes) {
            return Err(format!("controllers' idle time {} min outside {IDLE_OFF_RANGE:?}", self.idle_off_minutes));
        }
        if !EXIT_AFTER_RANGE.contains(&self.exit_after_minutes) {
            return Err(format!("idle time before OpenVRX ends {} min outside {EXIT_AFTER_RANGE:?}", self.exit_after_minutes));
        }
        if !HEADSET_IDLE_RANGE.contains(&self.headset_idle_seconds) {
            return Err(format!("headset's idle time {} s outside {HEADSET_IDLE_RANGE:?}", self.headset_idle_seconds));
        }
        Ok(())
    }
}

/// What controllers may do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControllerConfig {
    /// Let applications make controllers vibrate.  Off, their requests are
    /// answered but not passed on to the drivers.
    pub haptics: bool,
    /// Thumbsticks report nothing until pushed this far, 0 to 0.9 of the
    /// way; beyond that the range starts again from 0 (a radial dead zone,
    /// as SteamVR's thumbstick settings).  0 leaves them as their drivers
    /// report them.
    pub stick_deadzone: f32,
}

impl Default for ControllerConfig {
    fn default() -> Self {
        Self { haptics: true, stick_deadzone: 0.0 }
    }
}

/// Allowed thumbstick dead zone.
pub const STICK_DEADZONE_RANGE: RangeInclusive<f32> = 0.0..=0.9;

impl ControllerConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        if !self.stick_deadzone.is_finite() || !STICK_DEADZONE_RANGE.contains(&self.stick_deadzone) {
            return Err(format!("thumbstick dead zone {} outside {STICK_DEADZONE_RANGE:?}", self.stick_deadzone));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_settings_survive_the_file_and_default_to_what_was_done_before() {
        let config = PowerConfig { turn_off_on_exit: false, idle_off_minutes: 5.0, idle_off_without_app_only: false, headset_idle_seconds: 30.0, pause_when_locked: true, exit_after_minutes: 15.0, base_stations: BaseStationPower::Standby };
        let text = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<PowerConfig>(&text).unwrap(), config);
        let empty: PowerConfig = toml::from_str("").unwrap();
        assert!(empty.turn_off_on_exit, "drivers always turned their devices off");
        assert_eq!((empty.idle_off_minutes, empty.headset_idle_seconds, empty.exit_after_minutes), (0.0, 0.0, 0.0));
        assert!(!empty.pause_when_locked);
        assert!(PowerConfig { exit_after_minutes: -1.0, ..PowerConfig::default() }.validate().is_err());
        assert!(toml::from_str::<ControllerConfig>("").unwrap().haptics);
    }

    #[test]
    fn impossible_times_are_refused() {
        assert!(PowerConfig { idle_off_minutes: -1.0, ..Default::default() }.validate().is_err());
        assert!(PowerConfig { headset_idle_seconds: f32::NAN, ..Default::default() }.validate().is_err());
        assert!(PowerConfig::default().validate().is_ok());
    }
}
