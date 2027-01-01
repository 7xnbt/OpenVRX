//! The colours of the whole picture, in the headset and in the VR View: a few
//! sliders, and ready-made looks that set them.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// How the finished picture is changed.  The stock values leave it as it is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorConfig {
    /// How much light there is; 1 leaves it as it is.
    pub brightness: f32,
    /// How far light and dark are apart around a middle grey; 1 leaves them as
    /// they are.
    pub contrast: f32,
    /// 0 is black and white, 1 leaves the colours as they are.
    pub saturation: f32,
    /// From cool (-1) to warm (1).
    pub warmth: f32,
    /// Above 1 the dark parts are brighter, below it darker.
    pub gamma: f32,
    /// From green (-1) to magenta (1).
    pub tint: f32,
}

pub const BRIGHTNESS_RANGE: RangeInclusive<f32> = 0.5..=1.5;
pub const CONTRAST_RANGE: RangeInclusive<f32> = 0.6..=1.4;
pub const SATURATION_RANGE: RangeInclusive<f32> = 0.0..=2.0;
pub const WARMTH_RANGE: RangeInclusive<f32> = -1.0..=1.0;
pub const GAMMA_RANGE: RangeInclusive<f32> = 0.7..=1.4;
pub const TINT_RANGE: RangeInclusive<f32> = -1.0..=1.0;

impl ColorConfig {
    /// Changes nothing.
    pub const NEUTRAL: Self = Self { brightness: 1.0, contrast: 1.0, saturation: 1.0, warmth: 0.0, gamma: 1.0, tint: 0.0 };

    /// Whether the picture stays as it is.
    pub fn is_neutral(&self) -> bool {
        *self == Self::NEUTRAL
    }

    /// The same with the stock value for every number that isn't one or is out
    /// of its range.
    pub fn checked(self) -> Self {
        let or_stock = |value: f32, range: RangeInclusive<f32>, stock: f32| if range.contains(&value) { value } else { stock };
        let stock = Self::NEUTRAL;
        Self {
            brightness: or_stock(self.brightness, BRIGHTNESS_RANGE, stock.brightness),
            contrast: or_stock(self.contrast, CONTRAST_RANGE, stock.contrast),
            saturation: or_stock(self.saturation, SATURATION_RANGE, stock.saturation),
            warmth: or_stock(self.warmth, WARMTH_RANGE, stock.warmth),
            gamma: or_stock(self.gamma, GAMMA_RANGE, stock.gamma),
            tint: or_stock(self.tint, TINT_RANGE, stock.tint),
        }
    }

    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        for (name, value, range) in [
            ("brightness", self.brightness, BRIGHTNESS_RANGE),
            ("contrast", self.contrast, CONTRAST_RANGE),
            ("saturation", self.saturation, SATURATION_RANGE),
            ("warmth", self.warmth, WARMTH_RANGE),
            ("gamma", self.gamma, GAMMA_RANGE),
            ("tint", self.tint, TINT_RANGE),
        ] {
            if !range.contains(&value) {
                return Err(format!("color {name} {value} outside {}..{}", range.start(), range.end()));
            }
        }
        Ok(())
    }
}

impl Default for ColorConfig {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// A ready-made look, which sets all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorLook {
    /// As the picture is.
    Natural,
    /// Stronger colours.
    Vivid,
    /// Like in the evening.
    Warm,
    /// Like in the shade.
    Cool,
    /// Calmer, with less contrast.
    Soft,
    /// Without colours.
    BlackAndWhite,
}

impl ColorLook {
    /// Every look, in the order the settings show them.
    pub const ALL: [Self; 6] = [Self::Natural, Self::Vivid, Self::Warm, Self::Cool, Self::Soft, Self::BlackAndWhite];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural",
            Self::Vivid => "Vivid",
            Self::Warm => "Warm",
            Self::Cool => "Cool",
            Self::Soft => "Soft",
            Self::BlackAndWhite => "Black and white",
        }
    }

    /// What it sets.
    pub fn config(self) -> ColorConfig {
        let natural = ColorConfig::NEUTRAL;
        match self {
            Self::Natural => natural,
            Self::Vivid => ColorConfig { contrast: 1.1, saturation: 1.15, ..natural },
            Self::Warm => ColorConfig { warmth: 0.4, ..natural },
            Self::Cool => ColorConfig { warmth: -0.35, ..natural },
            Self::Soft => ColorConfig { contrast: 0.85, saturation: 0.85, warmth: 0.1, ..natural },
            Self::BlackAndWhite => ColorConfig { contrast: 1.05, saturation: 0.0, ..natural },
        }
    }

    /// The look a configuration has, if it is one of these.
    pub fn of(config: &ColorConfig) -> Option<Self> {
        Self::ALL.into_iter().find(|look| look.config() == *config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_is_allowed_and_known_again() {
        for look in ColorLook::ALL {
            let config = look.config();
            config.validate().unwrap_or_else(|e| panic!("{}: {e}", look.label()));
            assert_eq!(ColorLook::of(&config), Some(look));
            assert_eq!(config.is_neutral(), look == ColorLook::Natural);
        }
        assert_eq!(ColorLook::of(&ColorConfig { tint: 0.1, ..ColorConfig::NEUTRAL }), None);
        assert_eq!(ColorConfig::default(), ColorConfig::NEUTRAL);
    }

    #[test]
    fn a_bad_number_in_the_file_changes_nothing_and_keeps_the_others() {
        let text = "[compositor]\nrender_scale = 1.5\n[compositor.color]\n\
                    brightness = 7.0\ncontrast = nan\nsaturation = 0.5\nwarmth = -3\ngamma = 0.0\ntint = inf\n";
        let config = crate::parse(text).unwrap();
        assert_eq!(config.compositor.color, ColorConfig { saturation: 0.5, ..ColorConfig::NEUTRAL });
        assert_eq!(config.compositor.render_scale, 1.5);
        // Nobody else may set such a thing.
        for wrong in [f32::NAN, f32::INFINITY, -9.0, 9.0] {
            let all = ColorConfig { brightness: wrong, contrast: wrong, saturation: wrong, warmth: wrong, gamma: wrong, tint: wrong };
            assert_eq!(all.checked(), ColorConfig::NEUTRAL);
            let mut config = crate::RuntimeConfig::default();
            config.compositor.color.gamma = wrong;
            assert!(config.validate().is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_file_without_it_and_one_with_it_are_read() {
        assert!(crate::parse("[compositor]\nrender_scale = 1.5\n").unwrap().compositor.color.is_neutral());
        let mut config = crate::RuntimeConfig::default();
        config.compositor.color = ColorLook::Warm.config();
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(crate::parse(&text).unwrap(), config);
        assert!(text.contains("[compositor.color]\n"), "a table of its own, which older versions leave out: {text}");
    }
}
