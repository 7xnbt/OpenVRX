//! Textures of every graphics interface that programs use on Windows.

use std::ffi::c_void;

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::d3d12::Direct3D12;
use openvrx_client::graphics::opengl::{self, OpenGl};
use openvrx_client::graphics::vulkan::{Vulkan, VulkanImage};
use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;
use windows::core::{IUnknown, Interface};
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::{flags, missing, open_vulkan, vulkan_image, Problem, Slice};
use crate::types::{texture_kind, Direct3D12Texture, Texture};

/// A device is the same one as before when this is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    /// `ID3D11Device`.
    Direct3D11(*mut c_void),
    /// `ID3D12CommandQueue`.
    Direct3D12(*mut c_void),
    /// `VkDevice` and `VkQueue`.
    Vulkan(*mut c_void, *mut c_void),
    /// The current context, whichever that is.
    OpenGl,
}

pub(super) enum Graphics {
    Direct3D11(Direct3D11),
    Direct3D12(Direct3D12),
    Vulkan(Vulkan),
    OpenGl(OpenGl),
}

impl Graphics {
    pub fn device(&self) -> &dyn GraphicsDevice {
        match self {
            Self::Direct3D11(device) => device,
            Self::Direct3D12(device) => device,
            Self::Vulkan(device) => device,
            Self::OpenGl(device) => device,
        }
    }

    /// It can be used on this thread as it is now.
    pub fn is_current(&self) -> bool {
        match self {
            Self::OpenGl(device) => device.is_current(),
            _ => true,
        }
    }
}

/// What [`openvrx_client::graphics::Source::texture`] is for each graphics
/// interface.
pub(super) enum Native {
    Direct3D11(ID3D11Texture2D),
    Vulkan(VulkanImage),
    Other(*mut c_void),
}

impl Native {
    pub fn address(&self) -> *mut c_void {
        match self {
            Self::Direct3D11(texture) => texture.as_raw(),
            Self::Vulkan(image) => (image as *const VulkanImage).cast_mut().cast(),
            Self::Other(texture) => *texture,
        }
    }

    /// How many slices it has.
    ///
    /// # Safety
    /// It must be live, and what [`recognize`] made of `texture`.
    pub unsafe fn slices(&self, texture: &Texture, flags: i32) -> u32 {
        match (self, texture.kind) {
            (Self::Direct3D11(texture), _) => description(texture).ArraySize,
            // SAFETY: it is live; `recognize` made sure that there is one.
            (Self::Other(texture), texture_kind::DIRECT3D12) => unsafe { ID3D12Resource::from_raw_borrowed(texture) }
                // SAFETY: plain call.
                .map_or(1, |resource| u32::from(unsafe { resource.GetDesc() }.DepthOrArraySize)),
            (Self::Vulkan(image), _) => image.array_size.max(1),
            _ if flags & flags::GL_ARRAY != 0 => u32::MAX,
            _ => 1,
        }
    }
}

fn description(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain call that fills the structure.
    unsafe { texture.GetDesc(&mut description) };
    description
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
    // SAFETY: for all of this function: the caller says what it is.
    unsafe {
        match texture.kind {
            texture_kind::DIRECT3D => {
                let object = IUnknown::from_raw_borrowed(&texture.handle).expect("it isn't null");
                let Ok(texture) = object.cast::<ID3D11Texture2D>() else { return missing("it isn't one of Direct3D 11") };
                let Ok(device) = texture.GetDevice() else { return missing("it has no device") };
                Ok((Native::Direct3D11(texture), Owner::Direct3D11(device.as_raw()), None))
            }
            texture_kind::DIRECT3D12 => {
                let data = texture.handle.cast::<Direct3D12Texture>().read_unaligned();
                if data.resource.is_null() || data.queue.is_null() {
                    return missing("the program passed no resource or no queue");
                }
                Ok((Native::Other(data.resource), Owner::Direct3D12(data.queue), None))
            }
            texture_kind::VULKAN => {
                let (image, owner, slice) = vulkan_image(texture, flags, slice);
                Ok((Native::Vulkan(image), owner, slice))
            }
            texture_kind::OPENGL => {
                let name = texture.handle as usize as u32;
                let native = if flags & flags::GL_RENDER_BUFFER != 0 { opengl::render_buffer(name) } else { opengl::texture(name) };
                Ok((Native::Other(native), Owner::OpenGl, None))
            }
            other => Err(Problem::Missing(format!("OpenVRX doesn't know textures of kind {other}"))),
        }
    }
}

/// Make use of the device a texture is on.
///
/// # Safety
/// The texture and what made it must be live.
pub(super) unsafe fn open(texture: &Texture, native: &Native) -> Result<Graphics, ClientError> {
    // SAFETY: passed on to the caller.
    unsafe {
        Ok(match (native, texture.kind) {
            (Native::Direct3D11(texture), _) => Graphics::Direct3D11(Direct3D11::of_texture(texture.as_raw())?),
            (_, texture_kind::DIRECT3D12) => {
                let data = texture.handle.cast::<Direct3D12Texture>().read_unaligned();
                Graphics::Direct3D12(Direct3D12::new(std::ptr::null_mut(), data.queue)?)
            }
            (Native::Vulkan(_), _) => Graphics::Vulkan(open_vulkan(texture)?),
            _ => Graphics::OpenGl(OpenGl::current()?),
        })
    }
}
