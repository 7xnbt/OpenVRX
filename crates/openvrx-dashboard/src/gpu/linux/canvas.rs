//! Textures that are painted into.

use std::sync::Arc;

use openvrx_vulkan::ash::vk::ImageUsageFlags as Usage;
use openvrx_vulkan::{Image, ImageRequest, Place, View, ViewRequest};

use super::{Gpu, GpuError, GAMMA, PLAIN};

impl Gpu {
    /// Copy a mip level of an image with four bytes per pixel to the CPU.
    /// Waits for the GPU.
    pub fn read(&self, image: &Arc<Image>, level: u32) -> Result<Vec<u8>, GpuError> {
        let size = image.size().map(|side| (side >> level).max(1));
        Ok(self.context.read(image, Place { mip: level, ..Place::default() }, size)?)
    }

    /// Put a picture into each level of a texture, the largest one first: four
    /// bytes per pixel, as the texture stores them.
    pub(crate) fn fill(&self, target: &Target, levels: &[Vec<u8>]) -> Result<(), GpuError> {
        for (mip, pixels) in (0..target.image.request().mips).zip(levels) {
            let size = target.size().map(|side| (side >> mip).max(1));
            self.context.upload(&target.image, Place { mip, ..Place::default() }, size, pixels, size[0] as usize * 4);
        }
        Ok(())
    }
}

/// What egui's shapes are drawn into: gamma-encoded colours, multiplied by
/// alpha.
pub struct Canvas {
    image: Arc<Image>,
    /// To draw to it and to look at it: there is only one level.
    view: View,
}

impl Canvas {
    /// Make one.
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Self, GpuError> {
        let usage = Usage::COLOR_ATTACHMENT | Usage::SAMPLED | Usage::TRANSFER_SRC | Usage::TRANSFER_DST;
        let image = Image::new(gpu.context.device(), &ImageRequest::new([width, height], PLAIN, usage))?;
        gpu.context.fill(&image, [0.0; 4]);
        Ok(Self { view: View::new(&image, &ViewRequest::plain(&image, PLAIN))?, image })
    }

    /// Make one with a picture in it: four bytes per pixel, gamma-encoded
    /// and multiplied by alpha.
    pub fn with_pixels(gpu: &Gpu, width: u32, height: u32, pixels: &[u8]) -> Result<Self, GpuError> {
        let canvas = Self::new(gpu, width, height)?;
        canvas.write(gpu, pixels);
        Ok(canvas)
    }

    /// Replace the whole picture.  Nothing happens when `pixels` has another
    /// size.
    pub fn write(&self, gpu: &Gpu, pixels: &[u8]) {
        let [width, height] = self.size();
        if pixels.len() == width as usize * height as usize * 4 {
            gpu.context.upload(&self.image, Place::default(), [width, height], pixels, width as usize * 4);
        }
    }

    /// Width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.image.size()
    }

    pub(super) fn view(&self) -> &View {
        &self.view
    }

    /// Its pixels as red, green, blue and alpha.  Waits for the GPU.
    pub fn read(&self, gpu: &Gpu) -> Result<Vec<u8>, GpuError> {
        gpu.read(&self.image, 0)
    }
}

/// A texture that the compositor shows.
pub struct Target {
    image: Arc<Image>,
    /// The first level.  The smaller ones are made of it.
    view: View,
}

impl Target {
    /// For a texture that stores colours in sRGB, red first.
    pub fn new(image: &Arc<Image>) -> Result<Self, GpuError> {
        Ok(Self { view: View::new(image, &ViewRequest::target(GAMMA, 0, 0))?, image: Arc::clone(image) })
    }

    /// Width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.image.size()
    }

    pub(super) fn image(&self) -> &Arc<Image> {
        &self.image
    }

    pub(super) fn view(&self) -> &View {
        &self.view
    }
}

/// What the compositor's textures are like, for tests.
#[cfg(test)]
pub mod testing {
    use super::*;

    /// A texture as the compositor makes them, without the sharing.
    pub struct Shared(Arc<Image>);

    impl Shared {
        pub fn new(gpu: &Gpu, width: u32, height: u32, mips: u32) -> (Self, Target) {
            let usage = Usage::COLOR_ATTACHMENT | Usage::SAMPLED | Usage::TRANSFER_SRC | Usage::TRANSFER_DST;
            let request = ImageRequest { mips, other_views: true, ..ImageRequest::new([width, height], GAMMA, usage) };
            let image = Image::new(gpu.context.device(), &request).unwrap();
            let target = Target::new(&image).unwrap();
            (Self(image), target)
        }

        pub fn read(&self, gpu: &Gpu, level: u32) -> Vec<u8> {
            gpu.read(&self.0, level).unwrap()
        }
    }
}
