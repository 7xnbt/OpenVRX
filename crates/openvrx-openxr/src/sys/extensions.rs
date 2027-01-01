//! Structures of extensions that fit nowhere else.

use std::ffi::{c_char, c_void};

use super::*;

/// What a program wants to be called with about errors.
#[allow(non_camel_case_types)]
pub type PFN_xrDebugUtilsMessengerCallbackEXT = unsafe extern "system" fn(
    XrDebugUtilsMessageSeverityFlagsEXT,
    XrDebugUtilsMessageTypeFlagsEXT,
    *const XrDebugUtilsMessengerCallbackDataEXT,
    *mut c_void,
) -> XrBool32;

plain_structures! {
    /// `struct timespec` of Linux.
    Timespec, 16 {
        seconds @ 0: i64,
        nanoseconds @ 8: i64,
    }
    /// A joint's place.
    XrHandJointLocationEXT, 40 {
        location_flags @ 0: XrSpaceLocationFlags,
        pose @ 8: XrPosef,
        radius @ 36: f32,
    }
    /// A joint's movement.
    XrHandJointVelocityEXT, 32 {
        velocity_flags @ 0: XrSpaceVelocityFlags,
        linear_velocity @ 8: XrVector3f,
        angular_velocity @ 20: XrVector3f,
    }
}

structures! {
    /// Outline of the part of a picture that can or can't be seen.
    XrVisibilityMaskKHR = VISIBILITY_MASK_KHR, 48 {
        vertex_capacity_input @ 16: u32,
        vertex_count_output @ 20: u32,
        vertices @ 24: *mut XrVector2f,
        index_capacity_input @ 32: u32,
        index_count_output @ 36: u32,
        indices @ 40: *mut u32,
    }
    /// An object and its name.
    XrDebugUtilsObjectNameInfoEXT = DEBUG_UTILS_OBJECT_NAME_INFO_EXT, 40 {
        object_type @ 16: XrObjectType,
        object_handle @ 24: u64,
        object_name @ 32: *const c_char,
    }
    /// A name for what a program is doing at the moment.
    XrDebugUtilsLabelEXT = DEBUG_UTILS_LABEL_EXT, 24 {
        label_name @ 16: *const c_char,
    }
    /// A message.
    XrDebugUtilsMessengerCallbackDataEXT = DEBUG_UTILS_MESSENGER_CALLBACK_DATA_EXT, 72 {
        message_id @ 16: *const c_char,
        function_name @ 24: *const c_char,
        message @ 32: *const c_char,
        object_count @ 40: u32,
        objects @ 48: *mut XrDebugUtilsObjectNameInfoEXT,
        session_label_count @ 56: u32,
        session_labels @ 64: *mut XrDebugUtilsLabelEXT,
    }
    /// Which messages a program wants.
    XrDebugUtilsMessengerCreateInfoEXT = DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT, 48 {
        message_severities @ 16: XrDebugUtilsMessageSeverityFlagsEXT,
        message_types @ 24: XrDebugUtilsMessageTypeFlagsEXT,
        user_callback @ 32: Option<PFN_xrDebugUtilsMessengerCallbackEXT>,
        user_data @ 40: *mut c_void,
    }
    /// Whether the system knows about fingers.
    XrSystemHandTrackingPropertiesEXT = SYSTEM_HAND_TRACKING_PROPERTIES_EXT, 24 {
        supports_hand_tracking @ 16: XrBool32,
    }
    /// Which hand a program wants to follow.
    XrHandTrackerCreateInfoEXT = HAND_TRACKER_CREATE_INFO_EXT, 24 {
        hand @ 16: XrHandEXT,
        hand_joint_set @ 20: XrHandJointSetEXT,
    }
    /// When and relative to what.
    XrHandJointsLocateInfoEXT = HAND_JOINTS_LOCATE_INFO_EXT, 32 {
        base_space @ 16: XrSpace,
        time @ 24: XrTime,
    }
    /// A hand.
    XrHandJointLocationsEXT = HAND_JOINT_LOCATIONS_EXT, 32 {
        is_active @ 16: XrBool32,
        joint_count @ 20: u32,
        joint_locations @ 24: *mut XrHandJointLocationEXT,
    }
    /// How it moves.
    XrHandJointVelocitiesEXT = HAND_JOINT_VELOCITIES_EXT, 32 {
        joint_count @ 16: u32,
        joint_velocities @ 24: *mut XrHandJointVelocityEXT,
    }
    /// With or without a controller in the hand.
    XrHandJointsMotionRangeInfoEXT = HAND_JOINTS_MOTION_RANGE_INFO_EXT, 24 {
        hand_joints_motion_range @ 16: XrHandJointsMotionRangeEXT,
    }
    /// Whether the headset knows that it is worn.
    XrSystemUserPresencePropertiesEXT = SYSTEM_USER_PRESENCE_PROPERTIES_EXT, 24 {
        supports_user_presence @ 16: XrBool32,
    }
    /// What a tracker is called.
    XrViveTrackerPathsHTCX = VIVE_TRACKER_PATHS_HTCX, 32 {
        persistent_path @ 16: XrPath,
        role_path @ 24: XrPath,
    }
}
