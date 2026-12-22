//! `IVRInput`: actions, and the buttons they are bound to.
//!
//! A program lists its actions in a file, and has a binding for each kind of
//! controller that says which button does which of them.  The calculations
//! are in [`openvrx_input`]; here is the way there.
//!
//! * [`devices`]: which devices there are and which binding they get.
//! * [`hands`]: hands with fingers.
//! * [`origins`]: what an action is bound to.
//! * [`old`]: buttons for programs without actions.

mod devices;
mod hands;
mod old;
mod origins;

use std::ffi::c_char;
use std::path::Path;
use std::sync::Mutex;

use openvrx_core::components::HapticEvent;
use openvrx_core::time::shared_now_ns;
use openvrx_input::{ActionKind, ActiveSet, MotorSource, OriginId};
use openvrx_ipc::session::{AppRequest, AppResponse, SettingValue};
use openvrx_ipc::shared::RUNTIME_DASHBOARD_OPEN;

use crate::abi::{error_codes, method, In, Method, Out, Text};
use crate::interfaces::{applications, compositor, system};
use crate::paths;
use crate::program::{lock, ApplicationType, Program};
use crate::types::input::{ActiveActionSet, AnalogAction, DigitalAction, EyeTracking, PoseAction};
use crate::types::{attached, role, TrackedPose, Vector3};

use devices::Actions;
pub use old::old_state;
pub(super) use old::controls_at;

error_codes! {
    /// `EVRInputError`.
    pub struct InputError, failed = IPC_ERROR {
        NONE = 0,
        NAME_NOT_FOUND = 1,
        WRONG_TYPE = 2,
        INVALID_HANDLE = 3,
        INVALID_PARAM = 4,
        NO_STEAM = 5,
        IPC_ERROR = 7,
        NO_ACTIVE_ACTION_SET = 8,
        INVALID_SKELETON = 10,
        INVALID_BONE_COUNT = 11,
        INVALID_COMPRESSED_DATA = 12,
        NO_DATA = 13,
        BUFFER_TOO_SMALL = 14,
        MISSING_SKELETON_DATA = 16,
        INVALID_BONE_INDEX = 17,
        INVALID_PRIORITY = 18,
        PERMISSION_DENIED = 19,
        INVALID_RENDER_MODEL = 20,
    }
}

/// The methods.
pub const METHODS: &[Method] = &[
    method("SetActionManifestPath", set_action_manifest_path),
    method("GetActionSetHandle", get_handle),
    method("GetActionHandle", get_handle),
    method("GetInputSourceHandle", get_input_source_handle),
    method("UpdateActionState", update_action_state),
    method("GetDigitalActionData", get_digital_action_data),
    method("GetAnalogActionData", get_analog_action_data),
    method("GetPoseActionData", get_pose_action_data),
    method("GetPoseActionDataRelativeToNow", get_pose_action_data_relative_to_now),
    method("GetPoseActionDataForNextFrame", get_pose_action_data_for_next_frame),
    method("GetDominantHand", get_dominant_hand),
    method("SetDominantHand", set_dominant_hand),
    method("TriggerHapticVibrationAction", trigger_haptic_vibration_action),
    method("IsUsingLegacyInput", is_using_legacy_input),
    // Eyes.
    method("GetEyeTrackingDataRelativeToNow", get_eye_tracking_data_relative_to_now::<28>).until(11),
    method("GetEyeTrackingDataRelativeToNow", get_eye_tracking_data_relative_to_now::<40>),
    method("GetEyeTrackingDataForNextFrame", get_eye_tracking_data_for_next_frame::<28>).until(11),
    method("GetEyeTrackingDataForNextFrame", get_eye_tracking_data_for_next_frame::<40>),
    // Hands.
    method("GetSkeletalActionData", hands::get_skeletal_action_data_until_4).until(4),
    method("GetSkeletalActionData", hands::get_skeletal_action_data),
    method("GetBoneCount", hands::get_bone_count),
    method("GetBoneHierarchy", hands::get_bone_hierarchy),
    method("GetBoneName", hands::get_bone_name),
    method("GetSkeletalReferenceTransforms", hands::get_skeletal_reference_transforms),
    method("GetSkeletalTrackingLevel", hands::get_skeletal_tracking_level),
    method("GetSkeletalBoneData", hands::get_skeletal_bone_data_until_4).until(4),
    method("GetSkeletalBoneData", hands::get_skeletal_bone_data),
    method("GetSkeletalSummaryData", hands::get_skeletal_summary_data_until_5).until(5),
    method("GetSkeletalSummaryData", hands::get_skeletal_summary_data),
    method("GetSkeletalBoneDataCompressed", hands::get_skeletal_bone_data_compressed_until_4).until(4),
    method("GetSkeletalBoneDataCompressed", hands::get_skeletal_bone_data_compressed),
    method("DecompressSkeletalBoneData", hands::decompress_skeletal_bone_data_until_4).until(4),
    method("DecompressSkeletalBoneData", hands::decompress_skeletal_bone_data),
    // What is bound to what.
    method("GetActionOrigins", origins::get_action_origins),
    method("GetOriginLocalizedName", origins::get_origin_localized_name_until_4).until(4),
    method("GetOriginLocalizedName", origins::get_origin_localized_name),
    method("GetOriginTrackedDeviceInfo", origins::get_origin_tracked_device_info),
    method("GetActionBindingInfo", origins::get_action_binding_info),
    method("GetBindingVariant", origins::get_binding_variant),
    method("GetComponentStateForBinding", origins::get_component_state_for_binding),
    method("ShowActionOrigins", origins::show_action_origins),
    method("ShowBindingsForActionSet", origins::show_bindings_for_action_set),
    method("OpenBindingUI", origins::open_binding_ui),
];

