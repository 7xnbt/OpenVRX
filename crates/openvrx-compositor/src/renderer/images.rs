//! The swapchains of programs, ready to be drawn.
//!
//! What the numbers in an image mean follows from the format the program
//! asked for: in an `_SRGB` one they are gamma-encoded, in every other one
//! they are linear light.  A layer can say that its numbers are gamma-encoded
//! although the format isn't `_SRGB`
//! ([`openvrx_ipc::shared::LAYER_GAMMA`]), so there is a view for both.

use std::sync::Arc;

use openvrx_ipc::formats;
use openvrx_ipc::session::{AppErrorCode, SwapchainRequest};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::paint::tools::slice_view;
use super::picture::Sampled;
use crate::api::{ApiError, SwapchainImages};
use crate::gpu::{Gpu, SharedTexture};

/// The images of a swapchain as the painter reads them.
///
/// The views keep the textures alive, so a picture can be drawn as long as
/// somebody holds this, also after the swapchain was destroyed.
pub struct Views {
    slices: u32,
    /// For every slice of every image: as the format says, and as
    /// gamma-encoded numbers.
    views: Vec<[Sampled; 2]>,
}

impl Views {
    /// A slice of an image, if there is one with these numbers.  `gamma` says
    /// that its numbers are gamma-encoded whatever the format says.
    pub fn get(&self, image: u32, slice: u32, gamma: bool) -> Option<&Sampled> {
        if slice >= self.slices {
            return None;
        }
        let index = image.checked_mul(self.slices)?.checked_add(slice)?;
        self.views.get(index as usize).map(|pair| &pair[usize::from(gamma)])
    }
}

/// A swapchain.  The handles its program opens are closed with it.
pub struct Chain {
    textures: Vec<SharedTexture>,
    texture_format: u32,
    /// What the frame loop needs of it; `None` for depth images, which are
    /// never drawn.
    pub views: Option<Arc<Views>>,
}

impl Chain {
    /// Allocate a swapchain.  May be called from any thread.
    pub fn new(gpu: &Gpu, request: &SwapchainRequest) -> Result<Self, ApiError> {
        let textures = gpu.create_shared_images(request)?;
        let format = formats::find(request.format)
            .ok_or_else(|| ApiError::new(AppErrorCode::UnsupportedFormat, format!("textures of format {} can't be shared", request.format)))?;
        let views = if format.depth { None } else { Some(Arc::new(views(gpu, request, format, &textures)?)) };
        Ok(Self { textures, texture_format: format.texture, views })
    }

    /// What the session manager passes on to the program.
    pub fn images(&self) -> SwapchainImages {
        SwapchainImages { handles: self.textures.iter().map(SharedTexture::handle).collect(), texture_format: self.texture_format }
    }
}

/// Format to read numbers that are gamma-encoded through, and whether the
/// shader has to decode them.
fn gamma_view(format: &formats::Format) -> (u32, bool) {
    match format.texture {
        // DXGI_FORMAT_R8G8B8A8_TYPELESS and DXGI_FORMAT_B8G8R8A8_TYPELESS
        27 => (formats::RGBA8_SRGB, false),
        90 => (formats::BGRA8_SRGB, false),
        _ => (format.sample, true),
    }
}

fn views(gpu: &Gpu, request: &SwapchainRequest, format: &formats::Format, textures: &[SharedTexture]) -> Result<Views, ApiError> {
    let size = [request.width, request.height];
    // Not more mip levels than the program fills: the texture may have more
    // (`USAGE_ALL_MIPS`), with nothing in them.
    let mips = request.mip_count;
    let (gamma_format, encoded) = gamma_view(format);
    let mut views = Vec::with_capacity(textures.len() * request.array_size as usize);
    for texture in textures {
        for slice in 0..request.array_size {
            let view = |format: u32, encoded: bool| {
                slice_view(gpu, &texture.texture, DXGI_FORMAT(format as i32), slice, mips)
                    .map(|view| Sampled { view, size, mips, encoded })
                    .map_err(|e| ApiError::new(AppErrorCode::Internal, format!("a view of a texture can't be created: {e}")))
            };
            views.push([view(format.sample, false)?, view(gamma_format, encoded)?]);
        }
    }
    Ok(Views { slices: request.array_size, views })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::AdapterChoice;
    use openvrx_ipc::session::USAGE_ALL_MIPS;

    #[test]
    fn every_format_can_be_drawn_or_is_depth() {
        let gpu = Gpu::new(AdapterChoice::Software, true).expect("the software renderer works everywhere");
        for format in &formats::FORMATS {
            let request = SwapchainRequest { mip_count: 2, usage: USAGE_ALL_MIPS, ..SwapchainRequest::new(64, 32, 2, format.format) };
            let chain = Chain::new(&gpu, &request).expect("a swapchain");
            assert_eq!(chain.images().handles.len(), request.images as usize);
            assert_eq!(chain.views.is_none(), format.depth, "format {}", format.format);
            let Some(views) = &chain.views else { continue };
            let plain = views.get(1, 1, false).expect("the second slice of the second image");
            assert_eq!((plain.size, plain.mips, plain.encoded), ([64, 32], 2, false));
            let gamma = views.get(0, 0, true).expect("the first slice of the first image");
            assert_eq!(gamma.encoded, !matches!(format.texture, 27 | 90), "format {}", format.format);
            // Numbers that don't exist.
            assert!(views.get(0, 2, false).is_none() && views.get(request.images, 0, false).is_none());
            assert!(views.get(u32::MAX, 1, false).is_none());
        }
    }
}
