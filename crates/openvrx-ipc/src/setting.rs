//! Settings by section and key, as drivers and OpenVR programs use them.
//!
//! What the user changes in OpenVRX is in its configuration; these are the
//! settings other programs and drivers know by SteamVR's names.

use serde::{Deserialize, Serialize};

use crate::events;

/// The value of a setting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingValue {
    /// On or off.
    Bool(bool),
    /// A whole number.
    Int(i32),
    /// A number.
    Float(f32),
    /// Text.
    Text(String),
}

/// The event that says something in a section changed.
pub fn changed_event(section: &str) -> u32 {
    match section.to_ascii_lowercase().as_str() {
        "steamvr" => events::STEAMVR_SETTING_CHANGED,
        "driver_lighthouse" => events::LIGHTHOUSE_SETTING_CHANGED,
        "driver_null" => events::NULL_DRIVER_SETTING_CHANGED,
        "driver_holographic" => events::WINDOWS_MR_SETTING_CHANGED,
        "userinterface" => events::USER_INTERFACE_SETTING_CHANGED,
        "notifications" => events::NOTIFICATION_SETTING_CHANGED,
        "keyboard" => events::KEYBOARD_SETTING_CHANGED,
        "perfcheck" => events::PERFORMANCE_SETTING_CHANGED,
        "dashboard" => events::DASHBOARD_SETTING_CHANGED,
        "webinterface" => events::WEB_INTERFACE_SETTING_CHANGED,
        "trackers" => events::TRACKER_SETTING_CHANGED,
        "lastknown" => events::LAST_KNOWN_SETTING_CHANGED,
        "dismissedwarnings" => events::DISMISSED_WARNING_CHANGED,
        "gpuspeed" => events::GPU_SPEED_SETTING_CHANGED,
        "collisionbounds" => events::CHAPERONE_SETTINGS_CHANGED,
        "camera" => events::CAMERA_SETTING_CHANGED,
        "modelskins" => events::MODEL_SKIN_SETTING_CHANGED,
        "power" => events::POWER_SETTING_CHANGED,
        "audio" => events::AUDIO_SETTING_CHANGED,
        section if section.starts_with("driver_") => events::DRIVER_SETTING_CHANGED,
        _ => events::OTHER_SETTING_CHANGED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_float_stays_a_float() {
        let value = SettingValue::Float(1.0);
        let text = serde_json::to_string(&value).unwrap();
        assert_eq!(serde_json::from_str::<SettingValue>(&text).unwrap(), value, "{text}");
    }

    #[test]
    fn sections_have_their_events() {
        assert_eq!(changed_event("steamvr"), 857);
        assert_eq!(changed_event("driver_lighthouse"), 858);
        assert_eq!(changed_event("driver_01spacecalibrator"), 872);
        assert_eq!(changed_event("steam.overlay.1234"), 871);
        assert_eq!(changed_event("LastKnown"), 867);
    }
}
