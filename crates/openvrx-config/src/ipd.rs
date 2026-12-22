//! The distance between the eyes that the headset is drawn for.
//!
//! Like the IPD Override setting of the Oasis driver for WMR headsets, and
//! like the IPD Override driver for SteamVR: in Manual the user's number
//! replaces whatever the headset reports, on any headset.  Only where the
//! two eyes are rendered moves; the lenses stay where they are.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// The distance between the eyes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IpdConfig {
    /// Manual: draw the eyes `millimetres` apart.  Auto (false): use what
    /// the headset reports.
    pub manual: bool,
    /// The distance in Manual, in millimetres.
    pub millimetres: f32,
}

/// The distances the override allows, in millimetres, as in the IPD
/// Override driver.
pub const MILLIMETRES_RANGE: RangeInclusive<f32> = 40.0..=150.0;

impl Default for IpdConfig {
    fn default() -> Self {
        Self { manual: false, millimetres: 63.0 }
    }
}

impl IpdConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        let mm = self.millimetres;
        if !mm.is_finite() || !MILLIMETRES_RANGE.contains(&mm) {
            return Err(format!("IPD override {mm} mm outside {}..{}", MILLIMETRES_RANGE.start(), MILLIMETRES_RANGE.end()));
        }
        Ok(())
    }

    /// The distance to draw the eyes at, in metres, or `None` for the
    /// headset's own.
    pub fn override_metres(&self) -> Option<f32> {
        self.manual.then_some(self.millimetres / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_is_the_default_and_manual_gives_metres() {
        assert!(IpdConfig::default().validate().is_ok());
        assert_eq!(IpdConfig::default().override_metres(), None);
        let manual: IpdConfig = toml::from_str("manual = true\nmillimetres = 80.0").unwrap();
        assert_eq!(manual.override_metres(), Some(0.08));
        assert!(IpdConfig { millimetres: 151.0, ..IpdConfig::default() }.validate().is_err());
        assert!(IpdConfig { millimetres: f32::NAN, ..IpdConfig::default() }.validate().is_err());
    }
}
