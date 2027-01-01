//! Reading back and the validation layer of Vulkan.

use openvrx_vulkan::ash::vk::Format;
use openvrx_vulkan::Place;

use super::{Bench, Pixels};
use crate::gpu::Gpu;
use crate::renderer::backend::Texture;

/// Eight bits per colour, of which the card doesn't know that they are
/// gamma-encoded.
pub const RGBA8: Format = Format::R8G8B8A8_UNORM;

/// Read a texture of a device with four bytes per texel.
pub fn read(gpu: &Gpu, texture: &Texture) -> Pixels {
    let bytes = gpu.context.read(texture, Place::default(), texture.size()).expect("the pixels come back");
    Pixels { size: texture.size(), data: bytes.chunks_exact(4).map(|texel| [texel[0], texel[1], texel[2], texel[3]]).collect() }
}

/// What the validation layer has found wrong with this device.  Without the layer
/// nothing is checked.
pub fn complaints(gpu: &Gpu) -> Vec<String> {
    gpu.device.instance().complaints().unwrap_or_default()
}

impl Drop for Bench {
    /// Whatever the tests draw, nothing of it may be compiled only then.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(self.painter.tools.compiled_late(), 0, "`PREPARED` in tools/linux.rs has to name them");
        }
    }
}
