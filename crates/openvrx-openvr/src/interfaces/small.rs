//! Interfaces with a handful of methods that few programs use.

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};

use openvrx_core::display::{Eye, PixelRect};
use openvrx_ipc::session::{AppRequest, AppResponse, InstalledDriver};

use super::system::{self, property_error};
use crate::abi::{error_codes, method, In, Method, Name, Out, Text};
use crate::adapters;
use crate::names;
use crate::program::Program;
use crate::types::DEVICE_COUNT;

/// `IVRExtendedDisplay`: where the headset is on the desktop.
pub const EXTENDED_DISPLAY: &[Method] = &[
    method("GetWindowBounds", get_window_bounds),
    method("GetEyeOutputViewport", get_eye_output_viewport),
    method("GetDXGIOutputInfo", get_dxgi_output_info),
];

/// `IVRHeadsetView`: what programs do to the picture in SteamVR's "VR View",
/// which they get through `IVROverlayView`.  There is no such picture here
/// (the window of that name belongs to the control panel), so it has no size,
/// whatever a program wants.
pub const HEADSET_VIEW: &[Method] = &[
    method("SetHeadsetViewSize", set_headset_view_size),
    method("GetHeadsetViewSize", get_headset_view_size),
    method("SetHeadsetViewMode", set_headset_view_mode),
    method("GetHeadsetViewMode", get_headset_view_mode),
    method("SetHeadsetViewCropped", set_headset_view_cropped),
    method("GetHeadsetViewCropped", get_headset_view_cropped),
    method("GetHeadsetViewAspectRatio", get_headset_view_aspect_ratio),
    method("SetHeadsetViewBlendRange", set_headset_view_blend_range),
    method("GetHeadsetViewBlendRange", get_headset_view_blend_range),
];

/// `IVRResources`: files of the runtime and its drivers.
pub const RESOURCES: &[Method] =
    &[method("LoadSharedResource", load_shared_resource), method("GetResourceFullPath", get_resource_full_path)];

/// `IVRDriverManager`: which drivers there are.
pub const DRIVER_MANAGER: &[Method] = &[
    method("GetDriverCount", get_driver_count),
    method("GetDriverName", get_driver_name),
    method("GetDriverHandle", get_driver_handle),
    method("IsEnabled", is_enabled),
];

/// `IVRDebug`: notes in recordings of the performance, and talking to
/// drivers.
pub const DEBUG: &[Method] = &[
    method("EmitVrProfilerEvent", emit_vr_profiler_event),
    method("BeginVrProfilerEvent", begin_vr_profiler_event),
    method("FinishVrProfilerEvent", finish_vr_profiler_event),
    method("DriverDebugRequest", system::driver_debug_request),
];

/// `IVRProperties`: several properties of a device at once.
pub const PROPERTIES: &[Method] = &[
    method("ReadPropertyBatch", read_property_batch),
    method("WritePropertyBatch", write_property_batch),
    method("GetPropErrorNameFromEnum", system::get_prop_error_name_from_enum),
    method("TrackedDeviceToPropertyContainer", tracked_device_to_property_container),
];

/// `IVRTrackedCamera`: the cameras of a headset.  OpenVRX can't show what
/// they see, so no headset has one.
pub const TRACKED_CAMERA: &[Method] = &[
    method("GetCameraErrorNameFromEnum", get_camera_error_name_from_enum),
    method("HasCamera", has_camera),
    method("GetCameraFrameSize", no_camera),
    method("GetCameraIntrinsics", no_camera),
    method("GetCameraProjection", no_camera),
    method("AcquireVideoStreamingService", no_camera),
    method("ReleaseVideoStreamingService", no_camera),
    method("GetVideoStreamFrameBuffer", no_camera),
    method("GetVideoStreamTextureSize", no_camera),
    method("GetVideoStreamTextureD3D11", no_camera),
    method("GetVideoStreamTextureGL", no_camera),
    method("ReleaseVideoStreamTextureGL", no_camera),
    method("SetCameraTrackingSpace", set_camera_tracking_space),
    method("GetCameraTrackingSpace", get_camera_tracking_space),
];

