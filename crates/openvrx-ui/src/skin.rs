//! The status window's appearance ("skin"): background (solid color,
//! gradient or picture), corner roundness, border, shadow, logo colors and
//! the device icons, which other lists of devices show in the same colors
//! ([`openvrx_assets::tint`]).  Everything here is edited in Settings → Personalize,
//! saved in `ui.toml` and a part of themes ([`crate::themes`]).
//!
//! The same background can also be used for the menus, the notifications and
//! the settings' sidebar ([`crate::prefs::Surfaces`]).

use egui::CornerRadius;
use openvrx_brand::color::{Rgb, Swatches};
use serde::{Deserialize, Serialize};

mod fill;
mod ink;
mod paint;
pub mod pictures;
mod presets;
mod small_text;

pub use fill::{Background, FillKind, ImageFit};
pub use ink::Ink;
pub use openvrx_assets::tint::{IconAnimation, IconSkin, IconTint};
pub use openvrx_brand::gradient::{Gradient, Rgba8};
pub use paint::{paint_background, paint_border, paint_logo, paint_shadow, BackgroundCache};
pub use presets::Basis;
pub use small_text::SmallText;

/// The window outline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Border {
    /// Draw a border.
    pub enabled: bool,
    /// Width in points.
    pub width: f32,
    /// Color.
    pub color: Rgba8,
}

impl Default for Border {
    fn default() -> Self {
        Border { enabled: true, width: 1.0, color: Rgba8::rgb(Swatches::COASTAL.slate).alpha(0.35) }
    }
}

/// When the logo's gear turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GearSpin {
    /// Never.
    Off,
    /// While the runtime starts or stops.
    #[default]
    Busy,
    /// Slowly, all the time the runtime runs.
    Always,
}

impl GearSpin {
    pub const ALL: [GearSpin; 3] = [GearSpin::Off, GearSpin::Busy, GearSpin::Always];

    pub fn label(self) -> &'static str {
        match self {
            GearSpin::Off => "Never",
            GearSpin::Busy => "While busy",
            GearSpin::Always => "Always",
        }
    }
}

/// The logo in the status window's title bar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogoSkin {
    /// Headset fill.
    pub visor: Gradient,
    /// Gear fill.
    pub gear: Gradient,
    /// Lens glow color.
    pub lens: Rgba8,
    /// When the gear spins.
    pub spin: GearSpin,
    /// Size in points.
    pub size: f32,
}

impl LogoSkin {
    /// Colors from a palette that stand out on a light or a dark background.
    pub fn colored(s: &Swatches, on_dark: bool) -> LogoSkin {
        let two = |a: Rgb, b: Rgb, angle: f32| Gradient { stops: vec![Rgba8::rgb(a), Rgba8::rgb(b)], angle, animate: false, speed: 1.0 };
        let (visor, gear) = if on_dark {
            (two(s.slate, s.sky, 35.0), two(s.sand, s.sand.shade(0.2), 90.0))
        } else {
            (two(s.slate.shade(0.35), s.slate, 35.0), two(s.sand.shade(0.3), s.sand.shade(0.45), 90.0))
        };
        LogoSkin { visor, gear, lens: Rgba8::rgb(s.ice), spin: GearSpin::Busy, size: 20.0 }
    }
}

impl Default for LogoSkin {
    fn default() -> Self {
        LogoSkin::colored(&Swatches::COASTAL, false)
    }
}

/// Everything about the status window's look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Skin {
    /// Background fill.
    pub background: Background,
    /// Corner roundness in points.
    pub corner_radius: f32,
    /// Outline.
    pub border: Border,
    /// Soft drop shadow around the window.
    pub shadow: bool,
    /// Window opacity (0.4..1).
    pub opacity: f32,
    /// Text color (`None`: chosen for contrast with the background).
    pub text: Option<Rgba8>,
    /// Title-bar logo.
    pub logo: LogoSkin,
    /// Show the title next to the logo.
    pub show_title: bool,
    /// Device icons.
    pub icons: IconSkin,
    /// Keep the status window above other windows.
    pub always_on_top: bool,
}