/// `k_nActionSetOverlayGlobalPriorityMax`: no set can be more important.
const HIGHEST_PRIORITY: i32 = 0x01FF_FFFF;
/// The path that stands for every device.
const ANYWHERE: &str = "/unrestricted";
/// Where the user's hand is kept among the program's settings.
const DOMINANT_HAND: &str = "DominantHand";

/// What has to be remembered.
#[derive(Default)]
pub struct State {
    /// The program's actions, if it has some.
    actions: Mutex<Option<Actions>>,
    /// Controllers for programs that have none.
    old: Mutex<old::Controllers>,
    /// Vibrations that the program wants a little later.
    later: Mutex<Vec<Later>>,
}

/// A vibration that is not due yet.
struct Later {
    due_ns: u64,
    motors: Vec<MotorSource>,
    event: HapticEvent,
}

/// The program has just started VR.  `startup` is what it passed to `Init`:
/// nothing, or JSON in which `action_manifest_path` can be.
pub fn started(program: &Program, startup: &str) {
    let mut manifest = None;
    if !startup.trim().is_empty() {
        match openvrx_input::parse_json(startup) {
            Ok(told) => manifest = told.get("action_manifest_path").and_then(|path| path.as_str()).map(str::to_owned),
            Err(error) => tracing::warn!("what the program said at its start can't be read: {error}"),
        }
    }
    // Otherwise the program's entry in the list of applications may have it.
    let manifest = manifest.or_else(|| applications::own_action_manifest(program)).filter(|path| !path.is_empty());
    if let Some(path) = manifest {
        use_manifest(program, &path);
    }
}

/// Read a program's actions.  `false` when the path isn't complete.
fn use_manifest(program: &Program, path: &str) -> bool {
    let Some(file) = devices::file_of(path) else {
        tracing::error!(path, "the path of the program's list of actions isn't complete");
        return false;
    };
    let mut actions = lock(&program.states.input.actions);
    if actions.as_ref().is_some_and(|actions| actions.manifest == file) {
        return true;
    }
    if let Some(new) = Actions::load(program, Path::new(&file)) {
        *actions = Some(new);
    }
    true
}

fn set_action_manifest_path(program: &Program, path: Text) -> InputError {
    match path.get() {
        // Like SteamVR, which tells only its log when the file is no use.
        Some(path) if use_manifest(program, path) => InputError::NONE,
        _ => InputError::INVALID_PARAM,
    }
}

/// Every path has a handle.  Whether there is anything shows when it is used.
fn get_handle(_: &Program, path: Text, handle: Out<u64>) -> InputError {
    match path.get() {
        Some(path) if handle.is_wanted() => {
            handle.write(paths::handle(path));
            InputError::NONE
        }
        _ => InputError::INVALID_PARAM,
    }
}

fn get_input_source_handle(program: &Program, path: Text, handle: Out<u64>) -> InputError {
    if path.get().is_some_and(str::is_empty) && handle.is_wanted() {
        handle.write(0);
        return InputError::NAME_NOT_FOUND;
    }
    get_handle(program, path, handle)
}

