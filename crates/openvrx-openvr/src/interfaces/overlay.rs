//! `IVROverlay`: pictures in the world and pages of the dashboard.
//!
//! The runtime draws the overlays and knows what it needs for that.  All
//! that a program has set is remembered here, as it has set it ([`looks`]),
//! because OpenVR gives it back; what is told to the runtime is made from
//! that ([`own`], [`placing`]).  Overlays of other programs can be found and
//! looked at, but not changed.

use std::collections::BTreeMap;
#[cfg(windows)]
use std::collections::HashSet;
#[cfg(windows)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

use crate::abi::{error_codes, method, Method};
use crate::program::{lock, Program};

mod dashboard;
mod keyboard;
mod looks;
mod own;
mod pictures;
mod placing;
mod pointer;
mod properties;
mod removed;
mod surface;
pub mod views;
#[cfg_attr(not(windows), path = "overlay/workshop/linux.rs")]
pub mod workshop;

pub use pointer::{after, follow, Pointing};

use dashboard as d;
use keyboard as k;
use own::Own;
use placing as p;
use pointer as m;
use pictures as i;
use properties as q;
use removed as r;
use workshop::Workshop;

error_codes! {
    /// What was wrong with a call (`EVROverlayError`).
    pub struct OverlayError, failed = REQUEST_FAILED {
        /// Nothing.
        NONE = 0,
        /// No overlay has this key.
        UNKNOWN_OVERLAY = 10,
        /// No overlay has this handle.
        INVALID_HANDLE = 11,
        /// It is another program's.
        PERMISSION_DENIED = 12,
        /// There are too many already.
        OVERLAY_LIMIT_EXCEEDED = 13,
        /// The dashboard shows and hides its pages itself.
        WRONG_VISIBILITY_TYPE = 14,
        /// The key is too long.
        KEY_TOO_LONG = 15,
        /// The name is too long.
        NAME_TOO_LONG = 16,
        /// Another overlay has this key.
        KEY_IN_USE = 17,
        /// Its place is of another kind.
        WRONG_TRANSFORM_TYPE = 18,
        /// There can't be a device with this index.
        INVALID_TRACKED_DEVICE = 19,
        /// An argument makes no sense.
        INVALID_PARAMETER = 20,
        /// It goes away with its page.
        THUMBNAIL_CANT_BE_DESTROYED = 21,
        /// The buffer is too small.
        ARRAY_TOO_SMALL = 22,
        /// It didn't work, or OpenVRX can't do it; the log says why.
        REQUEST_FAILED = 23,
        /// There is no picture, or it can't be used.
        INVALID_TEXTURE = 24,
        /// The file can't be read.
        UNABLE_TO_LOAD_FILE = 25,
        /// Another program uses the keyboard.
        KEYBOARD_ALREADY_IN_USE = 26,
        /// A mask has too many parts.
        TOO_MANY_MASK_PRIMITIVES = 29,
        /// A part of a mask is none.
        BAD_MASK_PRIMITIVE = 30,
        /// It didn't happen in time.
        TIMED_OUT = 34,
    }
}

