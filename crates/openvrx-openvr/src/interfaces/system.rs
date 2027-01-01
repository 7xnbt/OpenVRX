//! `IVRSystem`: the headset's views, poses, devices and events.

use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use openvrx_client::space::Space;
use openvrx_client::views::ViewSetup;
use openvrx_core::components::HapticEvent;
use openvrx_core::display::Eye;
use openvrx_core::properties::{id as prop, tag, PropertyValue};
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::session::{AppRequest, AppResponse, DisplayDetail};
use openvrx_ipc::shared::{SessionState, DEVICE_CONNECTED, RUNTIME_DASHBOARD_OPEN};

use crate::abi::{method, method_returning_struct, In, Method, Name, Out, StructAnswer, Text};
use crate::events::Happened;
use crate::interfaces::input;
use crate::program::{lock, ApplicationType, Program};
use crate::types::{
    attached, class, layouts, role, texture_kind, ControllerState, Event, Matrix34, Matrix44, TrackedPose, Vector2, Vector3, DEVICE_COUNT,
    NO_DEVICE,
};
use crate::{adapters, handles, names};

/// The methods.
pub const METHODS: &[Method] = &[
    // What to draw.
    method("GetRecommendedRenderTargetSize", get_recommended_render_target_size),
    method_returning_struct("GetProjectionMatrix", get_projection_matrix),
    method("GetProjectionRaw", get_projection_raw),
    method_returning_struct("GetEyeToHeadTransform", get_eye_to_head_transform),
    method_returning_struct("ComputeDistortion", compute_distortion_until_13).until(13),
    method("ComputeDistortion", compute_distortion),
    method("ComputeDistortionSet", compute_distortion_set),
    method_returning_struct("GetHiddenAreaMesh", get_hidden_area_mesh_until_13).until(13),
    method_returning_struct("GetHiddenAreaMesh", get_hidden_area_mesh),
    method("GetEyeTrackedFoveationCenter", get_eye_tracked_foveation_center),
    method("GetEyeTrackedFoveationCenterForProjection", get_eye_tracked_foveation_center_for_projection),
    // The display.
    method("GetTimeSinceLastVsync", get_time_since_last_vsync),
    method("GetD3D9AdapterIndex", get_d3d9_adapter_index),
    method("GetDXGIOutputInfo", get_dxgi_output_info),
    method("GetOutputDevice", get_output_device),
    method("IsDisplayOnDesktop", is_display_on_desktop),
    method("SetDisplayVisibility", set_display_visibility),
    // Poses.
    method("GetDeviceToAbsoluteTrackingPose", get_device_to_absolute_tracking_pose),
    method("ResetSeatedZeroPose", reset_seated_zero_pose),
    method_returning_struct("GetSeatedZeroPoseToStandingAbsoluteTrackingPose", get_seated_zero_pose_to_standing),
    method_returning_struct("GetRawZeroPoseToStandingAbsoluteTrackingPose", get_raw_zero_pose_to_standing),
    method("ApplyTransform", apply_transform),
    // Devices.
    method("GetSortedTrackedDeviceIndicesOfClass", get_sorted_tracked_device_indices_of_class),
    method("GetTrackedDeviceActivityLevel", get_tracked_device_activity_level),
    method("GetTrackedDeviceIndexForControllerRole", get_tracked_device_index_for_controller_role),
    method("GetControllerRoleForTrackedDeviceIndex", get_controller_role_for_tracked_device_index),
    method("GetTrackedDeviceClass", get_tracked_device_class),
    method("IsTrackedDeviceConnected", is_tracked_device_connected),
    method("GetBoolTrackedDeviceProperty", get_bool_tracked_device_property),
    method("GetFloatTrackedDeviceProperty", get_float_tracked_device_property),
    method("GetInt32TrackedDeviceProperty", get_int32_tracked_device_property),
    method("GetUint64TrackedDeviceProperty", get_uint64_tracked_device_property),
    method_returning_struct("GetMatrix34TrackedDeviceProperty", get_matrix34_tracked_device_property),
    method("GetArrayTrackedDeviceProperty", get_array_tracked_device_property),
    method("GetStringTrackedDeviceProperty", get_string_tracked_device_property),
    method("GetPropErrorNameFromEnum", get_prop_error_name_from_enum),
    method("DriverDebugRequest", driver_debug_request),
    method("PerformFirmwareUpdate", perform_firmware_update),
    // Events.
    method("PollNextEvent", poll_next_event_until_10).until(10),
    method("PollNextEvent", poll_next_event),
    method("PollNextEventWithPose", poll_next_event_with_pose_until_10).until(10),
    method("PollNextEventWithPose", poll_next_event_with_pose),
    method("PollNextEventWithPoseAndOverlays", poll_next_event_with_pose_and_overlays),
    method("GetEventTypeNameFromEnum", get_event_type_name_from_enum),
    // Controllers, the old way.
    method("GetControllerState", get_controller_state_until_12).until(12),
    method("GetControllerState", get_controller_state),
    method("GetControllerStateWithPose", get_controller_state_with_pose_until_12).until(12),
    method("GetControllerStateWithPose", get_controller_state_with_pose),
    method("TriggerHapticPulse", trigger_haptic_pulse),
    method("GetButtonIdNameFromEnum", get_button_id_name_from_enum),
    method("GetControllerAxisTypeNameFromEnum", get_controller_axis_type_name_from_enum),
    // Who has the user's attention.
    method("CaptureInputFocus", capture_input_focus),
    method("ReleaseInputFocus", release_input_focus),
    method("IsInputFocusCapturedByAnotherProcess", is_input_focus_captured_by_another_process),
    method("IsInputAvailable", is_input_available),
    method("IsSteamVRDrawingControllers", is_steamvr_drawing_controllers),
    method("ShouldApplicationPause", should_application_pause),
    method("ShouldApplicationReduceRenderingWork", should_application_reduce_rendering_work),
    // The program and the runtime.
    method("AcknowledgeQuit_Exiting", acknowledge_quit_exiting),
    method("AcknowledgeQuit_UserPrompt", acknowledge_quit_user_prompt),
    method("GetAppContainerFilePaths", get_app_container_file_paths),
    method("GetRuntimeVersion", get_runtime_version),
    method("SetSDKVersion", set_sdk_version),
];

