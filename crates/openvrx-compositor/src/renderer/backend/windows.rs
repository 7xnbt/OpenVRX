//! Direct3D 11.

pub use windows::core::{Error, Result};
pub use windows::Win32::Graphics::Direct3D11::{
    ID3D11DepthStencilView as DepthView, ID3D11RenderTargetView as TargetView, ID3D11ShaderResourceView as ImageView, ID3D11Texture2D as Texture,
};
pub use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT as Format, DXGI_FORMAT_R16G16B16A16_FLOAT as RGBA16F, DXGI_FORMAT_R16G16_FLOAT as RG16F, DXGI_FORMAT_R16G16_SNORM as RG16S,
    DXGI_FORMAT_R16_FLOAT as R16F, DXGI_FORMAT_R32_FLOAT as R32F, DXGI_FORMAT_R8G8B8A8_TYPELESS as RGBA8_IMAGE,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB as RGBA8_SRGB,
};

use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};

use crate::gpu::{Gpu, SharedTexture};

/// What a texture is for: `D3D11_BIND_*` flags.
pub type Bind = i32;
/// It is drawn to.
pub const TO_DRAW: Bind = D3D11_BIND_RENDER_TARGET.0;
/// It is drawn to and looked at.
pub const TO_DRAW_AND_LOOK: Bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;

/// The format with this `DXGI_FORMAT` number.
pub fn format_of(number: u32) -> Format {
    Format(number as i32)
}

/// The texture of a program's image.
pub fn texture_of(shared: &SharedTexture) -> &Texture {
    &shared.texture
}

/// Have the card start with everything so far.  Direct3D has reported what went
/// wrong already.
pub fn hand_over(gpu: &Gpu) -> Result<()> {
    // SAFETY: plain COM call on the context of this thread.
    unsafe { gpu.context.Flush() };
    Ok(())
}
