//! # OpenVRX brand system
//!
//! One source of truth for how OpenVRX looks:
//!
//! * [`logo`] – geometry and animation sequences of the logo (a VR headset
//!   with a gear in its top-left corner),
//! * [`color`] – the six base swatches and the colors derived from them,
//! * [`look`] – everything a theme decides, as one value to store and hand on,
//! * [`elements`] – styles of single elements on top of a look,
//! * [`own_icon`] – pictures and colors of the user's for single icons, which
//!   `icon_paint` (feature `egui`) draws,
//! * [`raster`] / [`svg`] – icon rendering straight from the vector geometry,
//! * `ico` / `winres` (features `png` / `winres`) – `.ico` files and Windows
//!   resources (icon, version info, manifest) for every executable,
//! * `theme`, `styled`, `metrics`, `motion`, `widgets`, `mark` (feature `egui`, default) –
//!   the egui theme, fonts, sizes, animation helpers and widget kit used by the
//!   desktop app and the installer.

pub mod color;
pub mod elements;
pub mod logo;
pub mod look;
pub mod own_icon;
pub mod raster;
pub mod svg;

#[cfg(feature = "png")]
pub mod ico;
#[cfg(feature = "winres")]
pub mod winres;

#[cfg(feature = "egui")]
mod choices;
#[cfg(all(feature = "egui", windows))]
mod dwrite;
#[cfg(all(feature = "egui", target_os = "linux"))]
mod fontconfig;
#[cfg(all(feature = "egui", target_os = "macos"))]
mod no_font_list;
#[cfg(feature = "egui")]
mod fonts;
#[cfg(feature = "egui")]
pub mod gradient;
#[cfg(feature = "egui")]
mod headset;
#[cfg(feature = "egui")]
pub mod icon_paint;
#[cfg(feature = "egui")]
mod inputs;
#[cfg(feature = "egui")]
pub mod mark;
#[cfg(feature = "egui")]
pub mod metrics;
#[cfg(feature = "egui")]
pub mod motion;
#[cfg(feature = "egui")]
mod palette;
#[cfg(feature = "egui")]
pub mod styled;
#[cfg(feature = "egui")]
pub mod theme;
#[cfg(feature = "egui")]
pub mod widgets;

/// Phosphor icon glyphs (MIT licensed), rendered with the theme's icon font.
#[cfg(feature = "egui")]
pub use egui_phosphor::regular as icons;

/// Product name.
pub const PRODUCT_NAME: &str = "OpenVRX";
/// One-line description used under the wordmark.
pub const TAGLINE: &str = "The open VR runtime";
