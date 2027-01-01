//! Textures of programs on Linux.  Only those of Vulkan can be shown; Proton
//! makes them out of what Windows games draw with Direct3D.

use std::ffi::c_void;

use ash::vk::Handle as _;
use openvrx_client::graphics::vulkan::{Vulkan, VulkanImage};
use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;

use super::{missing, open_vulkan, vulkan_image, Problem, Slice};
use crate::types::{texture_kind, Texture};

/// A device is the same one as before when this is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    /// `VkDevice` and `VkQueue`.
    Vulkan(*mut c_void, *mut c_void),
}

pub(super) enum Graphics {
    Vulkan(Vulkan),
}

impl Graphics {
    pub fn device(&self) -> &dyn GraphicsDevice {
        let Self::Vulkan(device) = self;
        device
    }

    /// Vulkan knows no current device.
    pub fn is_current(&self) -> bool {
        true
    }
}

/// What [`openvrx_client::graphics::Source::texture`] points to.
pub(super) struct Native(VulkanImage);

impl Native {
    pub fn address(&self) -> *mut c_void {
        std::ptr::from_ref(&self.0).cast_mut().cast()
    }

    /// How many slices it has.
    ///
    /// # Safety
    /// None here; Windows has to ask the texture.
    pub unsafe fn slices(&self, _texture: &Texture, _flags: i32) -> u32 {
        self.0.array_size.max(1)
    }
}

/// What a texture is, whose it is, and which slice counts if it says so
/// itself.
///
/// # Safety
/// `texture` must be what it says.
pub(super) unsafe fn recognize(texture: &Texture, flags: i32, slice: Slice) -> Result<(Native, Owner, Option<u32>), Problem> {
    if texture.handle.is_null() {
        return missing("the program passed none");
    }
    match texture.kind {
        texture_kind::VULKAN => {
            // SAFETY: the caller says what it is.
            let (image, owner, slice) = unsafe { vulkan_image(texture, flags, slice) };
            if !image.image.is_null() && !image.can_be_shown() {
                return Err(Problem::VulkanFormat(image.format.as_raw()));
            }
            Ok((Native(image), owner, slice))
        }
        texture_kind::OPENGL => Err(Problem::Unsupported("on Linux OpenVRX takes textures of Vulkan and none of OpenGL yet")),
        texture_kind::SHARED_HANDLE => Err(Problem::Unsupported("on Linux OpenVRX takes textures of Vulkan and no DMA-BUFs yet")),
        texture_kind::DIRECT3D | texture_kind::DIRECT3D12 | texture_kind::DXGI_SHARED_HANDLE => {
            Err(Problem::Unsupported("there is no Direct3D on Linux; Proton passes on Vulkan textures instead"))
        }
        other => Err(Problem::Missing(format!("OpenVRX doesn't know textures of kind {other}"))),
    }
}

/// Make use of the device a texture is on.
///
/// # Safety
/// The texture and what made it must be live.
pub(super) unsafe fn open(texture: &Texture, _native: &Native) -> Result<Graphics, ClientError> {
    // SAFETY: passed on to the caller.
    unsafe { open_vulkan(texture) }.map(Graphics::Vulkan)
}