/// `IVRSpatialAnchors`: places that a tracking system keeps in mind.  None
/// that OpenVRX knows does.
pub const SPATIAL_ANCHORS: &[Method] = &[
    method("CreateSpatialAnchorFromDescriptor", no_anchor),
    method("CreateSpatialAnchorFromPose", no_anchor),
    method("GetSpatialAnchorPose", no_anchor),
    method("GetSpatialAnchorDescriptor", no_anchor),
];

/// What has to be remembered.
#[derive(Debug)]
pub struct State {
    camera_space: AtomicI32,
}

impl Default for State {
    fn default() -> Self {
        // The tracking system's own, as OpenVR's header says.
        Self { camera_space: AtomicI32::new(2) }
    }
}

// --------------------------------------------------------- The headset's display

fn write_rect(rect: PixelRect, [x, y, width, height]: [Out<u32>; 4]) {
    // The coordinates of the first two are signed; their bits are the same.
    x.write(rect.x as u32);
    y.write(rect.y as u32);
    width.write(rect.width);
    height.write(rect.height);
}

fn get_window_bounds(program: &Program, x: Out<u32>, y: Out<u32>, width: Out<u32>, height: Out<u32>) {
    let window = program.display().map(|display| display.geometry.window);
    write_rect(window.unwrap_or_default(), [x, y, width, height]);
}

fn get_eye_output_viewport(program: &Program, eye: i32, x: Out<u32>, y: Out<u32>, width: Out<u32>, height: Out<u32>) {
    let eye = if eye == 1 { Eye::Right } else { Eye::Left };
    let viewport = program.display().map(|display| display.geometry.eyes[eye.index()].viewport);
    write_rect(viewport.unwrap_or_default(), [x, y, width, height]);
}

/// The graphics card, and which of its outputs the headset is.  That one is
/// -1 unless the headset is a part of the desktop, which few are.
fn get_dxgi_output_info(program: &Program, adapter: Out<i32>, output: Out<i32>) {
    let display = program.display();
    let window = display.as_ref().filter(|display| display.geometry.on_desktop).map(|display| display.geometry.window);
    let luid = display.as_ref().and_then(|display| display.adapter_luid);
    adapter.write(luid.and_then(adapters::dxgi_index).unwrap_or(0));
    output.write(luid.zip(window).and_then(|(luid, window)| adapters::dxgi_output(luid, window)).unwrap_or(-1));
}

// ------------------------------------------------------------------ The VR View

fn set_headset_view_size(_: &Program, width: u32, height: u32) {
    tracing::debug!(width, height, "the program wants a picture of the headset's view, which OpenVRX doesn't have");
}

fn get_headset_view_size(_: &Program, width: Out<u32>, height: Out<u32>) {
    width.write(0);
    height.write(0);
}

fn set_headset_view_mode(_: &Program, _mode: i32) {}

fn get_headset_view_mode(_: &Program) -> i32 {
    const BOTH: i32 = 2;
    BOTH
}

fn set_headset_view_cropped(_: &Program, _cropped: bool) {}

fn get_headset_view_cropped(_: &Program) -> bool {
    false
}

/// Of both eyes next to each other.
fn get_headset_view_aspect_ratio(program: &Program) -> f32 {
    let viewport = program.display().map(|display| display.geometry.eyes[0].viewport).filter(|viewport| viewport.height > 0);
    viewport.map_or(0.0, |viewport| 2.0 * viewport.width as f32 / viewport.height as f32)
}

fn set_headset_view_blend_range(_: &Program, _start: f32, _end: f32) {}

fn get_headset_view_blend_range(_: &Program, start: Out<f32>, end: Out<f32>) {
    start.write(0.5);
    end.write(0.5);
}

// --------------------------------------------------------------------- Drivers

fn drivers(program: &Program) -> Vec<InstalledDriver> {
    match program.link().app(AppRequest::GetDrivers) {
        Ok(AppResponse::Drivers { drivers }) => drivers,
        other => {
            tracing::warn!(?other, "the runtime doesn't list the drivers");
            Vec::new()
        }
    }
}

