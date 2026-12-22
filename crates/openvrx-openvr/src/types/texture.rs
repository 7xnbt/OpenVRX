//! Textures that programs hand over.

use std::ffi::c_void;

use super::{layouts, Matrix34, Matrix44, Vector2};

/// `ETextureType`.
pub mod kind {
    /// `ID3D10Texture2D` or `ID3D11Texture2D`.
    pub const DIRECT3D: i32 = 0;
    /// The name of an OpenGL texture or render buffer, as if it were an
    /// address.
    pub const OPENGL: i32 = 1;
    /// [`super::VulkanTexture`].
    pub const VULKAN: i32 = 2;
    /// [`super::Direct3D12Texture`].
    pub const DIRECT3D12: i32 = 4;
    /// A handle that `IDXGIResource` gives.
    pub const DXGI_SHARED_HANDLE: i32 = 5;
    /// The address of a handle.
    pub const SHARED_HANDLE: i32 = 8;
}

/// `EColorSpace`.
pub mod color_space {
    /// Gamma for eight bits per colour, linear for everything else.
    pub const AUTO: i32 = 0;
    /// The numbers are gamma-encoded.
    pub const GAMMA: i32 = 1;
    /// The numbers are linear light.
    pub const LINEAR: i32 = 2;
}

/// A texture (`Texture_t`).
///
/// For some flags of `Submit` more follows it: a pose ([`Matrix34`]), then
/// [`DepthInfo`], then [`MotionInfo`], each of them only if its flag is set.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Texture {
    /// What it is depends on `kind`.
    pub handle: *mut c_void,
    /// One of [`kind`].
    pub kind: i32,
    /// One of [`color_space`].
    pub color_space: i32,
}

/// The part of a texture that counts (`VRTextureBounds_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureBounds {
    /// Left edge.
    pub u_min: f32,
    /// Upper edge; with OpenGL the lower one.
    pub v_min: f32,
    /// Right edge.
    pub u_max: f32,
    /// Lower edge; with OpenGL the upper one.
    pub v_max: f32,
}

impl Default for TextureBounds {
    fn default() -> Self {
        Self { u_min: 0.0, v_min: 0.0, u_max: 1.0, v_max: 1.0 }
    }
}

/// How far away everything in an image is (`VRTextureDepthInfo_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthInfo {
    /// The depth texture, of the same kind as the image.
    pub handle: *mut c_void,
    /// The projection it was drawn with.
    pub projection: Matrix44,
    /// Depth of the near and of the far end, 0 and 1 for most programs.
    pub range: Vector2,
}

/// How everything in an image moves (`VRTextureMotionInfo_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionInfo {
    /// The motion vectors, of the same kind as the image.
    pub handle: *mut c_void,
    /// How the head moved meanwhile.
    pub delta_pose: Matrix44,
}

/// A Direct3D 12 texture (`D3D12TextureData_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Direct3D12Texture {
    /// `ID3D12Resource`.
    pub resource: *mut c_void,
    /// `ID3D12CommandQueue` the program draws with.
    pub queue: *mut c_void,
    /// The graphics card, if there are several in one.
    pub node_mask: u32,
}

/// A Vulkan texture (`VRVulkanTextureData_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VulkanTexture {
    /// `VkImage`.
    pub image: u64,
    /// `VkDevice`.
    pub device: *mut c_void,
    /// `VkPhysicalDevice`.
    pub physical_device: *mut c_void,
    /// `VkInstance`.
    pub instance: *mut c_void,
    /// `VkQueue` the program draws with.
    pub queue: *mut c_void,
    /// Family of that queue.
    pub queue_family: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `VkFormat`.
    pub format: u32,
    /// Samples per pixel.
    pub samples: u32,
}

/// A Vulkan texture with several slices (`VRVulkanTextureArrayData_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VulkanTextureArray {
    /// The texture.
    pub texture: VulkanTexture,
    /// The slice that counts.
    pub index: u32,
    /// How many there are.
    pub size: u32,
}

layouts! {
    Texture = 16,
    TextureBounds = 16,
    (Texture, Matrix34) = 64,
    DepthInfo = 80,
    MotionInfo = 72,
    Direct3D12Texture = 24,
    VulkanTexture = 64,
    VulkanTextureArray = 72,
}
