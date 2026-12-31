//! The interfaces OpenVRX implements and drivers call.
//!
//! The first argument is always the object a driver got from
//! `GetGenericInterface`; see [`crate::interfaces`] for what is in it.

use std::ffi::{c_char, c_void};
use std::mem::size_of;

use super::types::{
    BoneTransform, DriverPose, Event, EventData, Matrix34, PathRead, PathWrite, PropertyRead, PropertyWrite, Rect2, TrackedDevicePose,
};

/// The object a call is made on.
pub type This = *mut c_void;

/// `IVRDriverContext`: the only thing a driver gets at first.
#[repr(C)]
pub struct DriverContextVtable {
    /// The interface with this name, or null and an `EVRInitError`.
    pub get_generic_interface: unsafe extern "system" fn(This, *const c_char, *mut i32) -> *mut c_void,
    /// The driver's handle, which is also its property container.
    pub get_driver_handle: unsafe extern "system" fn(This) -> u64,
}

const _: () = assert!(size_of::<DriverContextVtable>() == 2 * 8);

/// `IVRServerDriverHost_006`: devices, poses, events.
#[repr(C)]
pub struct ServerDriverHost006Vtable {
    /// Serial number, class and object of a new device.
    pub tracked_device_added: unsafe extern "system" fn(This, *const c_char, i32, *mut c_void) -> bool,
    /// A pose, and the size of the structure.
    pub tracked_device_pose_updated: unsafe extern "system" fn(This, u32, *const DriverPose, u32),
    /// The display refreshed this many seconds from now.
    pub vsync_event: unsafe extern "system" fn(This, f64),
    /// An event about a device.
    pub vendor_specific_event: unsafe extern "system" fn(This, u32, i32, *const EventData, f64),
    /// Whether the runtime is ending.
    pub is_exiting: unsafe extern "system" fn(This) -> bool,
    /// The next event, if there is one.
    pub poll_next_event: unsafe extern "system" fn(This, *mut Event, u32) -> bool,
    /// Where all devices are, or will be.
    pub get_raw_tracked_device_poses: unsafe extern "system" fn(This, f32, *mut TrackedDevicePose, u32),
    /// Reason, program, arguments and folder.
    pub request_restart: unsafe extern "system" fn(This, *const c_char, *const c_char, *const c_char, *const c_char),
    /// Timing of the compositor's last frames.
    pub get_frame_timings: unsafe extern "system" fn(This, *mut c_void, u32) -> u32,
    /// Where the eyes are in the head.
    pub set_display_eye_to_head: unsafe extern "system" fn(This, u32, *const Matrix34, *const Matrix34),
    /// What the eyes see.
    pub set_display_projection_raw: unsafe extern "system" fn(This, u32, *const Rect2, *const Rect2),
    /// How large to draw.
    pub set_recommended_render_target_size: unsafe extern "system" fn(This, u32, u32, u32),
}

const _: () = assert!(size_of::<ServerDriverHost006Vtable>() == 12 * 8);

/// A [`Matrix34`] as an argument of its own instead of a pointer to it.
#[cfg(not(windows))]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MatrixByValue(pub Matrix34);

/// `IVRServerDriverHost_005`.  No header here has it; its order comes from
/// the way SteamVR 2.19.7 forwards its calls to version 6.
#[repr(C)]
pub struct ServerDriverHost005Vtable {
    /// As in version 6.
    pub tracked_device_added: unsafe extern "system" fn(This, *const c_char, i32, *mut c_void) -> bool,
    /// As in version 6.
    pub tracked_device_pose_updated: unsafe extern "system" fn(This, u32, *const DriverPose, u32),
    /// As in version 6.
    pub vsync_event: unsafe extern "system" fn(This, f64),
    /// As in version 6.
    pub vendor_specific_event: unsafe extern "system" fn(This, u32, i32, *const EventData, f64),
    /// As in version 6.
    pub is_exiting: unsafe extern "system" fn(This) -> bool,
    /// As in version 6.
    pub poll_next_event: unsafe extern "system" fn(This, *mut Event, u32) -> bool,
    /// As in version 6.
    pub get_raw_tracked_device_poses: unsafe extern "system" fn(This, f32, *mut TrackedDevicePose, u32),
    /// The matrices are passed by value, which the calling convention of
    /// Windows turns into pointers.
    #[cfg(windows)]
    pub tracked_device_display_transform_updated: unsafe extern "system" fn(This, u32, *const Matrix34, *const Matrix34),
    /// The matrices are passed by value.
    #[cfg(not(windows))]
    pub tracked_device_display_transform_updated: unsafe extern "system" fn(This, u32, MatrixByValue, MatrixByValue),
    /// As in version 6.
    pub request_restart: unsafe extern "system" fn(This, *const c_char, *const c_char, *const c_char, *const c_char),
    /// As in version 6.
    pub get_frame_timings: unsafe extern "system" fn(This, *mut c_void, u32) -> u32,
}

