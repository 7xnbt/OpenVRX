//! The program's graphics device, as far as the runtime has to do with it.
//!
//! The compositor allocates every texture a program draws into, as shared
//! Direct3D 11 textures.  What differs between graphics APIs is how such a
//! texture and the session's fence are opened, what has to happen when an
//! image changes hands, and how a texture the program made itself is copied.
//! That is what [`GraphicsDevice`] and [`SwapchainImages`] cover.
//!
//! On Linux the textures are the compositor's Vulkan images, and only programs
//! that draw with Vulkan can open them so far.  That includes Windows games:
//! Proton draws with Vulkan for them.
//!
//! # A program that draws into the images (OpenXR)
//!
//! | OpenXR                        | here                                                       |
//! |-------------------------------|------------------------------------------------------------|
//! | `xrCreateSession`             | the device's `new`, [`GraphicsDevice::import_fence`]       |
//! | `xrEnumerateSwapchainFormats` | [`GraphicsDevice::formats`]                                |
//! | `xrCreateSwapchain`           | [`GraphicsDevice::format_of`], [`Session::open_swapchain`] |
//! | `xrEnumerateSwapchainImages`  | [`SwapchainImages::native`]                                |
//! | `xrAcquireSwapchainImage`     | [`OpenSwapchain::acquire`]                                 |
//! | `xrWaitSwapchainImage`        | [`OpenSwapchain::wait`]                                    |
//! | `xrReleaseSwapchainImage`     | [`OpenSwapchain::release`]                                 |
//! | `xrEndFrame`                  | [`Session::signal`], then [`Session::submit`]              |
//!
//! # A program that hands over its own textures (OpenVR)
//!
//! [`GraphicsDevice::describe`] tells what the texture is,
//! [`openvrx_ipc::formats::for_copies_of`] the format of a swapchain for it.
//! Then, for every frame: [`Swapchain::next_image`],
//! [`GraphicsDevice::copy`] for each eye, [`Session::signal`] and
//! [`Session::submit`].  `copy` does everything the images need, so
//! [`OpenSwapchain`]'s functions aren't used here.
//!
//! # Threads
//!
//! Each API has rules about who may use its device or queue when.  Both VR
//! APIs pass them on to the program, so nothing in here checks them; the
//! documentation of `Direct3D11`, `Direct3D12`, [`vulkan::Vulkan`] and
//! `OpenGl` says which functions touch what.

mod copying;
#[cfg(windows)]
pub mod d3d11;
#[cfg(windows)]
pub mod d3d12;
#[cfg(windows)]
pub mod opengl;
pub mod vulkan;

use std::ffi::c_void;
use std::sync::Arc;
use std::time::Duration;

use openvrx_core::display::PixelRect;
use openvrx_ipc::formats::{self, FORMATS};
use openvrx_ipc::session::SwapchainRequest;

use crate::foveation::{EyeArea, Foveated, Zones};
use crate::handles::{Fence, Handle};
use crate::session::Session;
use crate::swapchain::Swapchain;
use crate::ClientError;

/// How long [`OpenSwapchain::acquire`] waits for the compositor to let go of
/// an image that has to change hands.
const HAND_OVER_PATIENCE: Duration = Duration::from_millis(100);

/// The images of a swapchain in the program's graphics API.
pub trait SwapchainImages: Send + Sync {
    /// The API's own name for each image: a pointer to its texture object
    /// (`ID3D11Texture2D`, `ID3D12Resource`), a `VkImage`, or the name of an
    /// OpenGL texture.  Valid while this object lives.
    fn native(&self) -> &[u64];

    /// True when the GPU has something to do each time an image passes from
    /// the compositor to the program and back.
    fn changes_hands(&self) -> bool {
        false
    }

    /// Give `image` to the program, in the state its API promises for a
    /// swapchain image.  The compositor must be done with it.
    ///
    /// [`OpenSwapchain::acquire`] calls this.
    fn hand_out(&self, _image: u32) -> Result<(), ClientError> {
        Ok(())
    }

