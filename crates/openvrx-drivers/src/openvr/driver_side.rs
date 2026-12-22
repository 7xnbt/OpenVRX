//! The interfaces drivers implement and OpenVRX calls.

use std::ffi::{c_char, c_void};
use std::fmt;
use std::mem::size_of;
use std::ptr::NonNull;

use super::types::{
    DirectModeFrameTiming, DistortionCoordinates, DriverPose, PresentInfo, SwapTextureSet, SwapTextureSetDesc, Throttling,
};

/// An object of a driver, as a pointer to one of its interfaces shows it.
#[repr(C)]
pub struct Object<V> {
    /// The interface's functions.
    pub vtable: *const V,
}

/// A pointer to an object of a driver that isn't null.
///
/// Whether the object is still alive nobody can tell from the pointer.  It
/// is as long as the driver hasn't been told to stop, which everybody who
/// calls a driver has to see to.
pub struct Pointer<V>(NonNull<Object<V>>);

impl<V> Pointer<V> {
    /// Take a pointer from a driver; `None` for null.
    pub fn new(pointer: *mut c_void) -> Option<Self> {
        NonNull::new(pointer.cast()).map(Self)
    }

    /// The pointer as the object's functions want it.
    pub fn as_ptr(self) -> *mut Object<V> {
        self.0.as_ptr()
    }
}

impl<V> fmt::Debug for Pointer<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<V> Clone for Pointer<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for Pointer<V> {}

// SAFETY: the pointer is only an address.  What may be called through it on
// which thread is up to the `unsafe` code that calls.
unsafe impl<V> Send for Pointer<V> {}
// SAFETY: as above.
unsafe impl<V> Sync for Pointer<V> {}

/// The one function a driver's library exports.  It returns the interface
/// asked for, or null and an `EVRInitError`.
pub type HmdDriverFactory = unsafe extern "system" fn(name: *const c_char, error: *mut i32) -> *mut c_void;

/// The name of that function.
pub const FACTORY_NAME: &[u8] = b"HmdDriverFactory\0";

/// `IServerTrackedDeviceProvider_004`: the driver as a whole.
#[repr(C)]
pub struct ServerProviderVtable {
    /// Start.  Returns an `EVRInitError`.
    pub init: unsafe extern "system" fn(*mut Object<Self>, *mut c_void) -> i32,
    /// Stop everything.  The library may be unloaded afterwards.
    pub cleanup: unsafe extern "system" fn(*mut Object<Self>),
    /// The interfaces the driver was built for: a list that ends with null.
    pub get_interface_versions: unsafe extern "system" fn(*mut Object<Self>) -> *const *const c_char,
    /// Called over and over.
    pub run_frame: unsafe extern "system" fn(*mut Object<Self>),
    /// Not used by SteamVR any more.
    pub should_block_standby_mode: unsafe extern "system" fn(*mut Object<Self>) -> u8,
    /// Nobody is using VR.
    pub enter_standby: unsafe extern "system" fn(*mut Object<Self>),
    /// Somebody is using VR again.
    pub leave_standby: unsafe extern "system" fn(*mut Object<Self>),
}

const _: () = assert!(size_of::<ServerProviderVtable>() == 7 * 8);

/// The name of [`ServerProviderVtable`].
pub const SERVER_PROVIDER: &std::ffi::CStr = c"IServerTrackedDeviceProvider_004";

/// `ITrackedDeviceServerDriver_005`: one device.
#[repr(C)]
pub struct ServerDeviceVtable {
    /// The device is in use under this index.  Returns an `EVRInitError`.
    pub activate: unsafe extern "system" fn(*mut Object<Self>, u32) -> i32,
    /// The device isn't in use any more.
    pub deactivate: unsafe extern "system" fn(*mut Object<Self>),
    /// The device should go to sleep.
    pub enter_standby: unsafe extern "system" fn(*mut Object<Self>),
    /// One of the interfaces below, or null.
    pub get_component: unsafe extern "system" fn(*mut Object<Self>, *const c_char) -> *mut c_void,
    /// A request in a language of the driver's own, and room for the answer.
    pub debug_request: unsafe extern "system" fn(*mut Object<Self>, *const c_char, *mut c_char, u32),
    /// Not used by SteamVR any more; drivers push poses.
    pub get_pose: unsafe extern "system" fn(*mut Object<Self>, *mut DriverPose) -> *mut DriverPose,
}

const _: () = assert!(size_of::<ServerDeviceVtable>() == 6 * 8);