/// What has to be remembered.
#[derive(Default)]
pub struct State {
    /// Meshes programs have the addresses of.
    meshes: Mutex<Vec<Mesh>>,
    /// The graphics card with this LUID has this number in DXGI's list.
    adapter: Mutex<Option<(u64, i32)>>,
}

/// `ETrackedPropertyError`.
pub(super) mod property_error {
    pub const NONE: i32 = 0;
    pub const WRONG_TYPE: i32 = 1;
    pub const BUFFER_TOO_SMALL: i32 = 3;
    pub const UNKNOWN_PROPERTY: i32 = 4;
    pub const INVALID_DEVICE: i32 = 5;
    pub const PERMISSION_DENIED: i32 = 10;
    pub const INVALID_OPERATION: i32 = 11;
    pub const INVALID_CONTAINER: i32 = 15;
}

// --------------------------------------------------------------- What to draw

fn eye(raw: i32) -> Option<Eye> {
    match raw {
        0 => Some(Eye::Left),
        1 => Some(Eye::Right),
        _ => None,
    }
}

/// The views, with one of the eyes.
fn view(program: &Program, raw_eye: i32) -> Option<(ViewSetup, Eye)> {
    Some((program.views()?, eye(raw_eye)?))
}

fn get_recommended_render_target_size(program: &Program, width: Out<u32>, height: Out<u32>) {
    let size = program.views().map_or([0; 2], |views| views.render_size);
    width.write(size[0]);
    height.write(size[1]);
}

fn get_projection_matrix(program: &Program, eye: i32, near: f32, far: f32) -> Matrix44 {
    self::eye(eye).and_then(|eye| program.tell_view(eye)).map_or(Matrix44::failed(), |fov| fov.projection(near, far).into())
}

fn get_projection_raw(program: &Program, eye: i32, left: Out<f32>, right: Out<f32>, top: Out<f32>, bottom: Out<f32>) {
    let edges = self::eye(eye).and_then(|eye| program.tell_view(eye)).map_or([0.0; 4], |fov| fov.to_openvr_raw());
    for (out, value) in [left, right, top, bottom].into_iter().zip(edges) {
        out.write(value);
    }
}

fn get_eye_to_head_transform(program: &Program, eye: i32) -> Matrix34 {
    view(program, eye).map_or(Matrix34::IDENTITY, |(views, eye)| views.eye_to_head_seen(eye).into())
}

