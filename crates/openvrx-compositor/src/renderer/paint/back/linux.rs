//! With buffers of Vulkan that stay mapped.

use std::sync::Arc;

use openvrx_vulkan::formats::bytes;
use openvrx_vulkan::{Error, Image, Place, Reading, Result, Written};

use crate::gpu::Gpu;
use crate::renderer::backend::Format;

/// The way back for images of one size and format, one at a time.
pub struct Back {
    reading: Reading,
    size: [u32; 2],
    /// Bytes from one row to the next.
    pitch: usize,
}

/// An image the processor can read by now.
pub struct Rows {
    pixels: Written,
    pitch: usize,
}

impl Back {
    /// Make what it needs.  The memory comes with the first image.
    pub fn new(gpu: &Gpu, size: [u32; 2], format: Format) -> Result<Self> {
        let texel = bytes(format).ok_or_else(|| Error::refused(format!("pixels in {format:?} can't be read")))?;
        Ok(Self { reading: Reading::new(&gpu.device), size, pitch: size[0] as usize * texel as usize })
    }

    /// Have the card copy an image of that size and format with the next work
    /// that is handed over.  Only for the thread that draws, and while nobody
    /// reads the last one.
    pub fn ask(&mut self, gpu: &Gpu, from: &Arc<Image>) -> Result<()> {
        gpu.context.read_later(from, Place::default(), self.size, &mut self.reading)
    }

    /// The image, once it is there.  Whoever gets it has to say when it was read:
    /// [`Back::done`].
    pub fn rows(&self, gpu: &Gpu) -> Option<Rows> {
        // The card finishes nothing any more once it is lost, which the frame loop
        // finds out by itself.
        let pixels = self.reading.written(&gpu.context).filter(|_| !gpu.is_lost())?;
        Some(Rows { pixels, pitch: self.pitch })
    }

    /// Nobody reads it any more.  The memory stays as it is here.
    pub fn done(&self, _: &Gpu) {}
}

impl Rows {
    /// The first `length` bytes of a row.
    ///
    /// # Safety
    /// None is needed here; on Windows the image has to have this row with so many
    /// bytes, and [`Back::done`] has to come later.
    pub unsafe fn row(&self, y: usize, length: usize) -> &[u8] {
        &self.pixels.bytes()[y * self.pitch..][..length]
    }
}