/// `IVRDisplayComponent_003`: a headset's display.  Version 2 is the same
/// without the last function.
#[repr(C)]
pub struct DisplayVtable {
    /// x, y, width and height of the panel on the desktop.
    pub get_window_bounds: unsafe extern "system" fn(*mut Object<Self>, *mut i32, *mut i32, *mut u32, *mut u32),
    /// Whether the panel is an ordinary monitor.
    pub is_display_on_desktop: unsafe extern "system" fn(*mut Object<Self>) -> u8,
    /// Whether there is a panel at all.
    pub is_display_real_display: unsafe extern "system" fn(*mut Object<Self>) -> u8,
    /// Width and height of the image to draw for each eye.
    pub get_recommended_render_target_size: unsafe extern "system" fn(*mut Object<Self>, *mut u32, *mut u32),
    /// x, y, width and height of an eye's part of the panel.
    pub get_eye_output_viewport: unsafe extern "system" fn(*mut Object<Self>, i32, *mut u32, *mut u32, *mut u32, *mut u32),
    /// Tangents of the left, right, top and bottom edge of an eye's view.
    pub get_projection_raw: unsafe extern "system" fn(*mut Object<Self>, i32, *mut f32, *mut f32, *mut f32, *mut f32),
    /// Where a point of the panel is in the image.
    pub compute_distortion: unsafe extern "system" fn(*mut Object<Self>, *mut DistortionCoordinates, i32, f32, f32) -> *mut DistortionCoordinates,
    /// The way back, for one colour.  Version 3 only.
    pub compute_inverse_distortion: unsafe extern "system" fn(*mut Object<Self>, *mut [f32; 2], i32, u32, f32, f32) -> u8,
}

const _: () = assert!(size_of::<DisplayVtable>() == 8 * 8);

/// The names of [`DisplayVtable`], newest first.
pub const DISPLAY: [&std::ffi::CStr; 2] = [c"IVRDisplayComponent_003", c"IVRDisplayComponent_002"];

/// `IVRDriverDirectModeComponent_007` to `_009`: a driver that shows the
/// eyes' images itself.
#[repr(C)]
pub struct DirectModeVtable {
    /// Make textures for the process with this id.
    pub create_swap_texture_set: unsafe extern "system" fn(*mut Object<Self>, u32, *const SwapTextureSetDesc, *mut SwapTextureSet),
    /// Free the set one of whose handles this is.
    pub destroy_swap_texture_set: unsafe extern "system" fn(*mut Object<Self>, u64),
    /// Free everything made for this process.
    pub destroy_all_swap_texture_sets: unsafe extern "system" fn(*mut Object<Self>, u32),
    /// Which texture of each set to draw into next.
    pub get_next_swap_texture_set_index: unsafe extern "system" fn(*mut Object<Self>, *const u64, *mut u32),
    /// Two `SubmitLayerPerEye_t` whose size depends on the version.
    pub submit_layer: unsafe extern "system" fn(*mut Object<Self>, *const c_void),
    /// Show the submitted layers.
    pub present: unsafe extern "system" fn(*mut Object<Self>, u64),
    /// The frame was handed over.  Version 7 has no argument; passing one
    /// does no harm, because the caller cleans up after a call.
    pub post_present: unsafe extern "system" fn(*mut Object<Self>, *const Throttling),
    /// What became of the last frame.
    pub get_frame_timing: unsafe extern "system" fn(*mut Object<Self>, *mut DirectModeFrameTiming),
}

const _: () = assert!(size_of::<DirectModeVtable>() == 8 * 8);

/// The names of [`DirectModeVtable`] with their version numbers, newest
/// first.
pub const DIRECT_MODE: [(&std::ffi::CStr, u32); 3] = [
    (c"IVRDriverDirectModeComponent_009", 9),
    (c"IVRDriverDirectModeComponent_008", 8),
    (c"IVRDriverDirectModeComponent_007", 7),
];

/// `IVRVirtualDisplay_002`: a driver that shows the finished image.
#[repr(C)]
pub struct VirtualDisplayVtable {
    /// An image, and the size of its description.
    pub present: unsafe extern "system" fn(*mut Object<Self>, *const PresentInfo, u32),
    /// Wait until the last image is being shown.
    pub wait_for_present: unsafe extern "system" fn(*mut Object<Self>),
    /// Seconds since the last refresh, and its number.  Returns whether it
    /// is known.
    pub get_time_since_last_vsync: unsafe extern "system" fn(*mut Object<Self>, *mut f32, *mut u64) -> u8,
}

const _: () = assert!(size_of::<VirtualDisplayVtable>() == 3 * 8);