/// Where the light of each colour comes from (`DistortionCoordinates_t`), as
/// places in the drawn image, 0..1 from its upper left corner.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Distortion {
    red: Vector2,
    green: Vector2,
    blue: Vector2,
}

impl StructAnswer for Distortion {
    fn failed() -> Self {
        Self::default()
    }
}

/// Corners of triangles (`HiddenAreaMesh_t`), 0..1 from the **lower** left
/// corner of the image.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaMesh {
    vertices: *const Vector2,
    count: u32,
}

impl StructAnswer for AreaMesh {
    fn failed() -> Self {
        Self { vertices: std::ptr::null(), count: 0 }
    }
}

layouts! { Distortion = 24, AreaMesh = 16 }

fn distortion(program: &Program, raw_eye: i32, place: [f32; 2]) -> Option<Distortion> {
    let (views, eye) = view(program, raw_eye)?;
    let display = program.display()?;
    let point = display.geometry.eyes[eye.index()].distortion.at(place);
    let drawn = |place: [f32; 2]| Vector2(views.lens_point(&display.geometry, eye, place));
    Some(Distortion { red: drawn(point.red), green: drawn(point.green), blue: drawn(point.blue) })
}

fn compute_distortion(program: &Program, eye: i32, u: f32, v: f32, out: Out<Distortion>) -> bool {
    let distortion = distortion(program, eye, [u, v]);
    out.write(distortion.unwrap_or_default());
    distortion.is_some()
}

fn compute_distortion_until_13(program: &Program, eye: i32, u: f32, v: f32) -> Distortion {
    distortion(program, eye, [u, v]).unwrap_or_default()
}

/// The same for many places and one colour.
fn compute_distortion_set(
    program: &Program,
    eye: i32,
    channel: u32,
    as_ndc: bool,
    count: u32,
    places: In<Vector2>,
    out: Out<Vector2>,
) -> bool {
    if places.address().is_null() || !out.is_wanted() {
        return false;
    }
    let distorted = places.read_all(count as usize).into_iter().map(|place| {
        let all = distortion(program, eye, place.0)?;
        let Vector2([u, v]) = *[all.red, all.green, all.blue].get(channel as usize)?;
        Some(Vector2(if as_ndc { [2.0 * u - 1.0, 1.0 - 2.0 * v] } else { [u, v] }))
    });
    match distorted.collect::<Option<Vec<_>>>() {
        Some(distorted) => {
            out.write_all(distorted, count as usize);
            true
        }
        None => false,
    }
}

/// `EHiddenAreaMeshType`.
mod area {
    /// What can't be seen, as triangles.
    pub const HIDDEN: i32 = 0;
    /// What can be seen, as triangles.
    pub const VISIBLE: i32 = 1;
    /// The edge of that, as a line.
    pub const OUTLINE: i32 = 2;
}

/// A mesh that a program has the address of.
struct Mesh {
    kind: i32,
    eye: Eye,
    views: ViewSetup,
    display: Arc<DisplayDetail>,
    points: Box<[Vector2]>,
}

fn get_hidden_area_mesh(program: &Program, eye: i32, kind: i32) -> AreaMesh {
    let (Some((views, eye)), Some(display)) = (view(program, eye), program.display()) else { return AreaMesh::failed() };
    if !(area::HIDDEN..=area::OUTLINE).contains(&kind) {
        return AreaMesh::failed();
    }
    // They stay until the program leaves VR: it doesn't say when it is done.
    let mut meshes = lock(&program.states.system.meshes);
    let is_it = |m: &Mesh| m.kind == kind && m.eye == eye && m.views.fov == views.fov && Arc::ptr_eq(&m.display, &display);
    let index = meshes.iter().position(is_it).unwrap_or_else(|| {
        let points = mesh_points(&views, &display, eye, kind).into();
        meshes.push(Mesh { kind, eye, views, display, points });
        meshes.len() - 1
    });
    let points = &meshes[index].points;
    if points.is_empty() {
        return AreaMesh::failed();
    }
    let count = if kind == area::OUTLINE { points.len() } else { points.len() / 3 };
    AreaMesh { vertices: points.as_ptr(), count: count as u32 }
}

fn get_hidden_area_mesh_until_13(program: &Program, eye: i32) -> AreaMesh {
    get_hidden_area_mesh(program, eye, area::HIDDEN)
}