const _: () = assert!(size_of::<ServerDriverHost005Vtable>() == 10 * 8);

/// `IVRProperties_001`
#[repr(C)]
pub struct PropertiesVtable {
    /// Read several properties of one container.
    pub read_property_batch: unsafe extern "system" fn(This, u64, *mut PropertyRead, u32) -> i32,
    /// Change several properties of one container.
    pub write_property_batch: unsafe extern "system" fn(This, u64, *mut PropertyWrite, u32) -> i32,
    /// The name of an error.
    pub get_prop_error_name_from_enum: unsafe extern "system" fn(This, i32) -> *const c_char,
    /// The container of a device.
    pub tracked_device_to_property_container: unsafe extern "system" fn(This, u32) -> u64,
}

const _: () = assert!(size_of::<PropertiesVtable>() == 4 * 8);

/// `IVRSettings_003`.  Errors go to the last argument, which may be null.
#[repr(C)]
pub struct Settings003Vtable {
    /// The name of an error.
    pub get_settings_error_name_from_enum: unsafe extern "system" fn(This, i32) -> *const c_char,
    /// Section, key, value.
    pub set_bool: unsafe extern "system" fn(This, *const c_char, *const c_char, u8, *mut i32),
    /// Section, key, value.
    pub set_int32: unsafe extern "system" fn(This, *const c_char, *const c_char, i32, *mut i32),
    /// Section, key, value.
    pub set_float: unsafe extern "system" fn(This, *const c_char, *const c_char, f32, *mut i32),
    /// Section, key, value.
    pub set_string: unsafe extern "system" fn(This, *const c_char, *const c_char, *const c_char, *mut i32),
    /// Section, key.
    pub get_bool: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32) -> bool,
    /// Section, key.
    pub get_int32: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32) -> i32,
    /// Section, key.
    pub get_float: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32) -> f32,
    /// Section, key, buffer, its size.
    pub get_string: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut c_char, u32, *mut i32),
    /// Forget everything in a section.
    pub remove_section: unsafe extern "system" fn(This, *const c_char, *mut i32),
    /// Forget one setting.
    pub remove_key_in_section: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32),
}

const _: () = assert!(size_of::<Settings003Vtable>() == 11 * 8);

/// `IVRSettings_002`: the same with `Sync` as its second function.  No
/// header here has it; see [`ServerDriverHost005Vtable`].
#[repr(C)]
pub struct Settings002Vtable {
    /// As in version 3.
    pub get_settings_error_name_from_enum: unsafe extern "system" fn(This, i32) -> *const c_char,
    /// Write the settings to disk.
    pub sync: unsafe extern "system" fn(This, u8, *mut i32) -> bool,
    /// As in version 3.
    pub set_bool: unsafe extern "system" fn(This, *const c_char, *const c_char, u8, *mut i32),
    /// As in version 3.
    pub set_int32: unsafe extern "system" fn(This, *const c_char, *const c_char, i32, *mut i32),
    /// As in version 3.
    pub set_float: unsafe extern "system" fn(This, *const c_char, *const c_char, f32, *mut i32),
    /// As in version 3.
    pub set_string: unsafe extern "system" fn(This, *const c_char, *const c_char, *const c_char, *mut i32),
    /// As in version 3.
    pub get_bool: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32) -> bool,
    /// As in version 3.
    pub get_int32: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32) -> i32,
    /// As in version 3.
    pub get_float: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32) -> f32,
    /// As in version 3.
    pub get_string: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut c_char, u32, *mut i32),
    /// As in version 3.
    pub remove_section: unsafe extern "system" fn(This, *const c_char, *mut i32),
    /// As in version 3.
    pub remove_key_in_section: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut i32),
}

const _: () = assert!(size_of::<Settings002Vtable>() == 12 * 8);