/// The methods.
pub const METHODS: &[Method] = &[
    method("FindOverlay", own::find_overlay),
    method("CreateOverlay", own::create_overlay),
    method("CreateSubviewOverlay", own::create_subview_overlay),
    method("DestroyOverlay", own::destroy_overlay),
    method("GetOverlayKey", q::get_overlay_key),
    method("GetOverlayName", q::get_overlay_name),
    method("SetOverlayName", q::set_overlay_name),
    method("GetOverlayErrorNameFromEnum", q::get_overlay_error_name_from_enum),
    method("SetOverlayRenderingPid", q::set_overlay_rendering_pid),
    method("GetOverlayRenderingPid", q::get_overlay_rendering_pid),
    method("SetOverlayFlag", q::set_overlay_flag_by_number).until(20),
    method("SetOverlayFlag", q::set_overlay_flag),
    method("GetOverlayFlag", q::get_overlay_flag_by_number).until(20),
    method("GetOverlayFlag", q::get_overlay_flag),
    method("GetOverlayFlags", q::get_overlay_flags),
    method("SetOverlayColor", q::set_overlay_color),
    method("GetOverlayColor", q::get_overlay_color),
    method("SetOverlayAlpha", q::set_overlay_alpha),
    method("GetOverlayAlpha", q::get_overlay_alpha),
    method("SetOverlayTexelAspect", q::set_overlay_texel_aspect),
    method("GetOverlayTexelAspect", q::get_overlay_texel_aspect),
    method("SetOverlaySortOrder", q::set_overlay_sort_order),
    method("GetOverlaySortOrder", q::get_overlay_sort_order),
    method("SetOverlayWidthInMeters", q::set_overlay_width_in_meters),
    method("GetOverlayWidthInMeters", q::get_overlay_width_in_meters),
    method("SetOverlayCurvature", q::set_overlay_curvature),
    method("GetOverlayCurvature", q::get_overlay_curvature),
    method("SetOverlayPreCurvePitch", q::set_overlay_pre_curve_pitch),
    method("GetOverlayPreCurvePitch", q::get_overlay_pre_curve_pitch),
    method("SetOverlayTextureColorSpace", q::set_overlay_texture_color_space),
    method("GetOverlayTextureColorSpace", q::get_overlay_texture_color_space),
    method("SetOverlayTextureBounds", q::set_overlay_texture_bounds),
    method("GetOverlayTextureBounds", q::get_overlay_texture_bounds),
    method("ShowOverlay", q::show_overlay),
    method("HideOverlay", q::hide_overlay),
    method("IsOverlayVisible", q::is_overlay_visible),
    method("SetOverlayTexture", i::set_overlay_texture),
    method("ClearOverlayTexture", i::clear_overlay_texture),
    method("SetOverlayRaw", i::set_overlay_raw),
    method("SetOverlayFromFile", i::set_overlay_from_file),
    method("GetOverlayImageData", i::get_overlay_image_data),
    method("GetOverlayTexture", i::get_overlay_texture),
    method("ReleaseNativeOverlayHandle", i::release_native_overlay_handle),
    method("GetOverlayTextureSize", i::get_overlay_texture_size),
    method("GetOverlayInputMethod", m::get_overlay_input_method),
    method("SetOverlayInputMethod", m::set_overlay_input_method),
    method("GetOverlayMouseScale", m::get_overlay_mouse_scale),
    method("SetOverlayMouseScale", m::set_overlay_mouse_scale),
    method("SetOverlayIntersectionMask", m::set_overlay_intersection_mask),
    method("ComputeOverlayIntersection", m::compute_overlay_intersection),
    method("HandleControllerOverlayInteractionAsMouse", m::handle_controller_overlay_interaction_as_mouse),
    method("IsHoverTargetOverlay", m::is_hover_target_overlay),
    method("PollNextOverlayEvent", m::poll_next_overlay_event_until_09).until(9),
    method("PollNextOverlayEvent", m::poll_next_overlay_event),
    method("TriggerLaserMouseHapticVibration", m::trigger_laser_mouse_haptic_vibration),
    method("SetOverlayCursor", m::set_overlay_cursor),
    method("SetOverlayCursorPositionOverride", m::set_overlay_cursor_position_override),
    method("ClearOverlayCursorPositionOverride", m::clear_overlay_cursor_position_override),
    method("GetPrimaryDashboardDevice", m::get_primary_dashboard_device),
    method("GetGamepadFocusOverlay", m::get_gamepad_focus_overlay),
    method("SetGamepadFocusOverlay", m::set_gamepad_focus_overlay),
    method("SetOverlayNeighbor", m::set_overlay_neighbor),
    method("MoveGamepadFocusToNeighbor", m::move_gamepad_focus_to_neighbor),
    method("ShowKeyboard", k::show_keyboard_until_23).until(23),
    method("ShowKeyboard", k::show_keyboard),
    method("ShowKeyboardForOverlay", k::show_keyboard_for_overlay_until_23).until(23),
    method("ShowKeyboardForOverlay", k::show_keyboard_for_overlay),
    method("GetKeyboardText", k::get_keyboard_text),
    method("HideKeyboard", k::hide_keyboard),
    method("SetKeyboardTransformAbsolute", k::set_keyboard_transform_absolute),
    method("SetKeyboardPositionForOverlay", k::set_keyboard_position_for_overlay),
    method("CreateDashboardOverlay", own::create_dashboard_overlay),
    method("IsDashboardVisible", d::is_dashboard_visible),
    method("IsActiveDashboardOverlay", d::is_active_dashboard_overlay),
    method("SetDashboardOverlaySceneProcess", d::set_dashboard_overlay_scene_process),
    method("GetDashboardOverlaySceneProcess", d::get_dashboard_overlay_scene_process),
    method("ShowDashboard", d::show_dashboard),
    method("ShowMessageOverlay", d::show_message_overlay),
    method("CloseMessageOverlay", d::close_message_overlay),
    method("WaitFrameSync", d::wait_frame_sync),
    // The compositor takes the overlays once for every picture.
    method("WaitLatchSync", d::wait_frame_sync),
    method("SetHighQualityOverlay", r::set_high_quality_overlay),
    method("GetHighQualityOverlay", r::get_high_quality_overlay),
    method("SetOverlayAutoCurveDistanceRangeInMeters", r::set_overlay_auto_curve_distance_range_in_meters),
    method("GetOverlayAutoCurveDistanceRangeInMeters", r::get_overlay_auto_curve_distance_range_in_meters),
    method("GetOverlayRenderModel", r::get_overlay_render_model),
    method("SetOverlayRenderModel", r::set_overlay_render_model),
    method("SetOverlayDualAnalogTransform", r::set_overlay_dual_analog_transform),
    method("GetOverlayDualAnalogTransform", r::get_overlay_dual_analog_transform),
    method("GetOverlayTransformOverlayRelative", r::get_overlay_transform_overlay_relative),
    method("SetOverlayTransformOverlayRelative", r::set_overlay_transform_overlay_relative),
    method("?unnamed_getter_handle_uint64out", r::unnamed_getter),
    method("GetOverlayTransformType", p::get_overlay_transform_type),
    method("SetOverlayTransformAbsolute", p::set_overlay_transform_absolute),
    method("GetOverlayTransformAbsolute", p::get_overlay_transform_absolute),
    method("SetOverlayTransformTrackedDeviceRelative", p::set_overlay_transform_tracked_device_relative),
    method("GetOverlayTransformTrackedDeviceRelative", p::get_overlay_transform_tracked_device_relative),
    method("SetOverlayTransformTrackedDeviceComponent", p::set_overlay_transform_tracked_device_component),
    method("GetOverlayTransformTrackedDeviceComponent", p::get_overlay_transform_tracked_device_component),
    method("SetOverlayTransformCursor", p::set_overlay_transform_cursor),
    method("GetOverlayTransformCursor", p::get_overlay_transform_cursor),
    method("SetOverlayTransformProjection", p::set_overlay_transform_projection),
    method("SetSubviewPosition", p::set_subview_position),
    method("GetTransformForOverlayCoordinates", p::get_transform_for_overlay_coordinates),
];