    /// Take `image` back from the program, which left it in the state it got
    /// it in, and has given the GPU everything that draws into it.
    ///
    /// [`OpenSwapchain::release`] calls this.
    fn take_back(&self, _image: u32) -> Result<(), ClientError> {
        Ok(())
    }
}

/// A texture the program made, as OpenVR programs hand them over.
#[derive(Debug, Clone, Copy)]
pub struct Source {
    /// What it is depends on the API: a pointer to an `ID3D11Texture2D`, to
    /// an `ID3D12Resource` or to a [`vulkan::VulkanImage`], or an OpenGL name
    /// that went through `opengl::texture` or `opengl::render_buffer`.
    pub texture: *mut c_void,
    /// Array slice.
    pub slice: u32,
}

/// What a [`Source`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceInfo {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Samples per pixel.
    pub samples: u32,
    /// `DXGI_FORMAT` it was created with, or the equivalent one.
    pub format: u32,
}

/// The program's graphics device.  There is one object per session.
pub trait GraphicsDevice: Send + Sync {
    /// LUID of the adapter it is on, when the API tells, and on Linux
    /// [`vulkan::card_number`].  It has to be the compositor's.
    fn adapter_luid(&self) -> Option<u64>;

    /// Open the session's fence.  Needed once, before
    /// [`GraphicsDevice::signal`].
    fn import_fence(&self, fence: Fence) -> Result<(), ClientError>;

    /// Have the GPU set the fence to `value` after everything the program
    /// asked of it so far.
    fn signal(&self, value: u64) -> Result<(), ClientError>;

    /// The API's own number for a `DXGI_FORMAT` out of
    /// [`openvrx_ipc::formats::FORMATS`]: a `DXGI_FORMAT`, a `VkFormat` or an
    /// internal format of OpenGL.  `None` when the API has nothing like it.
    fn native_format(&self, format: u32) -> Option<i64> {
        formats::find(format).map(|f| i64::from(f.format))
    }

    /// The `DXGI_FORMAT` for one of the API's own numbers: the inverse of
    /// [`GraphicsDevice::native_format`].
    fn format_of(&self, native: i64) -> Option<u32> {
        FORMATS.iter().map(|f| f.format).find(|format| self.native_format(*format) == Some(native))
    }

    /// Every format a swapchain can have, in the API's own numbers, the most
    /// useful ones first.
    fn formats(&self) -> Vec<i64> {
        FORMATS.iter().filter_map(|f| self.native_format(f.format)).collect()
    }

    /// True when the API stores the bottom row of a picture first.  Layers
    /// with such images need [`openvrx_ipc::shared::LAYER_FLIPPED`].
    fn is_bottom_up(&self) -> bool {
        false
    }

    /// What to ask the compositor for so that this API can open the result.
    /// [`Session::open_swapchain`] takes care of it.
    fn adapt_request(&self, request: SwapchainRequest) -> SwapchainRequest {
        request
    }

