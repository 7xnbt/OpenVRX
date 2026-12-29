//! How the devices' own render models look in the headset.
//!
//! The models themselves always come from the drivers (SteamVR's and other
//! ones); these settings only decide which kinds are shown and how strongly
//! they are coloured and seen through.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::headset::HexColor;

/// Opacity of the models: 0.1 keeps them findable.
pub const MODEL_OPACITY_RANGE: RangeInclusive<f32> = 0.1..=1.0;

/// How strongly the tint colours the models, from none to fully.
pub const MODEL_TINT_RANGE: RangeInclusive<f32> = 0.0..=1.0;

/// How much of the light that falls on them the models reflect: 1 is all.
pub const MODEL_REFLECTIONS_RANGE: RangeInclusive<f32> = 0.0..=1.0;

/// Which device models are drawn, and how.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceModelsConfig {
    /// Controllers are drawn.
    pub controllers: bool,
    /// Trackers are drawn.
    pub trackers: bool,
    /// Base stations are drawn.
    pub base_stations: bool,
    /// Other devices, such as a second headset, are drawn.
    pub other: bool,
    /// Opacity, 1 is solid.
    pub opacity: f32,
    /// Colour that the models are multiplied with.
    pub tint: HexColor,
    /// How much of the tint is used, 0 leaves the drivers' colours.
    pub tint_strength: f32,
    /// How strongly the models reflect the light that falls on them, 0 not at
    /// all.
    pub reflections: f32,
}

impl Default for DeviceModelsConfig {
    fn default() -> Self {
        Self {
            controllers: true,
            trackers: true,
            base_stations: true,
            other: true,
            opacity: 1.0,
            tint: HexColor([0xAC, 0xD1, 0xE9]),
            tint_strength: 0.0,
            reflections: 0.5,
        }
    }
}

/// How much of the light from all around is left with this value for
/// [`DeviceModelsConfig::reflections`].  Never nothing: a dark controller in
/// dark surroundings couldn't be found any more.
pub fn light_around(reflections: f32) -> f32 {
    0.4 + 0.6 * reflections
}

impl DeviceModelsConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, value: f32, range: RangeInclusive<f32>| {
            if range.contains(&value) {
                Ok(())
            } else {
                Err(format!("{name} {value} is outside {}..={}", range.start(), range.end()))
            }
        };
        check("device model opacity", self.opacity, MODEL_OPACITY_RANGE)?;
        check("device model tint", self.tint_strength, MODEL_TINT_RANGE)?;
        check("device model reflections", self.reflections, MODEL_REFLECTIONS_RANGE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_models_survive_a_file_and_old_files_show_them_all() {
        let changed = DeviceModelsConfig {
            controllers: false,
            base_stations: false,
            opacity: 0.5,
            tint: HexColor([1, 2, 3]),
            tint_strength: 0.4,
            reflections: 0.8,
            ..DeviceModelsConfig::default()
        };
        let text = toml::to_string(&changed).unwrap();
        assert_eq!(toml::from_str::<DeviceModelsConfig>(&text).unwrap(), changed);
        let old: DeviceModelsConfig = toml::from_str("").unwrap();
        assert_eq!(old, DeviceModelsConfig::default());
        assert!(old.controllers && old.trackers && old.base_stations && old.other);
    }

    #[test]
    fn device_model_values_out_of_range_are_refused() {
        assert!(DeviceModelsConfig::default().validate().is_ok());
        assert!(DeviceModelsConfig { opacity: 0.0, ..Default::default() }.validate().is_err());
        assert!(DeviceModelsConfig { tint_strength: f32::NAN, ..Default::default() }.validate().is_err());
        assert!(DeviceModelsConfig { reflections: 1.5, ..Default::default() }.validate().is_err());
    }
}
