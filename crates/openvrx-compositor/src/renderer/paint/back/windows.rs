//! With staging textures of Direct3D 11.

use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::gpu::Gpu;
use crate::renderer::paint::tools::{copy_all, missing};

/// The way back for images of one size and format, one at a time.
pub struct Back(ID3D11Texture2D);

/// An image the processor can read by now.
pub struct Rows {
    /// Keeps the memory alive that `data` points to.
    _texture: ID3D11Texture2D,
    data: *const u8,
    pitch: usize,
}

// SAFETY: the pointer is to memory that stays mapped until [`Back::done`], and
// that only the thread reads that gets this.
unsafe impl Send for Rows {}
// SAFETY: it is only read.
unsafe impl Sync for Rows {}

impl Back {
    /// Make what it needs.
    pub fn new(gpu: &Gpu, size: [u32; 2], format: DXGI_FORMAT) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: plain COM call; the result is checked.
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        texture.ok_or_else(missing).map(Self)
    }

    /// Have the card copy an image of that size and format.  Only for the thread
    /// that draws, and while nobody reads the last one.
    pub fn ask(&mut self, gpu: &Gpu, from: &ID3D11Texture2D) -> Result<()> {
        copy_all(gpu, from, &self.0);
        Ok(())
    }

    /// The image, once it is there.  Whoever gets it has to say when it was read:
    /// [`Back::done`].
    pub fn rows(&self, gpu: &Gpu) -> Option<Rows> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: plain COM call on the context of this thread.  It fails while
        // the image isn't there yet, and on a lost device, which the frame loop
        // finds out by itself.
        unsafe { gpu.context.Map(&self.0, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut mapped)).ok()? };
        Some(Rows { _texture: self.0.clone(), data: mapped.pData.cast::<u8>(), pitch: mapped.RowPitch as usize })
    }

    /// Nobody reads it any more.
    pub fn done(&self, gpu: &Gpu) {
        // SAFETY: plain COM call on the context of this thread.
        unsafe { gpu.context.Unmap(&self.0, 0) };
    }
}

impl Rows {
    /// The first `length` bytes of a row.
    ///
    /// # Safety
    /// The image has this row with so many bytes, and [`Back::done`] comes later.
    pub unsafe fn row(&self, y: usize, length: usize) -> &[u8] {
        std::slice::from_raw_parts(self.data.add(y * self.pitch), length)
    }
}
