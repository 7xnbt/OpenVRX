//! What the background is filled with.  The colors and gradients in it, in
//! the logo and in the icons are [`openvrx_brand::gradient`]'s.

use std::path::PathBuf;

use openvrx_brand::gradient::{Gradient, Rgba8};
use serde::{Deserialize, Serialize};

/// How the background is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FillKind {
    /// One color (the first gradient stop).
    Solid,
    /// Straight gradient at an angle.
    #[default]
    Linear,
    /// Gradient outward from a center point.
    Radial,
    /// A picture.
    Image,
}

impl FillKind {
    pub const ALL: [FillKind; 4] = [FillKind::Solid, FillKind::Linear, FillKind::Radial, FillKind::Image];

    pub fn label(self) -> &'static str {
        match self {
            FillKind::Solid => "Solid",
            FillKind::Linear => "Linear",
            FillKind::Radial => "Radial",
            FillKind::Image => "Image",
        }
    }
}

/// How a picture fills the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    /// Fill the window, cropping the picture.
    #[default]
    Cover,
    /// Show the whole picture, letterboxed.
    Contain,
    /// Stretch to the window.
    Stretch,
    /// Repeat at its natural size.
    Tile,
}

impl ImageFit {
    pub const ALL: [ImageFit; 4] = [ImageFit::Cover, ImageFit::Contain, ImageFit::Stretch, ImageFit::Tile];

    pub fn label(self) -> &'static str {
        match self {
            ImageFit::Cover => "Fill",
            ImageFit::Contain => "Fit",
            ImageFit::Stretch => "Stretch",
            ImageFit::Tile => "Tile",
        }
    }
}

/// The status window background.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Background {
    /// Solid, gradient or picture.
    pub kind: FillKind,
    /// Colors (Solid uses the first one).
    pub gradient: Gradient,
    /// Center of a radial gradient (0..1 of the window).
    pub center: [f32; 2],
    /// Picture file.
    pub image: Option<PathBuf>,
    /// How the picture fills the window.
    pub fit: ImageFit,
    /// Darken (or lighten, in light mode) a picture so text stays readable.
    pub dim: f32,
}

impl Background {
    /// How much it hides of what is behind it, where it hides the least.
    pub fn least_opacity(&self) -> f32 {
        let alpha = |stop: &Rgba8| f32::from(stop.0[3]) / 255.0;
        let stops = &self.gradient.stops;
        match self.kind {
            FillKind::Solid => stops.first().map_or(1.0, alpha),
            FillKind::Linear | FillKind::Radial => stops.iter().map(alpha).fold(1.0, f32::min),
            // A picture can have holes.
            FillKind::Image => 0.0,
        }
    }
}

impl Default for Background {
    fn default() -> Self {
        Background { kind: FillKind::Solid, gradient: Gradient::default(), center: [0.25, 0.2], image: None, fit: ImageFit::Cover, dim: 0.25 }
    }
}
