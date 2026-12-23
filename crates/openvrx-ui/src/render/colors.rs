//! The colors of the surroundings, in linear light.

use openvrx_brand::color::{Rgb, Swatches};

use crate::prefs::EnvironmentPrefs;

/// How fast the floor fades into the horizon's color, per meter.  A light
/// haze, which keeps the far grid lines from flickering; it is no setting.
const FOG: f32 = 0.012;
/// Where the sun stands, from 0 (dawn) over 0.5 (noon) to 1 (dusk).  The
/// time of day is no setting; this is the one it had by default.
const SUN: f32 = 0.42;

/// Linear-light colors of the surroundings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneColors {
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground_haze: [f32; 3],
    pub sun_dir: [f32; 3],
    pub sun_color: [f32; 3],
    pub sky_ambient: [f32; 3],
    pub ground_ambient: [f32; 3],
    pub sand: [f32; 3],
    pub sand_dark: [f32; 3],
    pub grid: [f32; 3],
    pub glow: [f32; 3],
    pub fog: [f32; 3],
    pub fog_density: f32,
    pub highlight: [f32; 3],
    /// Everything is multiplied by this.
    pub brightness: f32,
}

fn lin(c: Rgb) -> [f32; 3] {
    let l = c.to_linear();
    [l[0], l[1], l[2]]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn scale3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

impl SceneColors {
    /// The colors of `env` in a theme made of these swatches.  Above the
    /// horizon is its color, too.
    pub fn of(env: &EnvironmentPrefs, s: &Swatches) -> SceneColors {
        let mut colors = if env.enabled {
            let mut colors = SceneColors::sunlit(s, SUN);
            colors.sand = lin(env.ground);
            colors.sand_dark = lin(env.ground.shade(0.16));
            if let Some(grid) = env.grid_color {
                colors.grid = lin(grid);
            }
            colors.with_sky(Some(lin(env.horizon)), Some(lin(env.horizon)))
        } else {
            SceneColors::plain(s)
        };
        colors.brightness = env.brightness;
        colors
    }

    /// The same colors below another sky; what depends on the sky follows.
    pub fn with_sky(mut self, zenith: Option<[f32; 3]>, horizon: Option<[f32; 3]>) -> SceneColors {
        self.zenith = zenith.unwrap_or(self.zenith);
        self.horizon = horizon.unwrap_or(self.horizon);
        self.fog = self.horizon;
        self.ground_haze = lerp3(self.horizon, self.sand, 0.4);
        self.sky_ambient = lerp3(self.zenith, self.horizon, 0.5);
        self.ground_ambient = scale3(self.sand, 0.45);
        self
    }

    /// Colors for `swatches` at `time_of_day` (0 dawn, 0.5 noon, 1 dusk).
    fn sunlit(s: &Swatches, time_of_day: f32) -> SceneColors {
        let t = time_of_day.clamp(0.0, 1.0);
        // Noon-ness: 0 at dawn/dusk, 1 at noon.
        let noon = 1.0 - (t - 0.5).abs() * 2.0;
        let elevation = (6.0f32 + 58.0 * noon.powf(0.8)).to_radians();
        let azimuth = (-70.0f32 + 140.0 * t).to_radians();
        let sun_dir = [azimuth.sin() * elevation.cos(), elevation.sin(), -azimuth.cos() * elevation.cos()];
        let warm = lin(s.sand.mix(Rgb(255, 170, 110), 0.35));
        let white = [1.0, 0.97, 0.92];
        let sun_color = scale3(lerp3(warm, white, noon), 1.35 + 0.35 * noon);
        let zenith = lerp3(lin(s.slate.mix(s.sky, 0.35)), lin(s.sky.shade(0.12)), noon);
        let horizon = lerp3(lin(s.sand.mix(s.ice, 0.35)), lin(s.ice.mix(s.sky, 0.3)), noon);
        let sand = lin(s.sand);
        let none = [0.0; 3];
        SceneColors {
            zenith,
            horizon,
            ground_haze: none,
            sun_dir,
            sun_color,
            sky_ambient: none,
            ground_ambient: none,
            sand,
            sand_dark: lin(s.sand.mix(s.taupe, 0.45)),
            grid: lin(s.slate),
            glow: scale3(lin(s.sky.mix(s.ice, 0.3)), 1.1),
            fog: none,
            fog_density: FOG,
            highlight: lin(s.sky),
            brightness: 1.0,
        }
        .with_sky(None, None)
    }

    /// A neutral backdrop for "environment off".
    fn plain(s: &Swatches) -> SceneColors {
        let mut c = SceneColors::sunlit(s, 0.5);
        c.zenith = lin(s.slate.shade(0.55));
        c.horizon = lin(s.slate.shade(0.3));
        c.ground_haze = lin(s.slate.shade(0.6));
        c.fog = c.ground_haze;
        c.sand = lin(s.slate.shade(0.62));
        c.sand_dark = c.sand;
        c.grid = lin(s.sky);
        c.fog_density = 0.03;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stock_surroundings_are_black_with_the_palettes_grid() {
        let colors = SceneColors::of(&EnvironmentPrefs::default(), &Swatches::COASTAL);
        assert!((colors.fog_density - 0.012).abs() < 1e-6, "{}", colors.fog_density);
        assert_eq!(colors.brightness, 1.0);
        assert_eq!((colors.zenith, colors.horizon, colors.sand), ([0.0; 3], [0.0; 3], [0.0; 3]));
        assert_eq!(colors.grid, lin(Swatches::COASTAL.slate));
        assert_eq!(colors.fog, colors.horizon);
    }

    #[test]
    fn chosen_colors_are_used_as_they_are_and_the_sky_is_the_horizons() {
        let env = EnvironmentPrefs {
            horizon: Rgb(200, 90, 40),
            ground: Rgb(30, 60, 30),
            grid_color: Some(Rgb(255, 0, 255)),
            brightness: 0.5,
            ..EnvironmentPrefs::default()
        };
        let colors = SceneColors::of(&env, &Swatches::COASTAL);
        assert_eq!(colors.zenith, lin(Rgb(200, 90, 40)));
        assert_eq!((colors.horizon, colors.fog), (lin(Rgb(200, 90, 40)), lin(Rgb(200, 90, 40))), "the ground fades into the horizon");
        assert_eq!((colors.sand, colors.grid), (lin(Rgb(30, 60, 30)), lin(Rgb(255, 0, 255))));
        assert_eq!((colors.fog_density, colors.brightness), (FOG, 0.5));
    }

    #[test]
    fn without_the_environment_only_the_brightness_counts() {
        let off = EnvironmentPrefs { enabled: false, ..EnvironmentPrefs::default() };
        let chosen = EnvironmentPrefs { ground: Rgb(255, 0, 0), horizon: Rgb(0, 0, 255), ..off.clone() };
        assert_eq!(SceneColors::of(&off, &Swatches::COASTAL), SceneColors::of(&chosen, &Swatches::COASTAL));
        assert_eq!(SceneColors::of(&EnvironmentPrefs { brightness: 0.4, ..off }, &Swatches::COASTAL).brightness, 0.4);
    }
}
