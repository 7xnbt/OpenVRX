//! Structures of overlays and notifications.

use std::ffi::c_void;

use super::{layouts, Texture, TextureBounds, Vector2, Vector3};

/// A ray (`VROverlayIntersectionParams_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntersectionParams {
    /// Where it begins.
    pub source: Vector3,
    /// Where it goes.
    pub direction: Vector3,
    /// `ETrackingUniverseOrigin` that both are relative to.
    pub origin: i32,
}

/// Where it hits an overlay (`VROverlayIntersectionResults_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IntersectionResults {
    /// The place in the room.
    pub point: Vector3,
    /// The direction the overlay faces there.
    pub normal: Vector3,
    /// The place on the overlay: 0 to 1 from its lower left corner.
    pub uv: Vector2,
    /// How far it is, in metres.
    pub distance: f32,
}

/// A part of an overlay that the pointer can touch
/// (`VROverlayIntersectionMaskPrimitive_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaskPrimitive {
    /// 0 for a rectangle, 1 for a circle.
    pub kind: i32,
    /// Left, top, width and height; or x and y of the middle and the radius.
    pub data: [f32; 4],
}

/// What an eye sees (`VROverlayProjection_t`): tangents of the angles to the
/// edges.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    /// Left edge.
    pub left: f32,
    /// Right edge.
    pub right: f32,
    /// Upper edge.
    pub top: f32,
    /// Lower edge.
    pub bottom: f32,
}

/// A graphics device (`VRNativeDevice_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeDevice {
    /// `ID3D11Device` or the address of a `VRVulkanDevice_t`.
    pub handle: *mut c_void,
    /// `EDeviceType`: 0 for Direct3D 11, 1 for Vulkan.
    pub kind: i32,
}

/// The picture of an overlay (`VROverlayView_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayView {
    /// The overlay.
    pub overlay: u64,
    /// Its picture; without an address while there is none.
    pub texture: Texture,
    /// The part of it that is shown.
    pub bounds: TextureBounds,
}

/// A small picture that comes with a notification (`NotificationBitmap_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotificationBitmap {
    /// The pixels, row by row from the top.
    pub pixels: *const c_void,
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
    /// Bytes for each of them.
    pub bytes_per_pixel: i32,
}

layouts! {
    IntersectionParams = 28,
    IntersectionResults = 36,
    MaskPrimitive = 20,
    Projection = 16,
    NativeDevice = 16,
    OverlayView = 40,
    NotificationBitmap = 24,
}