fn mesh_points(views: &ViewSetup, display: &DisplayDetail, eye: Eye, kind: i32) -> Vec<Vector2> {
    let points = match kind {
        area::HIDDEN => {
            let [left, right] = Eye::BOTH.map(|eye| views.hidden_area(&display.geometry, eye));
            let most = left.len().max(right.len());
            // Some programs expect as many triangles for one eye as for the
            // other: triangles without any size make up for what is missing.
            let mut own = if eye == Eye::Left { left } else { right };
            let corner = own.last().copied().unwrap_or_default();
            own.resize(most, corner);
            own
        }
        area::VISIBLE => {
            let outline = views.visible_outline(&display.geometry, eye);
            let next = outline.iter().cycle().skip(1);
            outline.iter().zip(next).flat_map(|(a, b)| [[0.5, 0.5], *a, *b]).collect()
        }
        _ => views.visible_outline(&display.geometry, eye),
    };
    points.into_iter().map(|[u, v]| Vector2([u, 1.0 - v])).collect()
}

/// No headset's eye tracking reaches programs yet.
fn get_eye_tracked_foveation_center(_: &Program, _left: Out<Vector2>, _right: Out<Vector2>) -> bool {
    false
}

fn get_eye_tracked_foveation_center_for_projection(_: &Program, _projection: In<Matrix44>, _center: Out<Vector2>) -> bool {
    false
}

// ---------------------------------------------------------------- The display

fn get_time_since_last_vsync(program: &Program, seconds: Out<f32>, frame: Out<u64>) -> bool {
    let since = program.link().block().display.load().since_vsync(shared_now_ns());
    let (elapsed, index) = since.unwrap_or_default();
    seconds.write(elapsed);
    frame.write(index);
    since.is_some()
}

/// Number of the headset's graphics card in DXGI's list.
fn adapter(program: &Program) -> Option<i32> {
    let luid = program.display()?.adapter_luid?;
    let mut known = lock(&program.states.system.adapter);
    if let Some((_, index)) = known.filter(|(of, _)| *of == luid) {
        return Some(index);
    }
    let index = adapters::dxgi_index(luid)?;
    *known = Some((luid, index));
    Some(index)
}

fn get_d3d9_adapter_index(program: &Program) -> i32 {
    adapter(program).unwrap_or(0)
}

fn get_dxgi_output_info(program: &Program, index: Out<i32>) {
    // Programs use the first one for -1, which is right on most computers.
    index.write(adapter(program).unwrap_or(-1));
}

fn get_output_device(program: &Program, device: Out<u64>, kind: i32, instance: *mut c_void) {
    let luid = program.display().and_then(|display| display.adapter_luid);
    let found = luid.and_then(|luid| match kind {
        // On Linux only Vulkan can be told a graphics card.
        texture_kind::DIRECT3D | texture_kind::DIRECT3D12 | texture_kind::OPENGL => cfg!(windows).then_some(luid),
        // SAFETY: the program passes its instance, as OpenVR asks for.
        texture_kind::VULKAN => unsafe { adapters::vulkan(instance, luid) }.map(|card| card as u64),
        _ => None,
    });
    device.write(found.unwrap_or(0));
}

fn is_display_on_desktop(program: &Program) -> bool {
    program.display().is_some_and(|display| display.geometry.on_desktop)
}

fn set_display_visibility(_: &Program, on_desktop: bool) -> bool {
    tracing::info!(on_desktop, "the program wants to move the headset's display; that is the user's decision");
    false
}

// ---------------------------------------------------------------------- Poses

/// `ETrackingUniverseOrigin`.
pub(crate) fn space(raw: i32) -> Space {
    match raw {
        0 => Space::Seated,
        2 => Space::Tracking,
        _ => Space::Standing,
    }
}

/// The time that is this many seconds from now.
pub(crate) fn time_in(seconds: f32) -> u64 {
    let seconds = if seconds.is_finite() { f64::from(seconds.clamp(-10.0, 10.0)) } else { 0.0 };
    shared_now_ns().saturating_add_signed((seconds * 1e9) as i64)
}

fn get_device_to_absolute_tracking_pose(program: &Program, origin: i32, seconds_ahead: f32, poses: Out<TrackedPose>, count: u32) {
    let count = count.min(DEVICE_COUNT);
    poses.write_all(program.poses(space(origin), time_in(seconds_ahead), 0..count), count as usize);
}

fn reset_seated_zero_pose(program: &Program) {
    if let Err(error) = program.link().reset_seated_origin() {
        tracing::warn!("the seated position can't be reset: {error}");
    }
}