/// What has to be remembered.
#[derive(Default)]
pub struct State {
    overlays: Mutex<BTreeMap<u32, Arc<Own>>>,
    /// The library's own graphics device, once it is needed.
    workshop: Mutex<Option<Arc<Workshop>>>,
    /// A thread looks after textures that programs draw into at any time.
    #[cfg(windows)]
    refreshing: AtomicBool,
    /// The pointer on the program's overlays.
    pointing: Mutex<Option<Pointing>>,
    /// What overlays were placed in last.
    surroundings: Mutex<Option<pointer::Surroundings>>,
    /// Textures that the program got from `IVROverlayView`.
    #[cfg(windows)]
    views: Mutex<HashSet<usize>>,
    /// What `SetHighQualityOverlay` was told.
    high_quality: AtomicU32,
}

/// The number of an overlay, if it is one of this program's.
pub fn own_id(program: &Program, handle: u64) -> Option<u32> {
    own::find(program, handle).ok().map(|own| own.id())
}

impl State {
    /// The program's overlay with this number.
    fn own(&self, id: u32) -> Option<Arc<Own>> {
        lock(&self.overlays).get(&id).cloned()
    }

    /// All of the program's overlays, the oldest first.
    fn all_own(&self) -> Vec<Arc<Own>> {
        lock(&self.overlays).values().cloned().collect()
    }

    fn add(&self, own: &Arc<Own>) {
        lock(&self.overlays).insert(own.id(), Arc::clone(own));
    }

    fn remove(&self, id: u32) -> Option<Arc<Own>> {
        lock(&self.overlays).remove(&id)
    }
}
