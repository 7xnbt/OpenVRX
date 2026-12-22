//! What a program is told by `xrPollEvent`.

use super::*;

structures! {
    /// Room for any event.
    XrEventDataBuffer = EVENT_DATA_BUFFER, 4016 {
        varying @ 16: [u8; 4000],
    }
    /// The instance will be gone.
    XrEventDataInstanceLossPending = EVENT_DATA_INSTANCE_LOSS_PENDING, 24 {
        loss_time @ 16: XrTime,
    }
    /// The program didn't fetch its events in time.
    XrEventDataEventsLost = EVENT_DATA_EVENTS_LOST, 24 {
        lost_event_count @ 16: u32,
    }
    /// A session is in another state.
    XrEventDataSessionStateChanged = EVENT_DATA_SESSION_STATE_CHANGED, 40 {
        session @ 16: XrSession,
        state @ 24: XrSessionState,
        time @ 32: XrTime,
    }
    /// A reference space is somewhere else from a moment on.
    XrEventDataReferenceSpaceChangePending = EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING, 72 {
        session @ 16: XrSession,
        reference_space_type @ 24: XrReferenceSpaceType,
        change_time @ 32: XrTime,
        pose_valid @ 40: XrBool32,
        pose_in_previous_space @ 44: XrPosef,
    }
    /// The user holds other controllers.
    XrEventDataInteractionProfileChanged = EVENT_DATA_INTERACTION_PROFILE_CHANGED, 24 {
        session @ 16: XrSession,
    }
    /// The visible part of the picture is another one (`XR_KHR_visibility_mask`).
    XrEventDataVisibilityMaskChangedKHR = EVENT_DATA_VISIBILITY_MASK_CHANGED_KHR, 32 {
        session @ 16: XrSession,
        view_configuration_type @ 24: XrViewConfigurationType,
        view_index @ 28: u32,
    }
    /// The display runs at another rate (`XR_FB_display_refresh_rate`).
    XrEventDataDisplayRefreshRateChangedFB = EVENT_DATA_DISPLAY_REFRESH_RATE_CHANGED_FB, 24 {
        from_display_refresh_rate @ 16: f32,
        to_display_refresh_rate @ 20: f32,
    }
    /// The headset was put on or taken off (`XR_EXT_user_presence`).
    XrEventDataUserPresenceChangedEXT = EVENT_DATA_USER_PRESENCE_CHANGED_EXT, 32 {
        session @ 16: XrSession,
        is_user_present @ 24: XrBool32,
    }
    /// A tracker was switched on (`XR_HTCX_vive_tracker_interaction`).
    XrEventDataViveTrackerConnectedHTCX = EVENT_DATA_VIVE_TRACKER_CONNECTED_HTCX, 24 {
        paths @ 16: *mut XrViveTrackerPathsHTCX,
    }
}
