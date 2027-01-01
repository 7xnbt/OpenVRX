//! The compositor's textures with Vulkan.

use std::sync::{Arc, Mutex, PoisonError};

use openvrx_client::graphics::{GraphicsDevice, Source, SourceInfo, SwapchainImages};
use openvrx_client::handles::{Fence, Handle};
use openvrx_client::swapchain::Swapchain;
use openvrx_client::ClientError;
use openvrx_core::display::PixelRect;
use openvrx_ipc::session::SwapchainRequest;
use openvrx_vulkan::announcer::Announcer;
use openvrx_vulkan::{share, Context};

use super::{Tools, Trouble};
use crate::gpu::{Gpu, GpuError, Target};

/// Textures of the compositor.  The targets have them.
pub(super) struct Chain {
    pub swapchain: Arc<Swapchain>,
}

/// The device that draws, as the runtime knows it.
///
/// The dashboard draws with [`Gpu`]'s context, so this one hands over what that
/// has collected before it announces a picture.
pub(super) struct Device {
    context: Arc<Context>,
    /// Tells the runtime what is finished.
    announcer: Mutex<Option<Announcer>>,
}

fn failed(error: openvrx_vulkan::Error) -> ClientError {
    ClientError::Graphics(error.to_string())
}

/// The device that draws, as the runtime knows it, with the session's fence.
pub(super) fn device(gpu: &Gpu, fence: Fence) -> Result<Device, Trouble> {
    let device = Device { context: Arc::clone(&gpu.context), announcer: Mutex::default() };
    device.import_fence(fence)?;
    Ok(device)
}

/// Allocate textures, and get ready to draw into each of them.
pub(super) fn open(tools: &Tools, request: SwapchainRequest) -> Result<(Chain, Vec<Target>), Trouble> {
    let (swapchain, handles, _) = tools.session.create_swapchain(request)?;
    let open = |handle| {
        let image = share::open(tools.gpu.context.device(), handle).map_err(GpuError)?;
        Ok(Target::new(&image)?)
    };
    let targets = handles.into_iter().map(open).collect::<Result<Vec<_>, Trouble>>()?;
    Ok((Chain { swapchain }, targets))
}

impl GraphicsDevice for Device {
    fn adapter_luid(&self) -> Option<u64> {
        Some(self.context.device().card().number)
    }

    fn import_fence(&self, fence: Fence) -> Result<(), ClientError> {
        let announcer = Announcer::new(self.context.device(), fence.into_number()).map_err(failed)?;
        *self.announcer.lock().unwrap_or_else(PoisonError::into_inner) = Some(announcer);
        Ok(())
    }

    fn signal(&self, value: u64) -> Result<(), ClientError> {
        self.context.flush().map_err(failed)?;
        let announcer = self.announcer.lock().unwrap_or_else(PoisonError::into_inner);
        let announcer = announcer.as_ref().ok_or_else(|| ClientError::Graphics("the session's fence was never opened".into()))?;
        announcer.signal(value).map_err(failed)
    }

    fn import_images(&self, _images: Vec<Handle>, _request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError> {
        Err(ClientError::Graphics("the dashboard opens its textures itself".into()))
    }

    unsafe fn describe(&self, _source: &Source) -> Result<SourceInfo, ClientError> {
        Err(ClientError::Graphics("the dashboard hands over no textures of its own".into()))
    }

    unsafe fn copy(&self, _source: &Source, _region: PixelRect, _target: u64, _slice: u32) -> Result<(), ClientError> {
        Err(ClientError::Graphics("the dashboard hands over no textures of its own".into()))
    }
}