/// Turn what a method did into its answer.
fn answer(result: Result<(), InputError>) -> InputError {
    result.err().unwrap_or(InputError::NONE)
}

/// Do something with the program's actions, if it has some.
fn with_actions<T>(program: &Program, work: impl FnOnce(&mut Actions) -> Result<T, InputError>) -> Result<T, InputError> {
    work(lock(&program.states.input.actions).as_mut().ok_or(InputError::NO_DATA)?)
}

/// The action with this handle, if it is of the right kind.
fn action_of(actions: &Actions, handle: u64, fits: impl Fn(ActionKind) -> bool) -> Result<usize, InputError> {
    let manifest = actions.engine.manifest();
    let action = paths::name(handle).and_then(|name| manifest.action(&name)).ok_or(InputError::INVALID_HANDLE)?;
    if fits(manifest.actions[action].kind) {
        Ok(action)
    } else {
        Err(InputError::WRONG_TYPE)
    }
}

/// The path a question is restricted to, if it is.
fn restriction(handle: u64) -> Result<Option<String>, InputError> {
    if handle == 0 {
        return Ok(None);
    }
    let path = paths::name(handle).ok_or(InputError::INVALID_HANDLE)?;
    Ok(Some(path.to_string()).filter(|path| path != ANYWHERE))
}

/// The handle of an origin; 0 for none.
fn origin_handle(actions: &Actions, origin: Option<OriginId>) -> u64 {
    origin.map_or(0, |origin| paths::handle(actions.engine.origin_path(origin)))
}

/// Seconds from now to a moment that has passed: 0 or less.
fn seconds_ago(moment_ns: u64) -> f32 {
    -(shared_now_ns().saturating_sub(moment_ns) as f64 / 1e9) as f32
}

/// Whether what the user presses is meant for the program: not while the
/// dashboard is open in front of a game.
fn is_listening(program: &Program) -> bool {
    program.application_type() != ApplicationType::Scene || !program.has_flag(RUNTIME_DASHBOARD_OPEN)
}

fn update_action_state(program: &Program, sets: In<ActiveActionSet>, size: u32, count: u32) -> InputError {
    // The priority came later: a set without it has 24 bytes.  SteamVR takes
    // both in every version.
    let short = size_of::<ActiveActionSet>() as u32 - 8;
    let given: Vec<ActiveActionSet> = if size == short { read_short(&sets, count) } else { sets.read_all(count as usize) };
    if given.is_empty() || (size != short && size as usize != size_of::<ActiveActionSet>()) {
        return InputError::NO_ACTIVE_ACTION_SET;
    }
    let result = with_actions(program, |actions| {
        let mut active = Vec::with_capacity(given.len());
        let mut problem = None;
        for set in &given {
            if set.priority > HIGHEST_PRIORITY {
                return Err(InputError::INVALID_PRIORITY);
            }
            let find = |handle: u64| actions.engine.manifest().set(&paths::name(handle)?);
            match (find(set.set), restriction(set.restrict)) {
                (Some(index), Ok(restrict)) => {
                    active.push(ActiveSet { set: index, restrict, secondary: find(set.secondary), priority: set.priority });
                }
                // The others still work.
                _ => problem = Some(InputError::INVALID_HANDLE),
            }
        }
        actions.update(program, &active, shared_now_ns(), is_listening(program));
        problem.map_or(Ok(()), Err)
    });
    vibrate_if_due(program);
    // Programs without actions may call this as well.
    if result == Err(InputError::NO_DATA) { InputError::NONE } else { answer(result) }
}

/// Sets without a priority.
fn read_short(sets: &In<ActiveActionSet>, count: u32) -> Vec<ActiveActionSet> {
    // SAFETY: it is the same address, and the program says that there are
    // `count` structures of three words.
    let words = unsafe { In::new(sets.address().cast::<[u64; 3]>()) };
    let whole = |[set, restrict, secondary]: [u64; 3]| ActiveActionSet { set, restrict, secondary, ..ActiveActionSet::default() };
    words.read_all(count as usize).into_iter().map(whole).collect()
}

/// Empty a structure of the size the program says it has.
fn clear<T>(out: &Out<T>, size: u32) {
    // SAFETY: the program says that there is room for `size` bytes.
    unsafe { out.address().cast::<u8>().write_bytes(0, size as usize) };
}

