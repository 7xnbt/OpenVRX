//! The pictures of models as textures of Direct3D 11.

use std::ffi::c_void;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use super::ModelError;
use crate::abi::Out;
use crate::program::Program;

pub(super) fn load_texture_d3d11(program: &Program, id: i32, device: *mut c_void, texture: Out<*mut c_void>) -> ModelError {
    // SAFETY: the program says that it's a Direct3D 11 device, and keeps it
    // during the call.
    let device = unsafe { ID3D11Device::from_raw_borrowed(&device) };
    let (Some(known), Some(device), true) = (program.states.render_models.texture(id), device, texture.is_wanted()) else {
        return ModelError::INVALID_ARG;
    };
    let description = D3D11_TEXTURE2D_DESC {
        Width: known.levels[0].width,
        Height: known.levels[0].height,
        MipLevels: known.levels.len() as u32,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let levels: Vec<D3D11_SUBRESOURCE_DATA> = known
        .levels
        .iter()
        .map(|level| D3D11_SUBRESOURCE_DATA { pSysMem: level.pixels.as_ptr().cast(), SysMemPitch: level.width * 4, SysMemSlicePitch: 0 })
        .collect();
    let mut made: Option<ID3D11Texture2D> = None;
    // SAFETY: there is a picture of the right size for every level.
    let result = unsafe { device.CreateTexture2D(&description, Some(levels.as_ptr()), Some(&mut made)) };
    match (result, made) {
        (Ok(()), Some(made)) => {
            // The program gives it back with `FreeTextureD3D11`.
            texture.write(made.into_raw());
            ModelError::NONE
        }
        (result, _) => {
            tracing::warn!("the texture of a model can't be made: {result:?}");
            ModelError::INVALID_TEXTURE
        }
    }
}

/// Fill a texture that the program has made.
pub(super) fn load_into_texture_d3d11(program: &Program, id: i32, texture: *mut c_void) -> ModelError {
    // SAFETY: the program says that it's a Direct3D 11 texture, and keeps it
    // during the call.
    let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&texture) };
    let (Some(known), Some(texture)) = (program.states.render_models.texture(id), texture) else {
        return ModelError::INVALID_ARG;
    };
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain calls; the description is ours.
    unsafe { texture.GetDesc(&mut description) };
    // The formats from R8G8B8A8_TYPELESS to R8G8B8A8_SINT.
    if [description.Width, description.Height] != [known.levels[0].width, known.levels[0].height] || !(27..=32).contains(&description.Format.0) {
        return ModelError::INVALID_TEXTURE;
    }
    // SAFETY: as above.
    let Ok(context) = (unsafe { texture.GetDevice().and_then(|device| device.GetImmediateContext()) }) else {
        return ModelError::INVALID_TEXTURE;
    };
    for (number, level) in known.levels.iter().enumerate().take(description.MipLevels as usize) {
        // SAFETY: the level exists, and the picture has its size.
        unsafe { context.UpdateSubresource(texture, number as u32, None, level.pixels.as_ptr().cast(), level.width * 4, 0) };
    }
    ModelError::NONE
}

pub(super) fn free_texture_d3d11(_: &Program, texture: *mut c_void) {
    if !texture.is_null() {
        // SAFETY: the program gives back what `load_texture_d3d11` gave it.
        drop(unsafe { ID3D11Texture2D::from_raw(texture) });
    }
}