impl Default for Skin {
    fn default() -> Self {
        Skin {
            background: Background::default(),
            corner_radius: Skin::CORNER_RADIUS,
            border: Border::default(),
            shadow: true,
            opacity: 1.0,
            text: None,
            logo: LogoSkin::default(),
            show_title: true,
            icons: IconSkin::default(),
            always_on_top: false,
        }
    }
}

/// Whether settings or a style file were saved when the status window was
/// larger.  Only those versions had a battery setting among the icons.
pub fn saved_for_larger_window(file: &toml::Table) -> bool {
    let icons = file.get("skin").and_then(|skin| skin.get("icons"));
    icons.and_then(|icons| icons.get("battery")).is_some_and(toml::Value::is_bool)
}

impl Skin {
    /// The corner radius with the normal corner style.
    pub const CORNER_RADIUS: f32 = 12.0;

    /// The window's corners.
    pub fn radius(&self) -> CornerRadius {
        CornerRadius::same(self.corner_radius.round().clamp(0.0, 255.0) as u8)
    }

    /// Clamp everything into its valid range.
    pub fn sanitize(&mut self) {
        self.background.gradient.sanitize();
        self.logo.visor.sanitize();
        self.logo.gear.sanitize();
        self.icons.gradient.sanitize();
        self.icons.tidy();
        let [x, y] = &mut self.background.center;
        for (value, range, stock) in [
            (&mut self.corner_radius, 0.0..=40.0, Self::CORNER_RADIUS),
            (&mut self.border.width, 0.5..=8.0, 1.0),
            (&mut self.opacity, 0.4..=1.0, 1.0),
            (&mut self.background.dim, 0.0..=0.85, 0.25),
            (x, 0.0..=1.0, 0.5),
            (y, 0.0..=1.0, 0.5),
            (&mut self.logo.size, 14.0..=28.0, 20.0),
            (&mut self.icons.size, 24.0..=128.0, 32.0),
            (&mut self.icons.spacing, 0.0..=48.0, 13.0),
        ] {
            *value = if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { stock };
        }
    }

    /// Fit a style that was saved when the status window was larger to its
    /// size now: what still has an old default gets the new one.
    pub fn resize_old_defaults(&mut self) {
        let now = Skin::default();
        for (value, old, new) in [
            (&mut self.icons.size, 56.0, now.icons.size),
            (&mut self.icons.spacing, 14.0, now.icons.spacing),
            (&mut self.logo.size, 26.0, now.logo.size),
            (&mut self.corner_radius, 16.0, now.corner_radius),
        ] {
            if *value == old {
                *value = new;
            }
        }
        // The small logo needs stronger colors.
        let s = Swatches::COASTAL;
        for (value, old, new) in [(&mut self.logo.visor, [s.slate, s.sky], now.logo.visor), (&mut self.logo.gear, [s.sand, s.taupe], now.logo.gear)] {
            if !value.animate && value.stops == old.map(Rgba8::rgb) {
                *value = new;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_in_their_ranges() {
        let mut skin = Skin { corner_radius: f32::NAN, opacity: 0.0, ..Skin::default() };
        skin.background.center = [-1.0, f32::INFINITY];
        skin.background.gradient.stops.clear();
        skin.icons.size = 1000.0;
        skin.sanitize();
        assert_eq!((skin.corner_radius, skin.opacity, skin.background.center, skin.icons.size), (12.0, 0.4, [0.0, 0.5], 128.0));
        assert!(!skin.background.gradient.stops.is_empty());
    }

    #[test]
    fn only_old_files_count_as_saved_for_the_larger_window() {
        let old = |text: &str| saved_for_larger_window(&toml::from_str(text).unwrap());
        assert!(old("[skin.icons]\nbattery = true\n"));
        assert!(!old("[skin.icons]\nsize = 56.0\n") && !old("") && !old("skin = 3"));
        let now = toml::Table::from_iter([("skin".to_owned(), toml::Value::try_from(Skin::default()).unwrap())]);
        assert!(!saved_for_larger_window(&now));
    }
}