fn get_driver_count(program: &Program) -> u32 {
    drivers(program).len() as u32
}

fn get_driver_name(program: &Program, index: u32, out: Out<c_char>, room: u32) -> u32 {
    match drivers(program).get(index as usize) {
        Some(driver) => out.write_text(&driver.name, room),
        None => {
            out.write_text("", room);
            0
        }
    }
}

/// What to read a driver's own properties with, which OpenVRX doesn't keep.
fn get_driver_handle(_: &Program, _name: Text) -> u64 {
    0
}

fn is_enabled(program: &Program, index: u32) -> bool {
    drivers(program).get(index as usize).is_some_and(|driver| driver.enabled)
}

/// The file a name like `{htc}/icons/headset_status_ready.png` stands for.
/// Names without a driver are files of the runtime, of which OpenVRX has
/// none.
fn resource(drivers: &[InstalledDriver], name: &str) -> Option<PathBuf> {
    let (driver, file) = name.strip_prefix('{')?.split_once('}')?;
    let driver = drivers.iter().find(|known| known.name.eq_ignore_ascii_case(driver))?;
    let file = file.trim_start_matches(['/', '\\']).replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR);
    // A file of this driver, and no other one.
    let stays = Path::new(&file).components().all(|part| matches!(part, std::path::Component::Normal(_)));
    stays.then(|| Path::new(&driver.folder).join("resources").join(file))
}

fn get_resource_full_path(program: &Program, name: Text, _folder: Text, out: Out<c_char>, room: u32) -> u32 {
    let name = name.or_empty();
    match resource(&drivers(program), name) {
        Some(path) => out.write_text(&path.to_string_lossy(), room),
        // What SteamVR does with drivers it doesn't know.
        None if name.starts_with('{') => out.write_text(name, room),
        None => {
            out.write_text("", room);
            0
        }
    }
}

/// The content of such a file; its size when the buffer is too small.
fn load_shared_resource(program: &Program, name: Text, out: Out<u8>, room: u32) -> u32 {
    let name = name.or_empty();
    let Some(path) = resource(&drivers(program), name) else {
        tracing::debug!(name, "there is no such file");
        return 0;
    };
    let content = match std::fs::read(&path) {
        Ok(content) => content,
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "the file can't be read");
            return 0;
        }
    };
    let size = u32::try_from(content.len()).unwrap_or(u32::MAX);
    if out.is_wanted() && size <= room {
        out.write_all(content, room as usize);
    }
    size
}

// ------------------------------------------------------------------- Profiling

error_codes! {
    /// `EVRDebugError`.
    pub struct DebugError, failed = BAD_PARAMETER {
        /// It worked.
        SUCCESS = 0,
        /// The program passed nonsense.
        BAD_PARAMETER = 1,
    }
}

/// Notes in a recording of the performance.  They are in the log of the
/// program, when it is detailed enough.
fn emit_vr_profiler_event(_: &Program, message: Text) -> DebugError {
    tracing::trace!(message = message.or_empty(), "the program notes");
    DebugError::SUCCESS
}

fn begin_vr_profiler_event(_: &Program, handle: Out<u64>) -> DebugError {
    if !handle.is_wanted() {
        return DebugError::BAD_PARAMETER;
    }
    handle.write(openvrx_core::time::shared_now_ns());
    DebugError::SUCCESS
}

fn finish_vr_profiler_event(_: &Program, handle: u64, message: Text) -> DebugError {
    let took_ns = openvrx_core::time::shared_now_ns().saturating_sub(handle);
    tracing::trace!(took_ns, message = message.or_empty(), "the program notes");
    DebugError::SUCCESS
}

// --------------------------------------------------------------- Many properties

/// What stands for a device where a container of properties is meant.
const CONTAINERS: u64 = 1 << 32;

/// `PropertyRead_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct PropertyRead {
    id: i32,
    buffer: *mut c_void,
    room: u32,
    tag: u32,
    needed: u32,
    error: i32,
}