    /// Open the images of a swapchain, which was asked for with `request`
    /// after [`GraphicsDevice::adapt_request`].  They are there for the
    /// program to draw into.  Whether OpenGL sees what the compositor draws
    /// into them depends on its `Sharing`.
    fn import_images(&self, images: Vec<Handle>, request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError>;

    /// Look at a texture of the program.
    ///
    /// # Safety
    /// `source.texture` must be a live texture of this API.
    unsafe fn describe(&self, source: &Source) -> Result<SourceInfo, ClientError>;

    /// Copy `region` of a texture of the program to the corner where a slice
    /// of `target` begins.  That is one of [`SwapchainImages::native`], with a
    /// format that [`openvrx_ipc::formats::for_copies_of`] chose.  Rows are
    /// counted the way both store them, so they begin at the bottom where
    /// [`GraphicsDevice::is_bottom_up`] says so.
    ///
    /// # Safety
    /// As for [`GraphicsDevice::describe`], and for `target` as well.
    unsafe fn copy(&self, source: &Source, region: PixelRect, target: u64, slice: u32) -> Result<(), ClientError>;

    /// Shade the edges of the eyes' pictures coarser, with `strength` from
    /// 0 (off) to 1, for an eye whose picture is in `eye`.  Called for each
    /// eye whenever the program hands over its pictures, where it could
    /// draw; see [`crate::foveation`].
    ///
    /// Only Direct3D 11 on NVIDIA's cards can do it so far.
    fn foveate(&self, strength: f32, _eye: EyeArea) -> Foveated {
        match Zones::for_strength(strength) {
            None => Foveated::Off,
            Some(_) => Foveated::Unavailable("OpenVRX can only do it for programs that draw with Direct3D 11 so far".into()),
        }
    }
}

/// A swapchain together with its images in the program's graphics API.
pub struct OpenSwapchain {
    /// The images.
    pub images: Box<dyn SwapchainImages>,
    /// Which of them are free.
    pub swapchain: Arc<Swapchain>,
}

impl OpenSwapchain {
    /// Give the next image to the program, as `xrAcquireSwapchainImage` does.
    /// It may only draw after [`OpenSwapchain::wait`].  `None` as for
    /// [`Swapchain::acquire`].
    ///
    /// An image that [changes hands](SwapchainImages::changes_hands) does so
    /// here and not in `wait`, because OpenXR lets a runtime use the
    /// program's Vulkan queue here and not there.  The compositor has to be
    /// done with the image first.  With four images it nearly always is;
    /// otherwise this waits for it, up to a tenth of a second.
    ///
    /// An error is the graphics device's, and the program has no image then.
    /// That the runtime has ended, `wait` says.
    pub fn acquire(&self) -> Result<Option<u32>, ClientError> {
        let Some(image) = self.swapchain.acquire() else { return Ok(None) };
        if self.images.changes_hands() {
            match self.swapchain.wait_free(image, HAND_OVER_PATIENCE) {
                Ok(()) => {}
                // What is done too early now is a formality; the pixels are
                // safe, because the program waits again before it draws.
                Err(ClientError::Timeout) => {
                    tracing::warn!(swapchain = self.swapchain.id(), image, "the compositor still shows an image that the program takes");
                }
                // The runtime has ended, and nobody shows it any more.
                Err(error) => tracing::debug!(%error, "the program takes an image that can't be shown"),
            }
            self.images.hand_out(image).inspect_err(|_| self.swapchain.put_back(image))?;
        }
        Ok(Some(image))
    }

    /// Wait until the program may draw into the oldest image it has taken and
    /// not yet waited for, as `xrWaitSwapchainImage` does.  See
    /// [`Swapchain::wait`].
    pub fn wait(&self, timeout: Duration) -> Result<Option<u32>, ClientError> {
        self.swapchain.wait(timeout)
    }

    /// The program has given the GPU everything that draws into the oldest
    /// image it waited for, as `xrReleaseSwapchainImage` says.  `None` as for
    /// [`Swapchain::release`].
    pub fn release(&self) -> Result<Option<u32>, ClientError> {
        let Some(image) = self.swapchain.release() else { return Ok(None) };
        self.images.take_back(image)?;
        Ok(Some(image))
    }
}

/// What Vulkan and OpenGL have to ask for: textures whose slices they look
/// for in the same places as Direct3D 11.  See [`USAGE_ALL_MIPS`](openvrx_ipc::session::USAGE_ALL_MIPS).
fn with_matching_slices(mut request: SwapchainRequest) -> SwapchainRequest {
    if request.array_size > 1 && request.mip_count > 1 {
        request.usage |= openvrx_ipc::session::USAGE_ALL_MIPS;
    }
    request
}

impl Session {
    /// Allocate textures and open them on `device`.
    pub fn open_swapchain(self: &Arc<Self>, device: &dyn GraphicsDevice, request: SwapchainRequest) -> Result<OpenSwapchain, ClientError> {
        let request = device.adapt_request(request);
        let (swapchain, handles, _) = self.create_swapchain(request)?;
        Ok(OpenSwapchain { images: device.import_images(handles, &request)?, swapchain })
    }
}
