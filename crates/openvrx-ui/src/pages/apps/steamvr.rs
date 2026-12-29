//! Reading the settings SteamVR has for single applications.  SteamVR's file
//! is only read.

use openvrx_config::{ApplicationProfile, RuntimeConfig};
use serde_json::{Map, Value};

/// What came of an import.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Import {
    /// The applications whose settings were taken over, by key.
    pub profiles: Vec<(String, ApplicationProfile)>,
    /// What OpenVRX has no setting for, or changed to what it allows, in words.
    pub notes: Vec<String>,
}

/// The settings of one application that this reads.
const KNOWN: [&str; 7] =
    ["resolutionScale", "worldScale", "fovScale", "framesToThrottle", "motionSmoothingOverride", "disableAsync", "preferredRefreshRate"];
/// Others that SteamVR has, with their value when the user left them alone.
const OTHERS: [(&str, f64); 2] = [("additionalFramesToPredict", 0.0), ("fovScaleFormat", 0.0)];

/// Read the applications' settings in `text`, a `steamvr.vrsettings`.
/// `refresh_hz` is the headset's, for limits given in frames, and `global`
/// the settings the others are relative to.
pub fn read(text: &str, refresh_hz: f32, global: &RuntimeConfig) -> Result<Import, String> {
    let file: Map<String, Value> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut import = Import::default();
    for (key, section) in &file {
        // Applications have dots in their keys; nothing else has these
        // settings and a dot.
        let Some(section) = section.as_object().filter(|s| key.contains('.') && KNOWN.iter().any(|k| s.contains_key(*k))) else { continue };
        let profile = profile(key, section, refresh_hz, global, &mut import.notes);
        if profile != ApplicationProfile::default() {
            import.profiles.push((key.clone(), profile));
        }
    }
    Ok(import)
}

fn profile(key: &str, section: &Map<String, Value>, hz: f32, global: &RuntimeConfig, notes: &mut Vec<String>) -> ApplicationProfile {
    let number = |name: &str| section.get(name).and_then(Value::as_f64).filter(|v| v.is_finite());
    let mut fit = |name: &str, value: f32, range: &std::ops::RangeInclusive<f32>| {
        let allowed = value.clamp(*range.start(), *range.end());
        if allowed != value {
            notes.push(format!("{key}: {name} {:.0}% became {:.0}%, the closest OpenVRX allows", value * 100.0, allowed * 100.0));
        }
        allowed
    };
    let mut profile = ApplicationProfile::default();
    // SteamVR counts pixels, relative to its global setting; OpenVRX the
    // width and the height.
    if let Some(percent) = number("resolutionScale").filter(|v| *v > 0.0 && *v != 100.0) {
        let scale = global.compositor.render_scale * (percent as f32 / 100.0).sqrt();
        profile.render_scale = Some(fit("resolution", scale, &(0.1..=3.0)));
    }
    // Both say how large the world is.
    if let Some(scale) = number("worldScale").filter(|v| *v > 0.0 && (*v - 1.0).abs() > 0.0005) {
        profile.world_scale = Some(fit("world scale", scale as f32, &openvrx_config::WORLD_SCALE_RANGE));
    }
    if let Some(percent) = number("fovScale").filter(|v| *v > 0.0 && *v != 100.0) {
        profile.field_of_view = Some(fit("field of view", percent as f32 / 100.0, &openvrx_config::FIELD_OF_VIEW_RANGE));
    }
    if let Some(frames) = number("framesToThrottle").filter(|v| *v >= 1.0) {
        profile.frame_rate_cap = Some(openvrx_config::frame_limit::limit_for(1 + frames.min(100.0) as u32, hz));
    }
    if section.get("disableAsync").and_then(Value::as_bool) == Some(true) {
        profile.asynchronous_reprojection = Some(false);
    }
    if number("motionSmoothingOverride") == Some(1.0) {
        profile.motion_smoothing = Some(true);
    }
    if let Some(rate) = number("preferredRefreshRate").filter(|v| *v > 0.0) {
        notes.push(format!("{key}: a refresh rate of its own ({rate:.0} Hz); OpenVRX has one for everything"));
    }
    for side in ["fovScaleInner", "fovScaleOuter", "fovScaleUpper", "fovScaleLower"] {
        if let Some(percent) = number(side).filter(|v| *v != 100.0) {
            notes.push(format!("{key}: {side} ({percent:.0}%); OpenVRX narrows all sides alike"));
        }
    }
    for (name, stock) in OTHERS {
        if let Some(value) = number(name).filter(|v| *v != stock) {
            notes.push(format!("{key}: {name} ({value})"));
        }
    }
    profile
}