/// `IVRDriverInput_003`: buttons, axes, vibration motors and hands.  All
/// functions return an `EVRInputError`; the last argument of the ones that
/// create something gets its handle.
#[repr(C)]
pub struct DriverInput003Vtable {
    /// Container, name.
    pub create_boolean_component: unsafe extern "system" fn(This, u64, *const c_char, *mut u64) -> i32,
    /// Component, value, when it was true in seconds from now.
    pub update_boolean_component: unsafe extern "system" fn(This, u64, u8, f64) -> i32,
    /// Container, name, handle, `EVRScalarType`, `EVRScalarUnits`.
    pub create_scalar_component: unsafe extern "system" fn(This, u64, *const c_char, *mut u64, i32, i32) -> i32,
    /// Component, value, when it was true.
    pub update_scalar_component: unsafe extern "system" fn(This, u64, f32, f64) -> i32,
    /// Container, name.
    pub create_haptic_component: unsafe extern "system" fn(This, u64, *const c_char, *mut u64) -> i32,
    /// Container, name, skeleton, base pose, tracking level, grip limit and
    /// its number of bones.
    pub create_skeleton_component: unsafe extern "system" fn(
        This,
        u64,
        *const c_char,
        *const c_char,
        *const c_char,
        i32,
        *const BoneTransform,
        u32,
        *mut u64,
    ) -> i32,
    /// Component, `EVRSkeletalMotionRange`, bones and their number.
    pub update_skeleton_component: unsafe extern "system" fn(This, u64, i32, *const BoneTransform, u32) -> i32,
}

const _: () = assert!(size_of::<DriverInput003Vtable>() == 7 * 8);

/// `IVRDriverInput_004` and `_005`, which differ only in the size of the
/// eye tracking data (see [`super::types::EyeGaze`]).
#[repr(C)]
pub struct DriverInput004Vtable {
    /// What version 3 had.
    pub base: DriverInput003Vtable,
    /// Container, name.
    pub create_pose_component: unsafe extern "system" fn(This, u64, *const c_char, *mut u64) -> i32,
    /// Component, offset from the device, when it was true.
    pub update_pose_component: unsafe extern "system" fn(This, u64, *const Matrix34, f64) -> i32,
    /// Container, name.
    pub create_eye_tracking_component: unsafe extern "system" fn(This, u64, *const c_char, *mut u64) -> i32,
    /// Component, data, when it was true.
    pub update_eye_tracking_component: unsafe extern "system" fn(This, u64, *const c_void, f64) -> i32,
}

const _: () = assert!(size_of::<DriverInput004Vtable>() == 11 * 8);

/// `IVRDriverLog_001`
#[repr(C)]
pub struct DriverLogVtable {
    /// A line for the log.
    pub log: unsafe extern "system" fn(This, *const c_char),
}

const _: () = assert!(size_of::<DriverLogVtable>() == 8);

/// `IVRDriverManager_001`
#[repr(C)]
pub struct DriverManagerVtable {
    /// How many drivers are installed.
    pub get_driver_count: unsafe extern "system" fn(This) -> u32,
    /// The name of one.  Returns the room it takes.
    pub get_driver_name: unsafe extern "system" fn(This, u32, *mut c_char, u32) -> u32,
    /// The handle of the one with this name, or 0.
    pub get_driver_handle: unsafe extern "system" fn(This, *const c_char) -> u64,
    /// Whether one is turned on.
    pub is_enabled: unsafe extern "system" fn(This, u32) -> bool,
}

const _: () = assert!(size_of::<DriverManagerVtable>() == 4 * 8);

/// `IVRResources_001`
#[repr(C)]
pub struct ResourcesVtable {
    /// What is in a file.  Returns the room it takes.
    pub load_shared_resource: unsafe extern "system" fn(This, *const c_char, *mut c_char, u32) -> u32,
    /// Where a file is: name, folder for its kind.  Returns the room the
    /// path takes.
    pub get_resource_full_path: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut c_char, u32) -> u32,
}

const _: () = assert!(size_of::<ResourcesVtable>() == 2 * 8);

