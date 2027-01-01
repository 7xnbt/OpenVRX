//! The textures the painter draws to.

use super::tools::{depth, plain_view, target_view, texture, TextureRequest};
use crate::gpu::Gpu;
use crate::renderer::backend::{DepthView, ImageView, Result, TargetView, Texture, RGBA8_IMAGE, RGBA8_SRGB, TO_DRAW, TO_DRAW_AND_LOOK};

/// Samples per pixel where the edges of meshes are seen.
pub(super) const SAMPLES: u32 = 4;

/// An image to draw to and to read from: eight bits per colour,
/// gamma-encoded, which both views undo.
#[derive(Clone)]
pub struct Image {
    /// The texture, [`RGBA8_IMAGE`].
    pub texture: Texture,
    /// To draw to it.
    pub target: TargetView,
    /// To read from it.
    pub view: ImageView,
    /// Width and height in pixels.
    pub size: [u32; 2],
}

impl Image {
    /// Allocate one.
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let texture = texture(gpu, TextureRequest { size, format: RGBA8_IMAGE, samples: 1, bind: TO_DRAW_AND_LOOK })?;
        Ok(Self {
            target: target_view(gpu, &texture, RGBA8_SRGB, 1)?,
            view: plain_view(gpu, &texture, RGBA8_SRGB)?,
            texture,
            size,
        })
    }

    /// The whole of it, as x, y, width and height.
    pub fn area(&self) -> [f32; 4] {
        [0.0, 0.0, self.size[0] as f32, self.size[1] as f32]
    }
}

/// A target with several samples per pixel and its distances.
pub struct Smooth {
    /// The colours.
    pub texture: Texture,
    /// To draw to them.
    pub target: TargetView,
    /// Distances and marks.
    pub depth: DepthView,
}

/// Everything the eye images are made with.
pub struct Targets {
    /// What the left and the right eye see.
    pub eyes: [Image; 2],
    /// What the scene application drew, while it fades in or out.
    pub world: Image,
    /// Distances and marks of an eye image.
    pub depth: DepthView,
    /// Used when there are meshes to draw, for one eye after the other.
    pub smooth: Smooth,
}

impl Targets {
    /// Allocate what eye images of this size need.
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let colors = texture(gpu, TextureRequest { size, format: RGBA8_IMAGE, samples: SAMPLES, bind: TO_DRAW })?;
        Ok(Self {
            eyes: [Image::new(gpu, size)?, Image::new(gpu, size)?],
            world: Image::new(gpu, size)?,
            depth: depth(gpu, size, 1)?,
            smooth: Smooth {
                target: target_view(gpu, &colors, RGBA8_SRGB, SAMPLES)?,
                depth: depth(gpu, size, SAMPLES)?,
                texture: colors,
            },
        })
    }
}
