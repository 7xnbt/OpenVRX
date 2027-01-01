//! A game that draws with Direct3D 11.

use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_openvr::types::Texture;
use windows::core::Interface as _;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BIND_DEPTH_STENCIL, D3D11_BIND_RENDER_TARGET, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::{Pixel, D32, R32G32B32A32_FLOAT};

/// A texture of the game.
pub type Picture = ID3D11Texture2D;

/// The graphics of a game.
pub struct Painter(pub Gpu);

impl Painter {
    pub fn new() -> Self {
        Self(Gpu::new(AdapterChoice::Software, true).expect("Windows has a software renderer"))
    }

    /// A texture with the colours of each slice from left to right.
    pub fn paint(&self, [width, height]: [u32; 2], format: i32, slices: &[&[Pixel]]) -> Picture {
        let texel = if format == R32G32B32A32_FLOAT { 16 } else { 4 };
        let rows: Vec<Vec<u8>> = slices
            .iter()
            .map(|colors| {
                let color = |x: u32| colors[(x as usize * colors.len() / width as usize).min(colors.len() - 1)];
                let row: Vec<u8> = (0..width).flat_map(|x| color(x).into_iter().cycle().take(texel)).collect();
                row.repeat(height as usize)
            })
            .collect();
        let data: Vec<_> = rows
            .iter()
            .map(|rows| D3D11_SUBRESOURCE_DATA { pSysMem: rows.as_ptr().cast(), SysMemPitch: width * texel as u32, SysMemSlicePitch: 0 })
            .collect();
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: slices.len() as u32,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: if format == D32 { D3D11_BIND_DEPTH_STENCIL.0 } else { D3D11_BIND_RENDER_TARGET.0 } as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: the data has as many slices and rows as the texture.
        unsafe { self.0.device.CreateTexture2D(&description, Some(data.as_ptr()), Some(&mut texture)) }.expect("a texture");
        texture.expect("a texture")
    }
}

/// What the game says about it.
pub fn given(texture: &Picture) -> Texture {
    Texture { handle: texture.as_raw(), kind: 0, color_space: 0 }
}
