//! The structures drivers and their host exchange.
//!
//! Sizes and offsets are checked at compile time.  They hold for Windows and
//! for Linux.  Only [`Event`] is another one there: the header packs it more
//! tightly.

use std::ffi::{c_char, c_void};
use std::mem::{align_of, offset_of, size_of};

/// Check the size of a structure and where its fields are.
macro_rules! layout {
    ($type:ty: $size:literal bytes, $($field:ident at $offset:literal),+ $(,)?) => {
        const _: () = {
            assert!(size_of::<$type>() == $size);
            $(assert!(offset_of!($type, $field) == $offset);)+
        };
    };
}

/// A row-major 3x4 matrix (`HmdMatrix34_t`).
pub type Matrix34 = [[f32; 4]; 3];
/// A row-major 4x4 matrix (`HmdMatrix44_t`).
pub type Matrix44 = [[f32; 4]; 4];

const _: () = assert!(size_of::<Matrix34>() == 48 && size_of::<Matrix44>() == 64);

/// A rotation (`HmdQuaternion_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Quaternion {
    /// Real part; it comes first.
    pub w: f64,
    /// Imaginary part, x.
    pub x: f64,
    /// Imaginary part, y.
    pub y: f64,
    /// Imaginary part, z.
    pub z: f64,
}

/// What a driver says about where a device is (`DriverPose_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DriverPose {
    /// When the pose was true, in seconds from now; usually negative.
    pub time_offset: f64,
    /// Rotation from the driver's space to the tracking space.
    pub world_from_driver_rotation: Quaternion,
    /// Where the driver's space begins in the tracking space.
    pub world_from_driver_translation: [f64; 3],
    /// Rotation from the device's head or hand position to the tracked point.
    pub driver_from_head_rotation: Quaternion,
    /// The head or hand position seen from the tracked point.
    pub driver_from_head_translation: [f64; 3],
    /// Position of the tracked point in the driver's space, in metres.
    pub position: [f64; 3],
    /// Metres per second, in the driver's space.
    pub velocity: [f64; 3],
    /// Metres per second squared, in the driver's space.
    pub acceleration: [f64; 3],
    /// Rotation of the tracked point in the driver's space.
    pub rotation: Quaternion,
    /// Radians per second about the axes of the driver's space.
    pub angular_velocity: [f64; 3],
    /// Radians per second squared.
    pub angular_acceleration: [f64; 3],
    /// `ETrackingResult`.
    pub result: i32,
    /// `bool`: the pose can be used.
    pub pose_is_valid: u8,
    /// `bool`: the heading isn't anchored to anything.
    pub will_drift_in_yaw: u8,
    /// `bool`: only the rotation is measured; the host may guess the position.
    pub should_apply_head_model: u8,
    /// `bool`: the device is there.
    pub device_is_connected: u8,
}

layout!(DriverPose: 280 bytes,
    time_offset at 0, world_from_driver_rotation at 8, world_from_driver_translation at 40, driver_from_head_rotation at 64,
    driver_from_head_translation at 96, position at 120, velocity at 144, acceleration at 168, rotation at 192,
    angular_velocity at 224, angular_acceleration at 248, result at 272, pose_is_valid at 276, will_drift_in_yaw at 277,
    should_apply_head_model at 278, device_is_connected at 279);
const _: () = assert!(align_of::<DriverPose>() == 8);

/// One device in `GetRawTrackedDevicePoses` (`TrackedDevicePose_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrackedDevicePose {
    /// Tracking space from device.
    pub device_to_absolute: Matrix34,
    /// Metres per second.
    pub velocity: [f32; 3],
    /// Radians per second.
    pub angular_velocity: [f32; 3],
    /// `ETrackingResult`.
    pub result: i32,
    /// `bool`
    pub pose_is_valid: u8,
    /// `bool`
    pub device_is_connected: u8,
}

layout!(TrackedDevicePose: 80 bytes,
    device_to_absolute at 0, velocity at 48, angular_velocity at 60, result at 72, pose_is_valid at 76, device_is_connected at 77);

/// What an event is about; the meaning depends on its type
/// (`VREvent_Data_t`).
///
/// In C++ it has the alignment of a 64-bit number.  On Linux it can't have it
/// here, because it's part of a packed structure there.
#[cfg_attr(windows, repr(C, align(8)))]
#[cfg_attr(not(windows), repr(C))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventData(pub [u8; 48]);

impl Default for EventData {
    fn default() -> Self {
        Self([0; 48])
    }
}

impl EventData {
    /// Put `bytes` at `offset`.  What lies beyond the end is left out.
    pub fn with(mut self, offset: usize, bytes: &[u8]) -> Self {
        for (slot, byte) in self.0.iter_mut().skip(offset).zip(bytes) {
            *slot = *byte;
        }
        self
    }
}