fn get_digital_action_data(program: &Program, action: u64, out: Out<DigitalAction>, size: u32, restrict: u64) -> InputError {
    if !out.is_wanted() {
        return InputError::INVALID_PARAM;
    }
    clear(&out, size);
    answer(with_actions(program, |actions| {
        let action = action_of(actions, action, |kind| kind == ActionKind::Boolean)?;
        let data = actions.engine.digital(action, restriction(restrict)?.as_deref());
        let time = seconds_ago(data.changed_ns.max(actions.since_ns));
        let origin = origin_handle(actions, data.origin);
        out.write_bytes(&DigitalAction { active: data.active, origin, state: data.state, changed: data.changed, time }, size as usize);
        Ok(())
    }))
}

fn get_analog_action_data(program: &Program, action: u64, out: Out<AnalogAction>, size: u32, restrict: u64) -> InputError {
    if !out.is_wanted() {
        return InputError::INVALID_PARAM;
    }
    clear(&out, size);
    answer(with_actions(program, |actions| {
        let action = action_of(actions, action, ActionKind::is_analog)?;
        let data = actions.engine.analog(action, restriction(restrict)?.as_deref());
        let time = seconds_ago(data.changed_ns.max(actions.since_ns));
        let origin = origin_handle(actions, data.origin);
        let data = AnalogAction { active: data.active, origin, value: Vector3(data.value), delta: Vector3(data.delta), time };
        out.write_bytes(&data, size as usize);
        Ok(())
    }))
}

/// Answer a question for a pose; `pose` says where a device is.
fn write_pose(
    program: &Program,
    action: u64,
    out: &Out<PoseAction>,
    size: u32,
    restrict: u64,
    pose: impl FnOnce(u32) -> TrackedPose,
) -> InputError {
    if !out.is_wanted() || size as usize != size_of::<PoseAction>() {
        return InputError::INVALID_PARAM;
    }
    answer(with_actions(program, |actions| {
        let action = action_of(actions, action, |kind| matches!(kind, ActionKind::Pose | ActionKind::Skeleton))?;
        let source = actions.engine.pose(action, restriction(restrict)?.as_deref());
        out.write(source.map_or(PoseAction { active: false, origin: 0, pose: TrackedPose::NONE }, |source| {
            let offset = actions.pose_offset(program, source.device, &source.path);
            let origin = origin_handle(actions, Some(source.origin));
            PoseAction { active: true, origin, pose: attached(&pose(source.device), &offset) }
        }));
        Ok(())
    }))
}

fn get_pose_action_data_relative_to_now(
    program: &Program,
    action: u64,
    origin: i32,
    seconds: f32,
    out: Out<PoseAction>,
    size: u32,
    restrict: u64,
) -> InputError {
    let pose = |device| program.pose(device, system::space(origin), system::time_in(seconds));
    write_pose(program, action, &out, size, restrict, pose)
}

fn get_pose_action_data_for_next_frame(
    program: &Program,
    action: u64,
    origin: i32,
    out: Out<PoseAction>,
    size: u32,
    restrict: u64,
) -> InputError {
    let pose = |device| compositor::pose_for_next_frame(program, device, system::space(origin));
    write_pose(program, action, &out, size, restrict, pose)
}

/// The older form of both: 0 seconds stands for the next picture.
fn get_pose_action_data(
    program: &Program,
    action: u64,
    origin: i32,
    seconds: f32,
    out: Out<PoseAction>,
    size: u32,
    restrict: u64,
) -> InputError {
    if seconds == 0.0 {
        get_pose_action_data_for_next_frame(program, action, origin, out, size, restrict)
    } else {
        get_pose_action_data_relative_to_now(program, action, origin, seconds, out, size, restrict)
    }
}

/// No driver of OpenVRX follows the eyes for OpenVR programs yet, so the
/// action is never active.
fn get_eye_tracking_data_for_next_frame<const SIZE: u32>(
    program: &Program,
    action: u64,
    _origin: i32,
    out: Out<EyeTracking>,
    size: u32,
) -> InputError {
    if !out.is_wanted() || size != SIZE {
        return InputError::INVALID_PARAM;
    }
    answer(with_actions(program, |actions| {
        action_of(actions, action, |kind| kind == ActionKind::EyeTracking)?;
        out.write_bytes(&EyeTracking::default(), size as usize);
        Ok(())
    }))
}

fn get_eye_tracking_data_relative_to_now<const SIZE: u32>(
    program: &Program,
    action: u64,
    origin: i32,
    _seconds: f32,
    out: Out<EyeTracking>,
    size: u32,
) -> InputError {
    get_eye_tracking_data_for_next_frame::<SIZE>(program, action, origin, out, size)
}

