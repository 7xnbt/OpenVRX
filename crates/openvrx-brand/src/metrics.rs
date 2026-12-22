//! Sizes that the corner and density settings change.
//!
//! Interface code gives the size something has in the stock look and gets the
//! one it has in the active look: `metrics::corner(10)` instead of a fixed
//! radius of 10, `metrics::height(34.0)` instead of a fixed 34.  Nothing here
//! changes a width that has to hold a given text.

use std::sync::atomic::{AtomicU8, Ordering};

use egui::CornerRadius;

use crate::look::{Corners, Density};
use crate::theme::font;

/// The settings, as positions in `Corners::ALL` and `Density::ALL`.
static CORNERS: AtomicU8 = AtomicU8::new(1);
static DENSITY: AtomicU8 = AtomicU8::new(1);

/// Used by `theme::apply_look`.
pub(crate) fn set(corners: Corners, density: Density) {
    let position = |found: Option<usize>| found.map_or(1, |i| i as u8);
    CORNERS.store(position(Corners::ALL.iter().position(|c| *c == corners)), Ordering::Relaxed);
    DENSITY.store(position(Density::ALL.iter().position(|d| *d == density)), Ordering::Relaxed);
}

/// The active corner setting.
pub fn corners() -> Corners {
    Corners::ALL.get(usize::from(CORNERS.load(Ordering::Relaxed))).copied().unwrap_or_default()
}

/// The active density setting.
pub fn density() -> Density {
    Density::ALL.get(usize::from(DENSITY.load(Ordering::Relaxed))).copied().unwrap_or_default()
}

/// Corners that are `soft` points round in the stock look.
pub fn corner(soft: u8) -> CornerRadius {
    CornerRadius::same(corner_points(soft))
}

/// The same as a number.
pub fn corner_points(soft: u8) -> u8 {
    corners().radius(f32::from(soft)) as u8
}

/// Corners of something `height` high whose ends are half circles in the
/// stock look.
pub fn pill(height: f32) -> CornerRadius {
    CornerRadius::same(corners().pill(height).round().clamp(0.0, 255.0) as u8)
}

/// A distance between things that is `normal` points in the stock look.
pub fn gap(normal: f32) -> f32 {
    density().gap(normal)
}

/// Height of a control or a row that holds a line of text and is `normal`
/// points high in the stock look.  Large text makes it grow as well.
pub fn height(normal: f32) -> f32 {
    font::grown(density().height(normal))
}