/// The name of [`VirtualDisplayVtable`].
pub const VIRTUAL_DISPLAY: &std::ffi::CStr = c"IVRVirtualDisplay_002";

/// `IVRCameraComponent_003`: the camera of a device, from which SteamVR
/// shows its room view.  `bool`s are bytes.
#[repr(C)]
pub struct CameraVtable {
    /// Width and height of a picture in a format.
    pub get_camera_frame_dimensions: unsafe extern "system" fn(*mut Object<Self>, i32, *mut u32, *mut u32) -> u8,
    /// How many buffers it wants, and how large each is.
    pub get_camera_frame_buffering_requirements: unsafe extern "system" fn(*mut Object<Self>, *mut i32, *mut u32) -> u8,
    /// The buffers to put pictures in: a count, their addresses, their size.
    pub set_camera_frame_buffering: unsafe extern "system" fn(*mut Object<Self>, i32, *mut *mut c_void, u32) -> u8,
    /// Ask for pictures in an `ECameraVideoStreamFormat`.
    pub set_camera_video_stream_format: unsafe extern "system" fn(*mut Object<Self>, i32) -> u8,
    /// The format pictures come in.
    pub get_camera_video_stream_format: unsafe extern "system" fn(*mut Object<Self>) -> i32,
    /// Start sending pictures.
    pub start_video_stream: unsafe extern "system" fn(*mut Object<Self>) -> u8,
    /// Stop.
    pub stop_video_stream: unsafe extern "system" fn(*mut Object<Self>),
    /// Whether pictures come, whether they are paused, and for how long.
    pub is_video_stream_active: unsafe extern "system" fn(*mut Object<Self>, *mut u8, *mut f32) -> u8,
    /// The newest picture, or null when there is no new one.
    pub get_video_stream_frame: unsafe extern "system" fn(*mut Object<Self>) -> *const c_void,
    /// Give a picture back.
    pub release_video_stream_frame: unsafe extern "system" fn(*mut Object<Self>, *const c_void),
    /// Let the camera choose its exposure, or not.
    pub set_auto_exposure: unsafe extern "system" fn(*mut Object<Self>, u8) -> u8,
    pub pause_video_stream: unsafe extern "system" fn(*mut Object<Self>) -> u8,
    pub resume_video_stream: unsafe extern "system" fn(*mut Object<Self>) -> u8,
    /// Where a point of a camera's picture is without its lens.
    pub get_camera_distortion: unsafe extern "system" fn(*mut Object<Self>, u32, f32, f32, *mut f32, *mut f32) -> u8,
    /// A camera's projection for an `EVRTrackedCameraFrameType`, near, far.
    pub get_camera_projection: unsafe extern "system" fn(*mut Object<Self>, u32, i32, f32, f32, *mut [[f32; 4]; 4]) -> u8,
    /// Pictures a second of the processor and of the sensor.
    pub set_frame_rate: unsafe extern "system" fn(*mut Object<Self>, i32, i32) -> u8,
    /// An object whose one function the driver calls when a picture is
    /// ready.
    pub set_camera_video_sink_callback: unsafe extern "system" fn(*mut Object<Self>, *mut c_void) -> u8,
    pub get_camera_compatibility_mode: unsafe extern "system" fn(*mut Object<Self>, *mut i32) -> u8,
    pub set_camera_compatibility_mode: unsafe extern "system" fn(*mut Object<Self>, i32) -> u8,
    /// The part of a picture of a frame type: left, top, width, height.
    pub get_camera_frame_bounds: unsafe extern "system" fn(*mut Object<Self>, i32, *mut u32, *mut u32, *mut u32, *mut u32) -> u8,
    /// A camera's focal length and centre in pixels, and its lens.
    pub get_camera_intrinsics:
        unsafe extern "system" fn(*mut Object<Self>, u32, i32, *mut [f32; 2], *mut [f32; 2], *mut i32, *mut [f64; 8]) -> u8,
}

const _: () = assert!(size_of::<CameraVtable>() == 21 * 8);

/// The name of [`CameraVtable`].
pub const CAMERA: &std::ffi::CStr = c"IVRCameraComponent_003";

/// Call a function of a driver's object.
///
/// The arguments after the function's name go behind the object.  The
/// caller vouches that the object is alive, and must not hold any lock: the
/// driver may call back at once, from this or another thread.
macro_rules! call {
    ($object:expr, $function:ident $(, $argument:expr)* $(,)?) => {{
        let object = $object.as_ptr();
        ((*(*object).vtable).$function)(object $(, $argument)*)
    }};
}
pub(crate) use call;
