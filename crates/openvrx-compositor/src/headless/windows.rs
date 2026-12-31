//! The parts of the compositor without a display that need Direct3D 11.

use openvrx_ipc::formats;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};

use crate::gpu::{Gpu, SharedTexture};

/// Why it can't start.
pub type Failure = windows::core::Error;

pub(super) fn no_thread(_error: std::io::Error) -> Failure {
    windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY)
}

/// LUID of its adapter.
pub(super) fn card(gpu: &Gpu) -> Option<u64> {
    Some(gpu.luid)
}

/// Copy one pixel to the CPU.  Needs the context, so the caller holds
/// the state's lock, as the thread does while it works.
pub(super) fn read_pixel(gpu: &Gpu, texture: &SharedTexture, slice: u32, x: u32, y: u32) -> Option<Vec<u8>> {
    let texture = &texture.texture;
    // SAFETY: plain COM calls; the mapped row is read within the pixel
    // that was copied into it.
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let bytes = formats::FORMATS.iter().find(|f| f.texture == desc.Format.0 as u32)?.bytes as usize;
        let mips = desc.MipLevels;
        if x >= desc.Width || y >= desc.Height || slice >= desc.ArraySize {
            return None;
        }
        desc.Width = 1;
        desc.Height = 1;
        desc.MipLevels = 1;
        desc.ArraySize = 1;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
        let staging = staging?;
        let region = D3D11_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 };
        gpu.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, slice * mips, Some(&region));
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
        let pixel = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), bytes).to_vec();
        gpu.context.Unmap(&staging, 0);
        Some(pixel)
    }
}
