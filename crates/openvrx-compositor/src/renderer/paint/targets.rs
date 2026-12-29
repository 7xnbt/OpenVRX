//! The textures the painter draws to.

use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};

use super::tools::{missing, plain_view, target_view, texture, TextureRequest};
use crate::gpu::Gpu;

/// Samples per pixel where the edges of meshes are seen.
const SAMPLES: u32 = 4;

const COLOR: i32 = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;

/// An image to draw to and to read from: eight bits per colour,
/// gamma-encoded, which both views undo.
#[derive(Clone)]
pub struct Image {
    /// The texture, `R8G8B8A8_TYPELESS`.
    pub texture: ID3D11Texture2D,
    /// To draw to it.
    pub target: ID3D11RenderTargetView,
    /// To read from it.
    pub view: ID3D11ShaderResourceView,
    /// Width and height in pixels.
    pub size: [u32; 2],
}

impl Image {
    /// Allocate one.
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let texture = texture(gpu, TextureRequest { size, format: DXGI_FORMAT_R8G8B8A8_TYPELESS, samples: 1, bind: COLOR })?;
        Ok(Self {
            target: target_view(gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?,
            view: plain_view(gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)?,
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
    pub texture: ID3D11Texture2D,
    /// To draw to them.
    pub target: ID3D11RenderTargetView,
    /// Distances and marks.
    pub depth: ID3D11DepthStencilView,
}

/// Everything the eye images are made with.
pub struct Targets {
    /// What the left and the right eye see.
    pub eyes: [Image; 2],
    /// What the scene application drew, while it fades in or out.
    pub world: Image,
    /// Distances and marks of an eye image.
    pub depth: ID3D11DepthStencilView,
    /// Used when there are meshes to draw, for one eye after the other.
    pub smooth: Smooth,
}

/// Distances and marks of a target.
pub fn depth(gpu: &Gpu, size: [u32; 2], samples: u32) -> Result<ID3D11DepthStencilView> {
    let texture = texture(gpu, TextureRequest { size, format: DXGI_FORMAT_D24_UNORM_S8_UINT, samples, bind: D3D11_BIND_DEPTH_STENCIL.0 })?;
    let mut view = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateDepthStencilView(&texture, None, Some(&mut view))? };
    view.ok_or_else(missing)
}

impl Targets {
    /// Allocate what eye images of this size need.
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let colors = texture(
            gpu,
            TextureRequest { size, format: DXGI_FORMAT_R8G8B8A8_TYPELESS, samples: SAMPLES, bind: D3D11_BIND_RENDER_TARGET.0 },
        )?;
        Ok(Self {
            eyes: [Image::new(gpu, size)?, Image::new(gpu, size)?],
            world: Image::new(gpu, size)?,
            depth: depth(gpu, size, 1)?,
            smooth: Smooth {
                target: target_view(gpu, &colors, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, SAMPLES)?,
                depth: depth(gpu, size, SAMPLES)?,
                texture: colors,
            },
        })
    }
}
