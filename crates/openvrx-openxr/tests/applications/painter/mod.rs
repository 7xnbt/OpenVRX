//! Drawing with the graphics APIs a program may use.
//!
//! A painter makes its device as the API's extension wants it, and fills
//! rectangles with a colour.  That is all the scenes need.

#[cfg(windows)]
pub mod d3d11;
#[cfg(windows)]
mod d3d12;
#[cfg(windows)]
mod opengl;
mod vulkan;

use std::ffi::c_void;

use openvrx_openxr::sys::*;

use crate::xr::Functions;

/// What a program draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawing {
    /// It draws nothing (`XR_MND_headless`).
    Nothing,
    /// Direct3D 11.
    #[cfg(windows)]
    Direct3D11,
    /// Direct3D 12.
    #[cfg(windows)]
    Direct3D12,
    /// Vulkan, with a device that the program makes.
    Vulkan,
    /// Vulkan, with a device that the runtime makes.
    Vulkan2,
    /// OpenGL.
    #[cfg(windows)]
    OpenGl,
}

impl Drawing {
    /// For scenes that aren't about drawing: what the system's software renderer
    /// has.
    #[cfg(windows)]
    pub const USUAL: Self = Self::Direct3D11;
    /// For scenes that aren't about drawing: what the system's software renderer
    /// has.
    #[cfg(not(windows))]
    pub const USUAL: Self = Self::Vulkan2;

    /// The extension it needs.
    pub fn extension(self) -> Option<&'static str> {
        Some(match self {
            Self::Nothing => "XR_MND_headless",
            #[cfg(windows)]
            Self::Direct3D11 => "XR_KHR_D3D11_enable",
            #[cfg(windows)]
            Self::Direct3D12 => "XR_KHR_D3D12_enable",
            Self::Vulkan => "XR_KHR_vulkan_enable",
            Self::Vulkan2 => "XR_KHR_vulkan_enable2",
            #[cfg(windows)]
            Self::OpenGl => "XR_KHR_opengl_enable",
        })
    }
}

/// A rectangle of an image.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    /// The image, as `xrEnumerateSwapchainImages` names it.
    pub image: u64,
    /// The swapchain's format.
    pub format: i64,
    /// Which slice.
    pub slice: u32,
    /// Which mip level.
    pub mip: u32,
    /// x, y, width and height; rows as they are in memory.
    pub rect: [u32; 4],
}

/// Somebody who draws.
pub trait Painter {
    /// The structure that `xrCreateSession` wants.
    fn binding(&self) -> *const c_void;

    /// The images of a swapchain.
    fn images(&self, xr: &Functions, swapchain: XrSwapchain) -> Vec<u64>;

    /// Fill a part of an image with a colour, which is linear light.
    fn fill(&self, part: &Part, colour: [f32; 4]);

    /// Fill a slice of a depth image.
    fn fill_depth(&self, part: &Part, depth: f32);

    /// Red, green, blue and alpha with eight bits each, gamma-encoded.
    fn colour_format(&self) -> i64;

    /// Depth as 32-bit float.
    fn depth_format(&self) -> i64;

    /// The `DXGI_FORMAT` whose pixels have the same bytes as those of one of
    /// this API's formats.
    fn dxgi(&self, format: i64) -> u32;

    /// The first row in memory is the lowest one of the picture.
    fn is_bottom_up(&self) -> bool {
        false
    }

    /// Wait until the GPU has done everything.  Before that a program may
    /// not destroy what it has drawn into; only Direct3D 11 sees to it by
    /// itself.
    fn finish(&self) {}

    /// What the API's own layer for debugging didn't like since the last
    /// call, where there is one.
    fn complaints(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Make a device the way the API's extension says.  Ends the program when
/// this PC can't do that.
pub fn open(drawing: Drawing, xr: &Functions, instance: XrInstance, system: XrSystemId) -> Option<Box<dyn Painter>> {
    Some(match drawing {
        Drawing::Nothing => return None,
        #[cfg(windows)]
        Drawing::Direct3D11 => Box::new(d3d11::Direct3D11::new(xr, instance, system)),
        #[cfg(windows)]
        Drawing::Direct3D12 => Box::new(d3d12::Direct3D12::new(xr, instance, system)),
        Drawing::Vulkan => Box::new(vulkan::Vulkan::new(xr, instance, system, vulkan::Maker::Program)),
        Drawing::Vulkan2 => Box::new(vulkan::Vulkan::new(xr, instance, system, vulkan::Maker::Runtime)),
        #[cfg(windows)]
        Drawing::OpenGl => Box::new(opengl::OpenGl::new(xr, instance, system)),
    })
}