fn trigger_haptic_vibration_action(
    program: &Program,
    action: u64,
    start: f32,
    duration: f32,
    frequency: f32,
    amplitude: f32,
    restrict: u64,
) -> InputError {
    let motors = with_actions(program, |actions| {
        let action = action_of(actions, action, |kind| kind == ActionKind::Vibration)?;
        Ok(actions.engine.haptic(action, restriction(restrict)?.as_deref()))
    });
    let motors = match motors {
        Ok(motors) => motors,
        Err(error) => return error,
    };
    let number = |value: f32, most: f32| if value.is_finite() { value.clamp(0.0, most) } else { 0.0 };
    let event = HapticEvent { duration_secs: number(duration, 10.0), frequency_hz: number(frequency, 1000.0), amplitude: number(amplitude, 1.0) };
    let wait = number(start, 10.0);
    if wait > 0.0 {
        let due_ns = shared_now_ns() + (f64::from(wait) * 1e9) as u64;
        lock(&program.states.input.later).push(Later { due_ns, motors, event });
        return InputError::NONE;
    }
    vibrate(program, &motors, event)
}

fn vibrate(program: &Program, motors: &[MotorSource], event: HapticEvent) -> InputError {
    let mut result = InputError::NONE;
    for motor in motors {
        if let Err(error) = program.link().trigger_haptic(motor.device, Some(motor.component as u32), event) {
            tracing::warn!(device = motor.device, "the controller can't vibrate: {error}");
            result = InputError::IPC_ERROR;
        }
    }
    result
}

/// Start the vibrations whose time has come.
fn vibrate_if_due(program: &Program) {
    let now_ns = shared_now_ns();
    let due: Vec<Later> = {
        let mut later = lock(&program.states.input.later);
        let (due, rest) = std::mem::take(&mut *later).into_iter().partition(|later| later.due_ns <= now_ns);
        *later = rest;
        due
    };
    for later in due {
        // What goes wrong is in the log; nobody waits for the answer.
        let _ = vibrate(program, &later.motors, later.event);
    }
}

fn is_using_legacy_input(program: &Program) -> bool {
    lock(&program.states.input.actions).is_none()
}

/// The section of the settings that belongs to the program, if it has a use
/// for the user's dominant hand.
fn with_dominant_hand(program: &Program) -> Result<String, InputError> {
    let allowed = with_actions(program, |actions| Ok(actions.engine.manifest().has_dominant_hand));
    if allowed == Ok(true) { Ok(program.link().identity().app_key.clone()) } else { Err(InputError::PERMISSION_DENIED) }
}

fn get_dominant_hand(program: &Program, hand: Out<i32>) -> InputError {
    let section = match with_dominant_hand(program) {
        Ok(section) => section,
        Err(error) => return error,
    };
    if !hand.is_wanted() {
        return InputError::INVALID_PARAM;
    }
    match program.link().app(AppRequest::GetSetting { section, key: DOMINANT_HAND.to_owned() }) {
        Ok(AppResponse::Setting { value }) => {
            let left = value == Some(SettingValue::Int(role::LEFT_HAND));
            hand.write(if left { role::LEFT_HAND } else { role::RIGHT_HAND });
            InputError::NONE
        }
        other => {
            tracing::warn!(?other, "the runtime doesn't say which hand the user prefers");
            InputError::IPC_ERROR
        }
    }
}

fn set_dominant_hand(program: &Program, hand: i32) -> InputError {
    let section = match with_dominant_hand(program) {
        Ok(section) => section,
        Err(error) => return error,
    };
    if !matches!(hand, role::LEFT_HAND | role::RIGHT_HAND) {
        return InputError::INVALID_PARAM;
    }
    let request = AppRequest::SetSetting { section, key: DOMINANT_HAND.to_owned(), value: SettingValue::Int(hand) };
    match program.link().app(request) {
        Ok(_) => InputError::NONE,
        Err(error) => {
            tracing::warn!("the user's dominant hand can't be kept: {error}");
            InputError::IPC_ERROR
        }
    }
}

/// Write text; the error when there isn't enough room for it.
fn write_name(out: &Out<c_char>, text: &str, room: u32) -> Result<(), InputError> {
    if !out.is_wanted() {
        return Err(InputError::INVALID_PARAM);
    }
    if out.write_text(text, room) > room {
        return Err(InputError::BUFFER_TOO_SMALL);
    }
    Ok(())
}
