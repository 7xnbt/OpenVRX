//! The surroundings drawn in the VR View.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use openvrx_brand::color::{Rgb, Swatches};
use openvrx_config::headset::STEAMVR_DEFAULT_BACKGROUND;
use openvrx_config::{EnvironmentConfig, HexColor, RuntimeConfig};
use serde::{Deserialize, Serialize};

use crate::render::SceneColors;

/// The default environment drawn in the VR View.  The headset's is a setting
/// of the runtime, see [`HeadsetEnvironment`].
///
/// Files of earlier versions may still have a time of day, haze, dunes, dust
/// (`particles`) and a sky colour; those settings are gone and are ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvironmentPrefs {
    /// Draw the environment at all (off: a plain backdrop).
    pub enabled: bool,
    /// Floor grid.
    pub grid: bool,
    /// Glowing play-area outline.
    pub play_area: bool,
    /// Render the device models.
    pub show_devices: bool,
    /// Color at the horizon, and of the drawn sky above it.
    pub horizon: Rgb,
    /// Color of the ground.
    pub ground: Rgb,
    /// Color of the floor grid (`None`: from the theme's colors).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid_color: Option<Rgb>,
    /// Distance between the lines of the floor grid in meters.
    pub grid_spacing: f32,
    /// Brightness of everything, 1 is normal.
    pub brightness: f32,
    /// A panorama picture (2:1) of the user's own, instead of SteamVR's
    /// background or the drawn sky.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panorama: Option<PathBuf>,
    /// Draw OpenVRX's sky and ground instead of SteamVR's background.  Only
    /// counts without a panorama of the user's.
    pub drawn: bool,
    /// Which of SteamVR's backgrounds, by its file name.
    pub steamvr_background: String,
}

impl Default for EnvironmentPrefs {
    fn default() -> Self {
        EnvironmentPrefs {
            enabled: true,
            grid: true,
            play_area: true,
            show_devices: true,
            horizon: Rgb(0, 0, 0),
            ground: Rgb(0, 0, 0),
            grid_color: None,
            grid_spacing: 1.0,
            brightness: 1.0,
            panorama: None,
            drawn: false,
            steamvr_background: STEAMVR_DEFAULT_BACKGROUND.to_owned(),
        }
    }
}

impl EnvironmentPrefs {
    pub const GRID_SPACING: RangeInclusive<f32> = 0.25..=2.0;
    pub const BRIGHTNESS: RangeInclusive<f32> = 0.3..=1.7;

    /// Keep the numbers in their ranges.
    pub fn sanitize(&mut self) {
        let stock = EnvironmentPrefs::default();
        for (value, range, stock) in [
            (&mut self.grid_spacing, Self::GRID_SPACING, stock.grid_spacing),
            (&mut self.brightness, Self::BRIGHTNESS, stock.brightness),
        ] {
            *value = if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { stock };
        }
    }

    /// The picture all around, if any: the user's own panorama, else
    /// SteamVR's background, as in the headset.
    pub fn picture(&self) -> Option<PathBuf> {
        self.for_picture().picture(openvrx_assets::backgrounds::steamvr_background)
    }

    /// Only what decides the picture, in the runtime's terms.
    fn for_picture(&self) -> EnvironmentConfig {
        EnvironmentConfig {
            enabled: self.enabled,
            panorama: self.panorama.clone(),
            drawn: self.drawn,
            steamvr_background: self.steamvr_background.clone(),
            ..EnvironmentConfig::default()
        }
    }

    /// `look`'s surroundings with these settings' choice of what is shown:
    /// the environment at all, the play area and the devices.
    pub fn with_look_of(&self, look: &EnvironmentPrefs) -> EnvironmentPrefs {
        EnvironmentPrefs { enabled: self.enabled, play_area: self.play_area, show_devices: self.show_devices, ..look.clone() }
    }
}

impl EnvironmentPrefs {
    /// These surroundings as the headset can show them, in a theme made of
    /// `swatches`.
    pub fn for_headset(&self, swatches: &Swatches) -> EnvironmentConfig {
        let colors = SceneColors::of(self, swatches);
        let hex = |linear| {
            let Rgb(r, g, b) = Rgb::from_linear(linear);
            HexColor([r, g, b])
        };
        EnvironmentConfig {
            enabled: self.enabled,
            horizon: hex(colors.horizon),
            ground: hex(colors.sand),
            grid: hex(colors.grid),
            floor_grid: self.grid,
            brightness: self.brightness,
            panorama: self.panorama.clone(),
            drawn: self.drawn,
            steamvr_background: self.steamvr_background.clone(),
        }
    }
}

/// How the runtime's surroundings, those in the headset, follow these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeadsetEnvironment {
    /// They follow.
    pub follow: bool,
    /// What the runtime was told last.  Somebody may have changed it there
    /// since, in the dashboard for example, and that stays until something
    /// is changed here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<EnvironmentConfig>,
}