/// `IVRRenderModels_006`, from the C header of version 2.15.6.  Meant for
/// programs; SteamVR hands it to drivers too, and the `lighthouse` driver
/// uses it without asking whether it got it.
#[repr(C)]
pub struct RenderModelsVtable {
    /// Name, where to put the model.  Returns an `EVRRenderModelError`.
    pub load_render_model_async: unsafe extern "system" fn(This, *const c_char, *mut *mut c_void) -> i32,
    pub free_render_model: unsafe extern "system" fn(This, *mut c_void),
    /// Texture id, where to put it.
    pub load_texture_async: unsafe extern "system" fn(This, i32, *mut *mut c_void) -> i32,
    pub free_texture: unsafe extern "system" fn(This, *mut c_void),
    /// Texture id, D3D11 device, where to put the texture.
    pub load_texture_d3d11_async: unsafe extern "system" fn(This, i32, *mut c_void, *mut *mut c_void) -> i32,
    /// Texture id, the texture to fill.
    pub load_into_texture_d3d11_async: unsafe extern "system" fn(This, i32, *mut c_void) -> i32,
    pub free_texture_d3d11: unsafe extern "system" fn(This, *mut c_void),
    /// Index, buffer, its size.  Returns the room the name takes.
    pub get_render_model_name: unsafe extern "system" fn(This, u32, *mut c_char, u32) -> u32,
    pub get_render_model_count: unsafe extern "system" fn(This) -> u32,
    /// Model.
    pub get_component_count: unsafe extern "system" fn(This, *const c_char) -> u32,
    /// Model, index, buffer, its size.
    pub get_component_name: unsafe extern "system" fn(This, *const c_char, u32, *mut c_char, u32) -> u32,
    /// Model, component.
    pub get_component_button_mask: unsafe extern "system" fn(This, *const c_char, *const c_char) -> u64,
    /// Model, component, buffer, its size.
    pub get_component_render_model_name: unsafe extern "system" fn(This, *const c_char, *const c_char, *mut c_char, u32) -> u32,
    /// Model, component, device path handle, mode, where to put the state.
    pub get_component_state_for_device_path:
        unsafe extern "system" fn(This, *const c_char, *const c_char, u64, *const c_void, *mut c_void) -> bool,
    /// Model, component, controller state, mode, where to put the state.
    pub get_component_state: unsafe extern "system" fn(This, *const c_char, *const c_char, *const c_void, *const c_void, *mut c_void) -> bool,
    /// Model, component.
    pub render_model_has_component: unsafe extern "system" fn(This, *const c_char, *const c_char) -> bool,
    /// Model, buffer, its size, where to put the error.
    pub get_render_model_thumbnail_url: unsafe extern "system" fn(This, *const c_char, *mut c_char, u32, *mut i32) -> u32,
    /// Model, buffer, its size, where to put the error.
    pub get_render_model_original_path: unsafe extern "system" fn(This, *const c_char, *mut c_char, u32, *mut i32) -> u32,
    /// Error.  Returns a name that stays.
    pub get_render_model_error_name_from_enum: unsafe extern "system" fn(This, i32) -> *const c_char,
}

const _: () = assert!(size_of::<RenderModelsVtable>() == 19 * 8);

/// `IVRPaths_002`, from the C header of version 2.15.6: values filed under a
/// name.  All functions return an `ETrackedPropertyError`.
#[repr(C)]
pub struct PathsVtable {
    /// Read several values that belong to one root.
    pub read_path_batch: unsafe extern "system" fn(This, u64, *mut PathRead, u32) -> i32,
    /// Change several values that belong to one root.
    pub write_path_batch: unsafe extern "system" fn(This, u64, *mut PathWrite, u32) -> i32,
    /// The handle for a path.
    pub string_to_handle: unsafe extern "system" fn(This, *mut u64, *const c_char) -> i32,
    /// The path of a handle: buffer, its size, the room the path takes.
    pub handle_to_string: unsafe extern "system" fn(This, u64, *mut c_char, u32, *mut u32) -> i32,
}

const _: () = assert!(size_of::<PathsVtable>() == 4 * 8);

/// `IVRBlockQueue_005`, from the C header of version 2.15.6: streams of
/// blocks for other programs.  All functions return an `EBlockQueueError`.
#[repr(C)]
pub struct BlockQueueVtable {
    /// Handle, path, size of a block's data and header, blocks, flags.
    pub create: unsafe extern "system" fn(This, *mut u64, *const c_char, u32, u32, u32, u32) -> i32,
    /// Handle, path.
    pub connect: unsafe extern "system" fn(This, *mut u64, *const c_char) -> i32,
    /// Queue.
    pub destroy: unsafe extern "system" fn(This, u64) -> i32,
    /// Queue, block, where it is.
    pub acquire_write_only_block: unsafe extern "system" fn(This, u64, *mut u64, *mut *mut c_void) -> i32,
    /// Queue, block.
    pub release_write_only_block: unsafe extern "system" fn(This, u64, u64) -> i32,
    /// Queue, block, where it is, which one, milliseconds to wait.
    pub wait_and_acquire_read_only_block: unsafe extern "system" fn(This, u64, *mut u64, *mut *mut c_void, i32, u32) -> i32,
    /// Queue, block, where it is, which one.
    pub acquire_read_only_block: unsafe extern "system" fn(This, u64, *mut u64, *mut *mut c_void, i32) -> i32,
    /// Queue, block.
    pub release_read_only_block: unsafe extern "system" fn(This, u64, u64) -> i32,
    /// Queue, whether somebody reads it.
    pub queue_has_reader: unsafe extern "system" fn(This, u64, *mut bool) -> i32,
}

const _: () = assert!(size_of::<BlockQueueVtable>() == 9 * 8);
