//! The surroundings drawn in the VR View.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use openvrx_brand::color::{Rgb, Swatches};
use openvrx_assets::backgrounds::Picture;
use openvrx_config::headset::{background_of_today, DEFAULT_BACKGROUND};
use openvrx_config::{DomeConfig, EnvironmentConfig, HexColor, RuntimeConfig};
use serde::{Deserialize, Serialize};

use crate::render::SceneColors;

/// The default environment drawn in the VR View.  The headset's is a setting
/// of the runtime, see [`HeadsetEnvironment`].
///
/// Files of earlier versions may still have a time of day, haze, dunes, dust
/// (`particles`), a sky colour and the choice of a sky OpenVRX drew itself
/// (`drawn`); those settings are gone and are ignored.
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
    /// Color at the horizon, and above it where there is no picture.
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
    /// A panorama picture (2:1) of the user's own, instead of the background.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panorama: Option<PathBuf>,
    /// Which background, by its name in `openvrx_config::headset::BACKGROUNDS`;
    /// empty is none.  (Earlier versions showed SteamVR's.)
    #[serde(alias = "steamvr_background", deserialize_with = "background_of_today")]
    pub background: String,
    /// Which size the picture has around the play area.
    pub dome: DomeConfig,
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
            background: DEFAULT_BACKGROUND.to_owned(),
            dome: DomeConfig::default(),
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
        self.dome = self.dome.usable();
    }

    /// The picture all around, if any: the user's own panorama, else the
    /// background, as in the headset.
    pub fn picture(&self) -> Option<Picture> {
        self.for_picture().picture(Picture::included)
    }

    /// Only what decides the picture, in the runtime's terms.
    fn for_picture(&self) -> EnvironmentConfig {
        EnvironmentConfig {
            enabled: self.enabled,
            panorama: self.panorama.clone(),
            background: self.background.clone(),
            ..EnvironmentConfig::default()
        }
    }

    /// `look`'s surroundings with these settings' choice of what is shown:
    /// the environment at all, the play area and the devices.  Its size stays
    /// as well, which suits a room rather than a look.
    pub fn with_look_of(&self, look: &EnvironmentPrefs) -> EnvironmentPrefs {
        let EnvironmentPrefs { enabled, play_area, show_devices, dome, .. } = *self;
        EnvironmentPrefs { enabled, play_area, show_devices, dome, ..look.clone() }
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
            background: self.background.clone(),
            dome: self.dome,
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

        env.dome = DomeConfig { enabled: true, size: 7.0, camera_height: 1.3 };
        assert!(headset.step(env.for_headset(&swatches), &mut config));
        assert_eq!(config.environment.dome, env.dome, "the place has the same size there");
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
                   sky = \"#ACD1E9\"\nhorizon = \"#112233\"\nbrightness = 0.5\ndrawn = true\n";
        let env: EnvironmentPrefs = toml::from_str(old).unwrap();
        assert_eq!((env.horizon, env.ground, env.brightness), (Rgb(0x11, 0x22, 0x33), Rgb(0, 0, 0), 0.5));
        assert_eq!(env.background, DEFAULT_BACKGROUND, "instead of the sky OpenVRX drew");
        assert_eq!((env.dome, env.dome.enabled), (DomeConfig::default(), false), "endlessly far away as before");
        // Who had chosen one of SteamVR's backgrounds gets the one like it.
        let env: EnvironmentPrefs = toml::from_str("steamvr_background = \"night_mountains.png\"\nbrightness = 0.5").unwrap();
        assert_eq!((env.background.as_str(), env.brightness), ("mountain_night", 0.5));
        assert_eq!(env.picture(), Picture::included("mountain_night"));
        let written = toml::to_string(&env).unwrap();
        for old in ["dunes", "particles", "time_of_day", "fog", "sky", "drawn"] {
            assert!(!written.lines().any(|line| line.starts_with(&format!("{old} ="))), "{old} is written again: {written}");
        }
    }

    #[test]
    fn a_picture_of_ones_own_goes_before_the_background_here_and_in_the_headset() {
        let mut env = EnvironmentPrefs { background: "dunes".into(), ..EnvironmentPrefs::default() };
        assert_eq!(env.picture(), Picture::included("dunes"));
        assert_eq!(env.for_headset(&Swatches::default()).background, "dunes");
        env.panorama = Some("hall.jpg".into());
        assert_eq!(env.picture(), Some(Picture::Own("hall.jpg".into())));
        (env.panorama, env.background) = (None, String::new());
        assert_eq!(env.picture(), None, "plain colors");
    }

    #[test]
    fn numbers_stay_in_their_ranges() {
        let mut env = EnvironmentPrefs { grid_spacing: 0.0, brightness: f32::INFINITY, ..EnvironmentPrefs::default() };
        env.dome = DomeConfig { enabled: true, size: 1e9, camera_height: f32::NAN };
        env.sanitize();
        assert_eq!((env.grid_spacing, env.brightness), (0.25, 1.0));
        assert_eq!(env.dome, DomeConfig { enabled: true, size: 100.0, ..DomeConfig::default() });
        let mut stock = EnvironmentPrefs::default();
        stock.sanitize();
        assert_eq!(stock, EnvironmentPrefs::default());
    }

    #[test]
    fn a_look_leaves_what_is_shown_alone() {
        let dome = DomeConfig { enabled: true, size: 6.0, ..DomeConfig::default() };
        let mine = EnvironmentPrefs { enabled: false, play_area: false, dome, ..EnvironmentPrefs::default() };
        let look = EnvironmentPrefs { horizon: Rgb(1, 2, 3), show_devices: false, grid: false, ..EnvironmentPrefs::default() };
        let both = mine.with_look_of(&look);
        assert_eq!((both.enabled, both.play_area, both.show_devices), (false, false, true));
        assert_eq!((both.horizon, both.grid), (Rgb(1, 2, 3), false));
        assert_eq!(both.dome, dome, "another theme doesn't change the size of the place");
    }
}