impl Default for HeadsetEnvironment {
    fn default() -> Self {
        HeadsetEnvironment { follow: true, sent: None }
    }
}

impl HeadsetEnvironment {
    /// Turn following on, from what the headset has now.
    pub fn start(&mut self, now: &EnvironmentConfig) {
        *self = HeadsetEnvironment { follow: true, sent: Some(now.clone()) };
    }

    /// Put `wanted` into the runtime's settings if it is new.  Returns
    /// whether they changed.
    pub fn step(&mut self, wanted: EnvironmentConfig, config: &mut RuntimeConfig) -> bool {
        if !self.follow || self.sent.as_ref() == Some(&wanted) {
            return false;
        }
        // The first time, surroundings that somebody chose before the app
        // knew about them are left alone.
        let chosen = self.sent.is_none() && config.environment != EnvironmentConfig::default();
        self.sent = Some(wanted.clone());
        if chosen || config.environment == wanted {
            return false;
        }
        config.environment = wanted;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headset_gets_what_changes_here_and_keeps_what_changes_there() {
        let swatches = Swatches::default();
        let mut env = EnvironmentPrefs { horizon: Rgb(1, 2, 3), ..EnvironmentPrefs::default() };
        let mut config = RuntimeConfig::default();
        let mut headset = HeadsetEnvironment::default();
        assert!(headset.step(env.for_headset(&swatches), &mut config));
        assert_eq!(config.environment.horizon, HexColor([1, 2, 3]));
        assert!(!headset.step(env.for_headset(&swatches), &mut config), "once is enough");
        // Somebody turns the grid off in the headset.
        config.environment.floor_grid = false;
        assert!(!headset.step(env.for_headset(&swatches), &mut config));
        env.brightness = 0.5;
        assert!(headset.step(env.for_headset(&swatches), &mut config));
        assert_eq!((config.environment.brightness, config.environment.floor_grid), (0.5, true));
        config.validate().unwrap();

        headset.follow = false;
        env.brightness = 1.2;
        assert!(!headset.step(env.for_headset(&swatches), &mut config));
        headset.start(&config.environment);
        assert!(headset.step(env.for_headset(&swatches), &mut config));
    }

    #[test]
    fn surroundings_chosen_before_stay() {
        let mut config = RuntimeConfig::default();
        config.environment.ground = HexColor([9, 9, 9]);
        let mut headset = HeadsetEnvironment::default();
        assert!(!headset.step(EnvironmentPrefs::default().for_headset(&Swatches::default()), &mut config));
        assert_eq!(config.environment.ground, HexColor([9, 9, 9]));
    }

    #[test]
    fn the_stock_ground_and_horizon_are_black_here_and_in_the_headset() {
        let env = EnvironmentPrefs::default();
        assert_eq!((env.horizon, env.ground), (Rgb(0, 0, 0), Rgb(0, 0, 0)));
        let headset = env.for_headset(&Swatches::default());
        assert_eq!((headset.horizon, headset.ground), (HexColor([0, 0, 0]), HexColor([0, 0, 0])));
    }

    #[test]
    fn settings_of_earlier_versions_still_load() {
        let old = "enabled = true\ndunes = false\nparticles = false\ntime_of_day = 0.8\nfog = 0.6\n\
                   sky = \"#ACD1E9\"\nhorizon = \"#112233\"\nbrightness = 0.5\n";
        let env: EnvironmentPrefs = toml::from_str(old).unwrap();
        assert_eq!((env.horizon, env.ground, env.brightness), (Rgb(0x11, 0x22, 0x33), Rgb(0, 0, 0), 0.5));
        let written = toml::to_string(&env).unwrap();
        for old in ["dunes", "particles", "time_of_day", "fog", "sky"] {
            assert!(!written.lines().any(|line| line.starts_with(&format!("{old} ="))), "{old} is written again: {written}");
        }
    }

    #[test]
    fn numbers_stay_in_their_ranges() {
        let mut env = EnvironmentPrefs { grid_spacing: 0.0, brightness: f32::INFINITY, ..EnvironmentPrefs::default() };
        env.sanitize();
        assert_eq!((env.grid_spacing, env.brightness), (0.25, 1.0));
        let mut stock = EnvironmentPrefs::default();
        stock.sanitize();
        assert_eq!(stock, EnvironmentPrefs::default());
    }

    #[test]
    fn a_look_leaves_what_is_shown_alone() {
        let mine = EnvironmentPrefs { enabled: false, play_area: false, ..EnvironmentPrefs::default() };
        let look = EnvironmentPrefs { horizon: Rgb(1, 2, 3), show_devices: false, grid: false, ..EnvironmentPrefs::default() };
        let both = mine.with_look_of(&look);
        assert_eq!((both.enabled, both.play_area, both.show_devices), (false, false, true));
        assert_eq!((both.horizon, both.grid), (Rgb(1, 2, 3), false));
    }
}
