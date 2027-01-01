//! Painting: with Direct3D 11 on Windows, and with Vulkan on Linux.
//!
//! The way of a panel onto its overlay:
//!
//! 1. [`Painter`] draws what egui tessellated into a [`Canvas`].  egui's
//!    colours are gamma-encoded and premultiplied with alpha, and it expects
//!    them to be blended just like that, so the canvas stores them so.
//! 2. [`Gpu::publish`] converts the canvas to what the compositor wants, light
//!    that can be added up: linear, premultiplied, stored through an `_SRGB`
//!    view of the shared texture.
//! 3. The same step makes the smaller mip levels, without which text would
//!    shimmer on a panel that is seen from farther away.

#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
mod system;
#[cfg(test)]
mod tests;

pub use system::{Canvas, Gpu, GpuError, Painter, Target};
#[cfg(windows)]
pub(crate) use system::{create_device, Blend};

/// Which graphics adapter to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    /// The one with this LUID (high part in the upper half): the compositor's.
    /// On Linux it is the card's `openvrx_vulkan::Card::number`.
    Luid(u64),
    /// The software renderer: Microsoft's, or on Linux Mesa's.
    Software,
}
