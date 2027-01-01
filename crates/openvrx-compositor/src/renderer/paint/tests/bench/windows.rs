//! Reading back and the debug layer of Direct3D 11.

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11InfoQueue, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_MESSAGE,
    D3D11_MESSAGE_SEVERITY_WARNING, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};

pub use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM as RGBA8;

use super::Pixels;
use crate::gpu::Gpu;

/// Read a texture of a device with four bytes per texel.
pub fn read(gpu: &Gpu, texture: &ID3D11Texture2D) -> Pixels {
    // SAFETY: the copy has the same description as the texture but for its
    // use; the mapped rows are read within their length.
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut copy = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut copy)).expect("a staging texture");
        let copy = copy.expect("a staging texture");
        gpu.context.CopyResource(&copy, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).expect("mapping works");
        let data = (0..desc.Height)
            .flat_map(|y| {
                let row = mapped.pData.cast::<u8>().add((y * mapped.RowPitch) as usize).cast::<[u8; 4]>();
                std::slice::from_raw_parts(row, desc.Width as usize).iter().copied()
            })
            .collect();
        gpu.context.Unmap(&copy, 0);
        Pixels { size: [desc.Width, desc.Height], data }
    }
}

/// What the debug layer has found wrong since the last time.  Without the layer
/// nothing is checked.
pub fn complaints(gpu: &Gpu) -> Vec<String> {
    let Ok(queue) = gpu.device.cast::<ID3D11InfoQueue>() else { return Vec::new() };
    let mut found = Vec::new();
    // SAFETY: every message is asked for its size first, and the buffer
    // is aligned for the struct at its beginning.
    unsafe {
        for i in 0..queue.GetNumStoredMessages() {
            let mut length = 0usize;
            if queue.GetMessage(i, None, &mut length).is_err() || length == 0 {
                continue;
            }
            let mut buffer = vec![0u64; length.div_ceil(8)];
            let message = buffer.as_mut_ptr().cast::<D3D11_MESSAGE>();
            if queue.GetMessage(i, Some(message), &mut length).is_ok() && (*message).Severity.0 <= D3D11_MESSAGE_SEVERITY_WARNING.0 {
                let text = std::slice::from_raw_parts((*message).pDescription, (*message).DescriptionByteLength);
                found.push(String::from_utf8_lossy(text).trim_end_matches('\0').to_owned());
            }
        }
        queue.ClearStoredMessages();
    }
    found
}