/// Put imported settings into a configuration.  What an application already
/// has there and SteamVR says nothing about stays.
pub fn apply(import: &Import, config: &mut RuntimeConfig) {
    for (key, new) in &import.profiles {
        let profile = config.applications.entry(key.clone()).or_default();
        profile.render_scale = new.render_scale.or(profile.render_scale);
        profile.world_scale = new.world_scale.or(profile.world_scale);
        profile.field_of_view = new.field_of_view.or(profile.field_of_view);
        profile.frame_rate_cap = new.frame_rate_cap.or(profile.frame_rate_cap);
        profile.asynchronous_reprojection = new.asynchronous_reprojection.or(profile.asynchronous_reprojection);
        profile.motion_smoothing = new.motion_smoothing.or(profile.motion_smoothing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{
        "steamvr": { "supersampleScale": 1.5, "worldScale": 2 },
        "driver_lighthouse": { "enable": true },
        "steam.app.1": { "resolutionScale": 400, "worldScale": 0.8, "fovScale": 90, "framesToThrottle": 1, "disableAsync": true },
        "steam.app.2": { "resolutionScale": 100, "worldScale": 1, "motionSmoothingOverride": 2 },
        "steam.app.3": { "worldScale": 0.0001, "preferredRefreshRate": 120, "additionalFramesToPredict": 2, "motionSmoothingOverride": 1 }
    }"#;

    #[test]
    fn settings_are_converted_to_what_openvrx_means_by_them() {
        let import = read(FILE, 90.0, &RuntimeConfig::default()).unwrap();
        let keys: Vec<&str> = import.profiles.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["steam.app.1", "steam.app.3"], "an application with stock settings needs none of its own");
        let first = &import.profiles[0].1;
        assert_eq!(first.render_scale, Some(2.0), "four times the pixels are twice the width");
        assert_eq!(first.world_scale, Some(0.8), "both say how large the world is");
        assert_eq!((first.field_of_view, first.frame_rate_cap), (Some(0.9), Some(45.0)));
        assert_eq!(first.asynchronous_reprojection, Some(false));
        assert_eq!((first.motion_smoothing, import.profiles[1].1.motion_smoothing), (None, Some(true)));
    }

    #[test]
    fn what_is_left_out_or_changed_is_told_and_the_result_is_valid() {
        let import = read(FILE, 90.0, &RuntimeConfig::default()).unwrap();
        assert_eq!(import.notes.len(), 3, "{:?}", import.notes);
        assert!(import.notes.iter().all(|note| note.starts_with("steam.app.3: ")));
        let mut config = RuntimeConfig::default();
        apply(&import, &mut config);
        config.validate().unwrap();
        assert_eq!(config.applications.len(), 2);
        assert_eq!(config.applications["steam.app.3"].motion_smoothing, Some(true));
    }

    #[test]
    fn a_broken_file_is_an_error_not_a_panic() {
        assert!(read("{", 90.0, &RuntimeConfig::default()).is_err());
        assert!(read("[]", 90.0, &RuntimeConfig::default()).is_err());
        assert_eq!(read(r#"{"a.b": 3, "steam.app.1": {"worldScale": "big"}}"#, 90.0, &RuntimeConfig::default()).unwrap().profiles, []);
    }
}