/// An event (`VREvent_t`).
#[cfg_attr(windows, repr(C))]
#[cfg_attr(not(windows), repr(C, packed(4)))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    /// `EVREventType`.
    pub event_type: u32,
    /// The device, or [`super::numbers::INVALID_DEVICE`].
    pub device: u32,
    /// Seconds since it happened.
    pub age_seconds: f32,
    /// More about it.
    pub data: EventData,
}

#[cfg(windows)]
layout!(Event: 64 bytes, event_type at 0, device at 4, age_seconds at 8, data at 16);
#[cfg(not(windows))]
layout!(Event: 60 bytes, event_type at 0, device at 4, age_seconds at 8, data at 12);
const _: () = assert!(size_of::<EventData>() == 48);

/// A request to read a property (`PropertyRead_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PropertyRead {
    /// In: `ETrackedDeviceProperty`.
    pub property: i32,
    /// In: where the value goes.
    pub buffer: *mut c_void,
    /// In: how much room there is.
    pub buffer_size: u32,
    /// Out: the value's type.
    pub tag: u32,
    /// Out: how much room the value takes.
    pub required_size: u32,
    /// Out: `ETrackedPropertyError`.
    pub error: i32,
}

layout!(PropertyRead: 32 bytes, property at 0, buffer at 8, buffer_size at 16, tag at 20, required_size at 24, error at 28);

/// A request to change a property (`PropertyWrite_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PropertyWrite {
    /// In: `ETrackedDeviceProperty`.
    pub property: i32,
    /// In: `EPropertyWriteType`.
    pub write_type: i32,
    /// In: the error readers get, for `PropertyWrite_SetError`.
    pub set_error: i32,
    /// In: the value.
    pub buffer: *const c_void,
    /// In: its size.
    pub buffer_size: u32,
    /// In: its type.
    pub tag: u32,
    /// Out: `ETrackedPropertyError`.
    pub error: i32,
}

layout!(PropertyWrite: 40 bytes,
    property at 0, write_type at 4, set_error at 8, buffer at 16, buffer_size at 24, tag at 28, error at 32);

/// A request to read a value by its path (`PathRead_t`, only in the C header).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PathRead {
    /// In: the path's handle, or 0 if it's in `name`.
    pub path: u64,
    /// In: where the value goes.
    pub buffer: *mut c_void,
    /// In: how much room there is.
    pub buffer_size: u32,
    /// Out: the value's type.
    pub tag: u32,
    /// Out: how much room the value takes.
    pub required_size: u32,
    /// Out: `ETrackedPropertyError`.
    pub error: i32,
    /// In: the path as a text, or null.
    pub name: *const c_char,
}

layout!(PathRead: 40 bytes,
    path at 0, buffer at 8, buffer_size at 16, tag at 20, required_size at 24, error at 28, name at 32);

/// A request to change a value by its path (`PathWrite_t`, only in the C
/// header).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PathWrite {
    /// In: the path's handle, or 0 if it's in `name`.
    pub path: u64,
    /// In: `EPropertyWriteType`.
    pub write_type: i32,
    /// In: the error readers get, for `PropertyWrite_SetError`.
    pub set_error: i32,
    /// In: the value.
    pub buffer: *const c_void,
    /// In: its size.
    pub buffer_size: u32,
    /// In: its type.
    pub tag: u32,
    /// Out: `ETrackedPropertyError`.
    pub error: i32,
    /// In: the path as a text, or null.
    pub name: *const c_char,
    /// In, `bool`: tell others about the change.
    pub post_events: u8,
    /// Out, `bool`: the value was another one before.
    pub value_changed: u8,
}

layout!(PathWrite: 56 bytes,
    path at 0, write_type at 8, set_error at 12, buffer at 16, buffer_size at 24, tag at 28, error at 32, name at 40,
    post_events at 48, value_changed at 49);

/// A bone of a hand (`VRBoneTransform_t`).  The rotation starts with its
/// real part, unlike core's.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoneTransform {
    /// x, y, z and a 1.
    pub position: [f32; 4],
    /// w, x, y, z.
    pub orientation: [f32; 4],
}

layout!(BoneTransform: 32 bytes, position at 0, orientation at 16);

/// Where the user looks (`VREyeTrackingData_t`).
///
/// `IVRDriverInput_005` added 12 bytes at the end (how far each eye is open
/// and whether that is known), which OpenVRX doesn't use; the part up to
/// there is the same.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EyeGaze {
    /// `bool`: eye tracking is on.
    pub active: u8,
    /// `bool`: the numbers below are measured.
    pub valid: u8,
    /// `bool`: the eyes are seen right now.
    pub tracked: u8,
    /// Where the gaze starts, relative to the head.
    pub origin: [f32; 3],
    /// A point it goes through.
    pub target: [f32; 3],
}

