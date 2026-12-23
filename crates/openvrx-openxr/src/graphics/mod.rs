//! The graphics API a program draws with.
//!
//! What has to be done with a device is in `openvrx_client::graphics`.
//! Here is what OpenXR adds: how a program names its device, what it must
//! know before it makes one, and how it gets its images.

pub mod d3d11;
pub mod d3d12;
pub mod opengl;
pub mod vulkan;

use std::ffi::c_void;
use std::time::{Duration, Instant};

use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;
use openvrx_ipc::session::{AppRequest, AppResponse};

use crate::border::{enumerate_structures, find};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::instance::Instance;
use crate::sys::*;

/// How long a program waits for the compositor while the runtime starts.
const COMPOSITOR_TIMEOUT: Duration = Duration::from_secs(10);

/// A graphics API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// Direct3D 11.
    Direct3D11,
    /// Direct3D 12.
    Direct3D12,
    /// Vulkan.
    Vulkan,
    /// OpenGL.
    OpenGl,
}

/// A program's graphics device.
pub struct Graphics {
    /// Which API it is.
    pub api: Api,
    /// The device.
    pub device: Box<dyn GraphicsDevice>,
}

impl Graphics {
    /// The device a program linked to `XrSessionCreateInfo`; `None` without
    /// one.
    ///
    /// # Safety
    /// `next` must be null or start a chain of structures, and the devices in
    /// it must be live ones.
    pub unsafe fn from_chain(next: *const c_void, instance: &Instance) -> Outcome<Option<Self>> {
        let enabled = instance.enabled;
        let vulkan = enabled.has(Extension::Vulkan) || enabled.has(Extension::Vulkan2);
        // SAFETY: passed on to the caller.
        let (api, opened) = unsafe {
            if let Some(binding) = find::<XrGraphicsBindingD3D11KHR>(next).filter(|_| enabled.has(Extension::D3d11)) {
                (Api::Direct3D11, d3d11::open(binding))
            } else if let Some(binding) = find::<XrGraphicsBindingD3D12KHR>(next).filter(|_| enabled.has(Extension::D3d12)) {
                (Api::Direct3D12, d3d12::open(binding))
            } else if let Some(binding) = find::<XrGraphicsBindingVulkanKHR>(next).filter(|_| vulkan) {
                (Api::Vulkan, vulkan::open(binding))
            } else if let Some(binding) = find::<XrGraphicsBindingOpenGLWin32KHR>(next).filter(|_| enabled.has(Extension::OpenGl)) {
                (Api::OpenGl, opengl::open(binding))
            } else {
                return Ok(None);
            }
        };
        if !instance.has_asked_requirements(api) {
            let text = format!("the program has to ask for the requirements of {api:?} before it creates a session");
            return Err(Failure::new(XrResult::ERROR_GRAPHICS_REQUIREMENTS_CALL_MISSING, text));
        }
        let device = opened.map_err(|error| unusable("cannot use the program's graphics device", &error))?;
        let graphics = Self { api, device };
        graphics.check_adapter(instance)?;
        Ok(Some(graphics))
    }

    /// Textures can only be shared within one graphics card.
    fn check_adapter(&self, instance: &Instance) -> Outcome<()> {
        let Some(theirs) = self.device.adapter_luid() else { return Ok(()) };
        let ours = adapter(instance)?;
        if theirs == ours {
            return Ok(());
        }
        let text = format!(
            "the program draws on the graphics card {theirs:#x}, the headset is driven by {ours:#x}; \
             a program has to use the one the graphics requirements name"
        );
        Err(Failure::new(XrResult::ERROR_GRAPHICS_DEVICE_INVALID, text))
    }

    /// The formats a swapchain can have, in the API's own numbers: those that
    /// the program's API opens and the compositor's graphics card shares.
    pub fn formats(&self, instance: &Instance) -> Vec<i64> {
        let shared = instance.display().map(|display| display.formats.clone()).unwrap_or_default();
        let is_shared = |native: &i64| shared.is_empty() || self.device.format_of(*native).is_some_and(|format| shared.contains(&format));
        self.device.formats().into_iter().filter(is_shared).collect()
    }

    /// The images of a swapchain, as the program's API names them.
    ///
    /// # Safety
    /// As for [`crate::border::enumerate`].  `room` points to structures of
    /// the program's API; if it passed others, they are as large.
    pub unsafe fn enumerate_images(&self, native: &[u64], capacity: u32, count: *mut u32, room: *mut XrSwapchainImageBaseHeader) -> Outcome {
        let function = "xrEnumerateSwapchainImages";
        // SAFETY: passed on to the caller.
        unsafe {
            match self.api {
                Api::Direct3D11 => enumerate_structures(native, (capacity, count, room.cast()), function, |name, image| {
                    let image: &mut XrSwapchainImageD3D11KHR = image;
                    image.texture = *name as *mut c_void;
                }),
                Api::Direct3D12 => enumerate_structures(native, (capacity, count, room.cast()), function, |name, image| {
                    let image: &mut XrSwapchainImageD3D12KHR = image;
                    image.texture = *name as *mut c_void;
                }),
                Api::Vulkan => enumerate_structures(native, (capacity, count, room.cast()), function, |name, image| {
                    let image: &mut XrSwapchainImageVulkanKHR = image;
                    image.image = *name;
                }),
                Api::OpenGl => enumerate_structures(native, (capacity, count, room.cast()), function, |name, image| {
                    let image: &mut XrSwapchainImageOpenGLKHR = image;
                    image.image = *name as u32;
                }),
            }
        }
    }
}

/// A failure of `xrCreateSession` that is the graphics device's fault.
pub fn unusable(what: &str, error: &ClientError) -> Failure {
    Failure::runtime(what, error).with_code(XrResult::ERROR_GRAPHICS_DEVICE_INVALID)
}

/// The LUID of the graphics card that drives the headset.
pub fn adapter(instance: &Instance) -> Outcome<u64> {
    if let Some(luid) = instance.display().and_then(|display| display.adapter_luid) {
        return Ok(luid);
    }
    // The runtime may still be starting its compositor, so this asks again
    // instead of using what was read before.
    let link = instance.link();
    let deadline = Instant::now() + COMPOSITOR_TIMEOUT;
    loop {
        let starting = link.block().flags.load(std::sync::atomic::Ordering::Acquire) & openvrx_ipc::shared::RUNTIME_STARTING != 0;
        match link.app(AppRequest::GetDisplay) {
            Ok(AppResponse::Display { display: Some(display) }) => {
                if let Some(luid) = display.adapter_luid {
                    instance.remember_display(Some(std::sync::Arc::new(display)));
                    return Ok(luid);
                }
            }
            Ok(_) => {}
            Err(error @ ClientError::Disconnected(_)) => {
                let failure = Failure::runtime("cannot ask for the graphics card", &error);
                return Err(failure.with_code(XrResult::ERROR_RUNTIME_FAILURE));
            }
            Err(error) => tracing::warn!(%error, "cannot ask for the graphics card"),
        }
        if !starting || Instant::now() >= deadline {
            let text = "the runtime doesn't say which graphics card drives the headset; its compositor isn't running";
            return Err(Failure::new(XrResult::ERROR_RUNTIME_FAILURE, text));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
