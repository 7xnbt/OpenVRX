//! The compositor's textures with Direct3D 11.

use std::ffi::c_void;

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::handles::Fence;
use openvrx_client::ClientError;
use openvrx_ipc::session::SwapchainRequest;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::{Tools, Trouble};
use crate::gpu::{Gpu, Target};

pub(super) use openvrx_client::graphics::d3d11::Direct3D11 as Device;
pub(super) use openvrx_client::graphics::OpenSwapchain as Chain;

/// The device that draws, as the runtime knows it, with the session's fence.
pub(super) fn device(gpu: &Gpu, fence: Fence) -> Result<Device, Trouble> {
    let device = Direct3D11::new(&gpu.device)?;
    device.import_fence(fence)?;
    Ok(device)
}

/// Allocate textures, and get ready to draw into each of them.
pub(super) fn open(tools: &Tools, request: SwapchainRequest) -> Result<(OpenSwapchain, Vec<Target>), Trouble> {
    let images = tools.session.open_swapchain(&tools.device, request)?;
    let targets = images
        .images
        .native()
        .iter()
        .map(|raw| {
            let pointer = *raw as *mut c_void;
            // SAFETY: the numbers are pointers to the textures, which
            // live as long as `images`.
            let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&pointer) };
            let texture = texture.ok_or_else(|| ClientError::Graphics("a texture of the runtime is missing".into()))?;
            Ok(Target::new(&tools.gpu, texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)?)
        })
        .collect::<Result<Vec<_>, Trouble>>()?;
    Ok((images, targets))
}
