//! Vulkan.

use std::sync::Arc;

use openvrx_vulkan::ash::vk::{Format as F, ImageUsageFlags};
use openvrx_vulkan::{Image, View};

pub use openvrx_vulkan::ash::vk::Format;
pub use openvrx_vulkan::{Error, Result};

use crate::gpu::{Gpu, SharedTexture};

/// An image on the graphics card.
pub type Texture = Arc<Image>;
/// To draw to one.
pub type TargetView = View;
/// To compare distances and marks with those in one, and to write them.
pub type DepthView = View;
/// To look at one.
pub type ImageView = View;

/// Eight bits per colour, gamma-encoded.  Direct3D leaves the gamma open for the
/// image and settles it for its views; Vulkan has no such format, and only what
/// the image itself says counts when several samples become one.
pub const RGBA8_IMAGE: Format = F::R8G8B8A8_SRGB;
/// The same, for views.
pub const RGBA8_SRGB: Format = F::R8G8B8A8_SRGB;
/// One number with 16 bits.
pub const R16F: Format = F::R16_SFLOAT;
/// One with 32 bits.
pub const R32F: Format = F::R32_SFLOAT;
/// Two with 16 bits.
pub const RG16F: Format = F::R16G16_SFLOAT;
/// Two between -1 and 1 that are kept as whole ones with 16 bits.
pub const RG16S: Format = F::R16G16_SNORM;
/// Four with 16 bits.
pub const RGBA16F: Format = F::R16G16B16A16_SFLOAT;

/// What a texture is for.
pub type Bind = ImageUsageFlags;
/// It is drawn to.
pub const TO_DRAW: Bind = ImageUsageFlags::COLOR_ATTACHMENT;
/// It is drawn to and looked at.
pub const TO_DRAW_AND_LOOK: Bind = Bind::from_raw(ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | ImageUsageFlags::SAMPLED.as_raw());

/// The format with this `DXGI_FORMAT` number, by which the runtime's protocol
/// names them.  One that nobody knows is refused where it is used.
pub fn format_of(number: u32) -> Format {
    openvrx_vulkan::formats::from_dxgi(number).unwrap_or(F::UNDEFINED)
}

/// The image of a program.
pub fn texture_of(shared: &SharedTexture) -> &Texture {
    &shared.image
}

/// Have the card start with everything so far.  If any of it couldn't be done,
/// all of it is dropped, and the error is the first thing that went wrong.
pub fn hand_over(gpu: &Gpu) -> Result<()> {
    gpu.context.flush().map(|_| ())
}