const _: () = assert!(size_of::<PropertyRead>() == 32);

fn tracked_device_to_property_container(program: &Program, device: u32) -> u64 {
    if device < DEVICE_COUNT && program.class(device) != 0 { CONTAINERS + u64::from(device) } else { 0 }
}

fn read_property_batch(program: &Program, container: u64, batch: *mut PropertyRead, count: u32) -> i32 {
    let device = container.checked_sub(CONTAINERS).and_then(|device| u32::try_from(device).ok()).filter(|device| *device < DEVICE_COUNT);
    let Some(device) = device else { return property_error::INVALID_CONTAINER };
    if batch.is_null() {
        return property_error::INVALID_OPERATION;
    }
    let mut first_error = property_error::NONE;
    for index in 0..count as usize {
        // SAFETY: the program passes as many.
        let entry = unsafe { batch.add(index) };
        // SAFETY: as above.
        let mut read = unsafe { entry.read_unaligned() };
        read.error = match system::property(program, device, read.id as u32) {
            Err(code) => code,
            Ok(value) => {
                let data = value.data;
                read.tag = value.tag;
                read.needed = data.len() as u32;
                if read.buffer.is_null() || data.len() > read.room as usize {
                    property_error::BUFFER_TOO_SMALL
                } else {
                    // SAFETY: the buffer has room for it, as the program says.
                    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), read.buffer.cast(), data.len()) };
                    property_error::NONE
                }
            }
        };
        // SAFETY: as above.
        unsafe { entry.write_unaligned(read) };
        if first_error == property_error::NONE {
            first_error = read.error;
        }
    }
    first_error
}

/// Properties are the drivers'.
fn write_property_batch(_: &Program, container: u64, _batch: In<u8>, count: u32) -> i32 {
    tracing::debug!(container, count, "the program wants to change properties, which only drivers may");
    property_error::PERMISSION_DENIED
}

// ------------------------------------------------------------------ Not there

fn get_camera_error_name_from_enum(_: &Program, error: i32) -> Name {
    names::of("EVRTrackedCameraError", error)
}

fn has_camera(_: &Program, _device: u32, has: Out<bool>) -> i32 {
    has.write(false);
    0
}

/// `VRTrackedCameraError_NotSupportedForThisDevice`, whatever the arguments
/// are.
fn no_camera(_: &Program) -> i32 {
    105
}

fn set_camera_tracking_space(program: &Program, space: i32) {
    program.states.small.camera_space.store(space, Ordering::Relaxed);
}

fn get_camera_tracking_space(program: &Program) -> i32 {
    program.states.small.camera_space.load(Ordering::Relaxed)
}

/// `VRSpatialAnchorError_Internal`, whatever the arguments are.
fn no_anchor(_: &Program) -> i32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_files_stay_in_their_driver() {
        let folder = if cfg!(windows) { r"C:\VR\drivers\htc" } else { "/VR/drivers/htc" };
        let drivers = [InstalledDriver { name: "htc".into(), folder: folder.into(), enabled: true }];
        let path = |name| resource(&drivers, name).map(|path| path.to_string_lossy().into_owned());
        let there = if cfg!(windows) { r"C:\VR\drivers\htc\resources\icons\ready.png" } else { "/VR/drivers/htc/resources/icons/ready.png" };
        assert_eq!(path("{htc}/icons/ready.png").as_deref(), Some(there));
        assert_eq!(path("{HTC}icons/ready.png").as_deref(), Some(there));
        assert_eq!(path(r"{htc}\icons\ready.png").as_deref(), Some(there));
        for wrong in ["{vive}/icons/ready.png", "{htc}/../../secret.txt", r"{htc}\..\..\secret.txt", "{htc", "icons/ready.png", ""] {
            assert_eq!(path(wrong), None, "{wrong}");
        }
        // Elsewhere that is a folder with a strange name.
        assert_eq!(path(r"{htc}\C:\secret.txt").is_none(), cfg!(windows));
    }
}