layout!(EyeGaze: 28 bytes, active at 0, valid at 1, tracked at 2, origin at 4, target at 16);

/// Where the three colours of a point of the panel are in the image
/// (`DistortionCoordinates_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DistortionCoordinates {
    /// u and v for red.
    pub red: [f32; 2],
    /// u and v for green.
    pub green: [f32; 2],
    /// u and v for blue.
    pub blue: [f32; 2],
}

layout!(DistortionCoordinates: 24 bytes, red at 0, green at 8, blue at 16);

/// A rectangle (`HmdRect2_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect2 {
    /// x and y.
    pub top_left: [f32; 2],
    /// x and y.
    pub bottom_right: [f32; 2],
}

layout!(Rect2: 16 bytes, top_left at 0, bottom_right at 8);

/// What textures the compositor asks for
/// (`IVRDriverDirectModeComponent::SwapTextureSetDesc_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SwapTextureSetDesc {
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// `DXGI_FORMAT`.
    pub format: u32,
    /// Samples per pixel.
    pub sample_count: u32,
}

layout!(SwapTextureSetDesc: 16 bytes, width at 0, height at 4, format at 8, sample_count at 12);

/// The textures a driver made
/// (`IVRDriverDirectModeComponent::SwapTextureSet_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SwapTextureSet {
    /// Shared handles.
    pub handles: [u64; 3],
    /// `VRSwapTextureFlag`.
    pub flags: u32,
}

layout!(SwapTextureSet: 32 bytes, handles at 0, flags at 24);

/// One eye of a layer, for `IVRDriverDirectModeComponent_007` and `_008`
/// (`SubmitLayerPerEye_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayerEye007 {
    /// Shared handle of the colour texture.
    pub texture: u64,
    /// Shared handle of the depth texture, or 0.
    pub depth_texture: u64,
    /// The used part: u0, v0, u1, v1.
    pub bounds: [f32; 4],
    /// The projection the depth belongs to.
    pub projection: Matrix44,
    /// The head's pose the image was drawn for.
    pub head_pose: Matrix34,
}

layout!(LayerEye007: 144 bytes, texture at 0, depth_texture at 8, bounds at 16, projection at 32, head_pose at 96);

/// One eye of a layer, for `IVRDriverDirectModeComponent_009`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayerEye009 {
    /// Everything version 7 had.
    pub base: LayerEye007,
    /// How far ahead the head's pose was predicted, in seconds from now.
    pub prediction_seconds: f32,
}

layout!(LayerEye009: 152 bytes, base at 0, prediction_seconds at 144);

/// `IVRDriverDirectModeComponent::Throttling_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Throttling {
    /// Refreshes to skip after each frame.
    pub frames_to_throttle: u32,
    /// Refreshes to predict further ahead than usual.
    pub additional_frames_to_predict: u32,
}

layout!(Throttling: 8 bytes, frames_to_throttle at 0, additional_frames_to_predict at 4);

/// What became of a frame (`DriverDirectMode_FrameTiming`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirectModeFrameTiming {
    /// In: the size of this structure.
    pub size: u32,
    /// Times it was shown.
    pub presents: u32,
    /// Times it was shown later than planned.
    pub mispresented: u32,
    /// Frames that weren't shown.
    pub dropped: u32,
    /// In and out: how the frame was adjusted.
    pub reprojection_flags: u32,
}

layout!(DirectModeFrameTiming: 20 bytes, size at 0, presents at 4, mispresented at 8, dropped at 12, reprojection_flags at 16);

/// A finished image for `IVRVirtualDisplay` (`PresentInfo_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PresentInfo {
    /// Shared handle of the image.
    pub texture: u64,
    /// `EVSync`: 0 show it at once, 1 show it with a refresh and hold up
    /// what is drawn next until then, 2 show it with a refresh and don't
    /// hold up anything.
    pub vsync: i32,
    /// Number of the frame.
    pub frame_id: u64,
    /// When the frame should be scanned out.
    pub vsync_time_seconds: f64,
}

layout!(PresentInfo: 32 bytes, texture at 0, vsync at 8, frame_id at 16, vsync_time_seconds at 24);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_data_takes_values_anywhere_and_never_grows() {
        let data = EventData::default().with(0, &7u64.to_le_bytes()).with(16, &1.5f32.to_le_bytes()).with(44, &[1; 12]);
        assert_eq!(data.0[0], 7);
        assert_eq!(data.0[16..20], 1.5f32.to_le_bytes());
        assert_eq!(data.0[44..], [1; 4]);
    }
}