fn get_seated_zero_pose_to_standing(program: &Program) -> Matrix34 {
    program.tracking().between(Space::Seated, Space::Standing).into()
}

fn get_raw_zero_pose_to_standing(program: &Program) -> Matrix34 {
    program.tracking().between(Space::Tracking, Space::Standing).into()
}

fn apply_transform(_: &Program, out: Out<TrackedPose>, pose: In<PoseBytes>, transform: In<Matrix34>) {
    if let (Some(pose), Some(transform)) = (pose.read(), transform.read()) {
        out.write(attached(&pose.pose(), &transform));
    }
}

/// A pose that a program passes.  Its flags may have any value, which a
/// `bool` must not.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PoseBytes {
    matrix: Matrix34,
    velocity: Vector3,
    angular_velocity: Vector3,
    result: i32,
    valid: u8,
    connected: u8,
}

layouts! { PoseBytes = 80 }

impl PoseBytes {
    fn pose(&self) -> TrackedPose {
        TrackedPose {
            matrix: self.matrix,
            velocity: self.velocity,
            angular_velocity: self.angular_velocity,
            result: self.result,
            valid: self.valid != 0,
            connected: self.connected != 0,
        }
    }
}

// -------------------------------------------------------------------- Devices

/// From right to left, as `relative_to` sees them, or in the room when that
/// isn't a device.  Answers how many there are, even if there is no room for
/// all of them.
fn get_sorted_tracked_device_indices_of_class(program: &Program, of_class: i32, out: Out<u32>, room: u32, relative_to: u32) -> u32 {
    let now = shared_now_ns();
    let center = program.pose(relative_to, Space::Standing, now).matrix.placement().unwrap_or_default();
    let devices = (0..DEVICE_COUNT).filter(|device| of_class != class::NONE && program.class(*device) == of_class);
    let mut found: Vec<(f32, u32)> = devices
        .map(|device| {
            let position = program.pose(device, Space::Standing, now).matrix.position();
            ((center.rotation().inverse() * (position - center.translation())).x, device)
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.write_all(found.iter().map(|(_, device)| *device), room as usize);
    found.len() as u32
}

/// `EDeviceActivityLevel`.
fn get_tracked_device_activity_level(program: &Program, device: u32) -> i32 {
    const UNKNOWN: i32 = -1;
    const IDLE: i32 = 0;
    match program.link().block().devices.get(device as usize) {
        None => UNKNOWN,
        Some(_) if program.class(device) == class::NONE => IDLE,
        Some(block) => block.activity_level(shared_now_ns()),
    }
}

/// `ETrackedControllerRole` of a device.
pub(crate) fn role_of(program: &Program, device: u32) -> i32 {
    if program.class(device) != class::CONTROLLER {
        return role::NONE;
    }
    program.link().device(device).and_then(|d| d.properties.int32(prop::CONTROLLER_ROLE_HINT)).unwrap_or(role::NONE)
}

fn is_connected(program: &Program, device: u32) -> bool {
    device < DEVICE_COUNT && program.class(device) != class::NONE && program.link().device_pose(device).has(DEVICE_CONNECTED)
}

/// The controller with a role, or [`NO_DEVICE`].
pub(crate) fn device_with_role(program: &Program, wanted: i32) -> u32 {
    if wanted == role::NONE {
        return NO_DEVICE;
    }
    (0..DEVICE_COUNT).find(|device| role_of(program, *device) == wanted && is_connected(program, *device)).unwrap_or(NO_DEVICE)
}

fn get_tracked_device_index_for_controller_role(program: &Program, role: i32) -> u32 {
    device_with_role(program, role)
}

fn get_controller_role_for_tracked_device_index(program: &Program, device: u32) -> i32 {
    role_of(program, device)
}

fn get_tracked_device_class(program: &Program, device: u32) -> i32 {
    program.class(device)
}

fn is_tracked_device_connected(program: &Program, device: u32) -> bool {
    is_connected(program, device)
}

/// A property as the program is to see it, or an error from
/// [`property_error`].
pub(crate) fn property(program: &Program, device: u32, id: u32) -> Result<PropertyValue, i32> {
    let detail = program.link().device(device).ok_or(property_error::INVALID_DEVICE)?;
    let own = detail.properties.get(id).cloned();
    let display = program.display().filter(|display| display.index == device);
    let unsaid = || own.as_ref().and_then(|v| v.as_float()).is_none_or(|said| said <= 0.0);
    let value = match (id, display) {
        // Programs divide by it.
        (prop::DISPLAY_FREQUENCY, Some(display)) if unsaid() => {
            Some(PropertyValue::float(display.geometry.refresh_hz))
        }
        // Many predict where the head will be with it, themselves.
        (prop::SECONDS_FROM_VSYNC_TO_PHOTONS, Some(display)) if unsaid() => {
            Some(PropertyValue::float(display.geometry.vsync_to_photons_secs))
        }
        (prop::USER_IPD_METERS, Some(display)) => {
            let real = own.and_then(|v| v.as_float()).unwrap_or(display.geometry.ipd());
            // The eyes of a larger user are further apart.
            Some(PropertyValue::float(real * program.tracking().scale()))
        }
        _ => own,
    };
    match value {
        None => Err(property_error::UNKNOWN_PROPERTY),
        // A driver can say why it has no value.
        Some(error) if error.tag == tag::ERROR => {
            let code = error.data.get(..4).and_then(|code| code.try_into().ok()).map_or(0, i32::from_le_bytes);
            Err(if code == property_error::NONE { property_error::UNKNOWN_PROPERTY } else { code })
        }
        Some(value) => Ok(value),
    }
}

/// A property of one type, which takes `size` bytes.
fn typed_property<T>(
    program: &Program,
    device: u32,
    id: u32,
    error: Out<i32>,
    size: usize,
    read: fn(&PropertyValue) -> Option<T>,
) -> Option<T> {
    let found = property(program, device, id).and_then(|value| match read(&value) {
        Some(read) => Ok(read),
        None if value.data.len() > size => Err(property_error::BUFFER_TOO_SMALL),
        None => Err(property_error::WRONG_TYPE),
    });
    error.write(found.as_ref().err().copied().unwrap_or(property_error::NONE));
    found.ok()
}

fn get_bool_tracked_device_property(program: &Program, device: u32, id: u32, error: Out<i32>) -> bool {
    typed_property(program, device, id, error, 1, PropertyValue::as_bool).unwrap_or(false)
}

fn get_float_tracked_device_property(program: &Program, device: u32, id: u32, error: Out<i32>) -> f32 {
    typed_property(program, device, id, error, 4, PropertyValue::as_float).unwrap_or(0.0)
}

fn get_int32_tracked_device_property(program: &Program, device: u32, id: u32, error: Out<i32>) -> i32 {
    typed_property(program, device, id, error, 4, PropertyValue::as_int32).unwrap_or(0)
}

fn get_uint64_tracked_device_property(program: &Program, device: u32, id: u32, error: Out<i32>) -> u64 {
    typed_property(program, device, id, error, 8, PropertyValue::as_uint64).unwrap_or(0)
}

fn get_matrix34_tracked_device_property(program: &Program, device: u32, id: u32, error: Out<i32>) -> Matrix34 {
    typed_property(program, device, id, error, 48, PropertyValue::as_matrix34).map_or(Matrix34::IDENTITY, Matrix34)
}

fn get_array_tracked_device_property(
    program: &Program,
    device: u32,
    id: u32,
    wanted: u32,
    out: Out<u8>,
    room: u32,
    error: Out<i32>,
) -> u32 {
    let (code, size) = match property(program, device, id) {
        Err(code) => (code, 0),
        Ok(value) if value.data.len() > room as usize => (property_error::BUFFER_TOO_SMALL, 0),
        Ok(value) if value.tag != wanted => (property_error::WRONG_TYPE, 0),
        Ok(value) => {
            let size = value.data.len() as u32;
            out.write_all(value.data, room as usize);
            (property_error::NONE, size)
        }
    };
    error.write(code);
    size
}

fn get_string_tracked_device_property(
    program: &Program,
    device: u32,
    id: u32,
    out: Out<c_char>,
    room: u32,
    error: Out<i32>,
) -> u32 {
    let (code, size) = match property(program, device, id) {
        Err(code) => {
            out.write_text("", room);
            (code, 0)
        }
        Ok(value) if value.tag != tag::STRING => {
            out.write_text("", room);
            let size = value.data.len() as u32;
            (if size > room { property_error::BUFFER_TOO_SMALL } else { property_error::WRONG_TYPE }, size)
        }
        Ok(value) => {
            let size = out.write_text(&String::from_utf8_lossy(&value.data), room);
            (if size > room { property_error::BUFFER_TOO_SMALL } else { property_error::NONE }, size)
        }
    };
    error.write(code);
    size
}

pub(super) fn get_prop_error_name_from_enum(_: &Program, error: i32) -> Name {
    names::of("ETrackedPropertyError", error)
}

/// Text for a driver, and its answer.  Only the two ends know what it means.
pub(super) fn driver_debug_request(program: &Program, device: u32, request: Text, out: Out<c_char>, room: u32) -> u32 {
    let request = AppRequest::DebugRequest { index: device, request: request.or_empty().to_owned() };
    let answer = match program.link().app(request) {
        Ok(AppResponse::Text { text }) => text,
        other => {
            tracing::debug!(device, ?other, "the driver doesn't answer");
            String::new()
        }
    };
    out.write_text_cut(&answer, room)
}

/// Firmware is for the manufacturers' own tools.
fn perform_firmware_update(_: &Program, device: u32) -> i32 {
    const FAILED: i32 = 2;
    tracing::warn!(device, "the program wants to update a device's firmware, which OpenVRX doesn't do");
    FAILED
}

// --------------------------------------------------------------------- Events

/// Size of an event in programs whose SDK doesn't pass one.
const EVENT_SIZE_UNTIL_10: u32 = 40;

fn hand_over(program: &Program, happened: Option<Happened>, origin: i32, out: Out<Event>, size: u32, pose: Out<TrackedPose>) -> bool {
    let Some(happened) = happened else { return false };
    out.write_bytes(&happened.event(shared_now_ns()), size as usize);
    if pose.is_wanted() {
        pose.write(program.pose(happened.device, space(origin), happened.at_ns));
    }
    true
}

fn poll_next_event(program: &Program, out: Out<Event>, size: u32) -> bool {
    hand_over(program, program.events.next(program), 0, out, size, Out::nowhere())
}

fn poll_next_event_until_10(program: &Program, out: Out<Event>) -> bool {
    poll_next_event(program, out, EVENT_SIZE_UNTIL_10)
}

fn poll_next_event_with_pose(program: &Program, origin: i32, out: Out<Event>, size: u32, pose: Out<TrackedPose>) -> bool {
    hand_over(program, program.events.next(program), origin, out, size, pose)
}

fn poll_next_event_with_pose_until_10(program: &Program, origin: i32, out: Out<Event>, pose: Out<TrackedPose>) -> bool {
    poll_next_event_with_pose(program, origin, out, EVENT_SIZE_UNTIL_10, pose)
}

fn poll_next_event_with_pose_and_overlays(
    program: &Program,
    origin: i32,
    out: Out<Event>,
    size: u32,
    pose: Out<TrackedPose>,
    overlay: Out<u64>,
) -> bool {
    let happened = program.events.next_of_all(program);
    overlay.write(happened.map_or(0, |h| handles::overlay(h.overlay)));
    hand_over(program, happened, origin, out, size, pose)
}

fn get_event_type_name_from_enum(_: &Program, kind: i32) -> Name {
    names::of("EVREventType", kind)
}

// ---------------------------------------------------------------- Controllers

/// Size of a controller's state in programs whose SDK doesn't pass one.
const STATE_SIZE_UNTIL_12: u32 = size_of::<ControllerState>() as u32;

fn get_controller_state(program: &Program, device: u32, out: Out<ControllerState>, size: u32) -> bool {
    if device >= DEVICE_COUNT {
        return false;
    }
    let state = input::old_state(program, device);
    out.write_bytes(&state.unwrap_or_default(), size as usize);
    state.is_some()
}

fn get_controller_state_until_12(program: &Program, device: u32, out: Out<ControllerState>) -> bool {
    get_controller_state(program, device, out, STATE_SIZE_UNTIL_12)
}

fn get_controller_state_with_pose(
    program: &Program,
    origin: i32,
    device: u32,
    out: Out<ControllerState>,
    size: u32,
    pose: Out<TrackedPose>,
) -> bool {
    pose.write(program.pose(device, space(origin), shared_now_ns()));
    get_controller_state(program, device, out, size)
}

fn get_controller_state_with_pose_until_12(
    program: &Program,
    origin: i32,
    device: u32,
    out: Out<ControllerState>,
    pose: Out<TrackedPose>,
) -> bool {
    get_controller_state_with_pose(program, origin, device, out, STATE_SIZE_UNTIL_12, pose)
}

/// Programs call this again and again for as long as something is to
/// vibrate, with a length that stands for the strength.  SteamVR makes the
/// same vibration of it.
fn trigger_haptic_pulse(program: &Program, device: u32, _axis: u32, microseconds: u16) {
    if microseconds == 0 || program.class(device) == class::NONE {
        return;
    }
    let amplitude = (f32::from(microseconds) / 4000.0).min(1.0);
    if let Err(error) = program.link().trigger_haptic(device, None, HapticEvent { duration_secs: 0.005, frequency_hz: 100.0, amplitude }) {
        tracing::debug!(device, "no vibration: {error}");
    }
}

fn get_button_id_name_from_enum(_: &Program, button: i32) -> Name {
    names::of("EVRButtonId", button)
}

fn get_controller_axis_type_name_from_enum(_: &Program, kind: i32) -> Name {
    names::of("EVRControllerAxisType", kind)
}

// ------------------------------------------------------------------ Attention

/// Nothing has needed this for years: the program in front gets the input.
fn capture_input_focus(_: &Program) -> bool {
    true
}

fn release_input_focus(_: &Program) {}

fn is_input_focus_captured_by_another_process(program: &Program) -> bool {
    !is_input_available(program)
}

fn is_input_available(program: &Program) -> bool {
    let focused = || program.session().is_some_and(|session| session.state() == SessionState::Focused);
    program.application_type() == ApplicationType::Scene && !program.has_flag(RUNTIME_DASHBOARD_OPEN) && focused()
}

fn is_steamvr_drawing_controllers(program: &Program) -> bool {
    program.has_flag(RUNTIME_DASHBOARD_OPEN)
}

fn should_application_pause(program: &Program) -> bool {
    let seen = || program.session().is_some_and(|session| matches!(session.state(), SessionState::Visible | SessionState::Focused));
    program.has_flag(RUNTIME_DASHBOARD_OPEN)
        || !program.is_headset_worn()
        || (program.application_type() == ApplicationType::Scene && !seen())
}

fn should_application_reduce_rendering_work(program: &Program) -> bool {
    program.has_flag(RUNTIME_DASHBOARD_OPEN)
}

// -------------------------------------------------- The program, the runtime

/// The program heard that it should quit and is about to.  The runtime then
/// waits longer before it closes the program itself.
fn acknowledge_quit_exiting(program: &Program) {
    tracing::info!("the program is quitting");
    acknowledge_quit(program, false);
}

fn acknowledge_quit_user_prompt(program: &Program) {
    tracing::info!("the program asks the user before it quits");
    acknowledge_quit(program, true);
}

fn acknowledge_quit(program: &Program, asks_user: bool) {
    if let Err(error) = program.link().tell(AppRequest::QuitAcknowledged { asks_user }) {
        // The runtime may be what is ending.
        tracing::debug!(%error, "the runtime doesn't know that the program is quitting");
    }
}

/// Where OpenVR keeps the settings of the user's programs.
fn settings_folder() -> Option<PathBuf> {
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        return variable("LOCALAPPDATA");
    }
    variable("XDG_CONFIG_HOME").or_else(|| Some(variable("HOME")?.join(".config")))
}

/// Files that a program in an app container needs to read.
fn get_app_container_file_paths(_: &Program, out: Out<c_char>, room: u32) -> u32 {
    let settings = settings_folder().map(|folder| folder.join("openvr").join("openvrpaths.vrpath"));
    let library = crate::library_path();
    let parent = |path: &Option<PathBuf>| path.as_deref().and_then(Path::parent).map(PathBuf::from);
    let folder = parent(&library);
    // `bin`, and on Linux `bin/linux64`.
    let runtime = if cfg!(windows) { parent(&folder) } else { parent(&parent(&folder)) };
    let all: Vec<String> = [settings, library, runtime, folder].iter().flatten().map(|path| path.display().to_string()).collect();
    out.write_text(&all.join(";"), room)
}

fn get_runtime_version(_: &Program) -> Name {
    const VERSION: &CStr = match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
        Ok(version) => version,
        Err(_) => c"",
    };
    Name(VERSION)
}

fn set_sdk_version(_: &Program, major: u32, minor: u32, build: u32) -> i32 {
    tracing::info!("the program was built with OpenVR {major}.{minor}.{build}");
    0
}
