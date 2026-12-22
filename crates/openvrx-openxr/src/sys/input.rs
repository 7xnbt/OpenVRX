//! Structures for actions and haptics.

use super::*;

plain_structures! {
    /// "This action is done with that input."
    XrActionSuggestedBinding, 16 {
        action @ 0: XrAction,
        binding @ 8: XrPath,
    }
    /// An action set to read, for one hand or for all.
    XrActiveActionSet, 16 {
        action_set @ 0: XrActionSet,
        subaction_path @ 8: XrPath,
    }
    /// Another priority for an active action set.
    XrActiveActionSetPriorityEXT, 16 {
        action_set @ 0: XrActionSet,
        priority_override @ 8: u32,
    }
}

structures! {
    /// A set of actions.
    XrActionSetCreateInfo = ACTION_SET_CREATE_INFO, 216 {
        action_set_name @ 16: [u8; XR_MAX_ACTION_SET_NAME_SIZE],
        localized_action_set_name @ 80: [u8; XR_MAX_LOCALIZED_ACTION_SET_NAME_SIZE],
        priority @ 208: u32,
    }
    /// An action.
    XrActionCreateInfo = ACTION_CREATE_INFO, 224 {
        action_name @ 16: [u8; XR_MAX_ACTION_NAME_SIZE],
        action_type @ 80: XrActionType,
        count_subaction_paths @ 84: u32,
        subaction_paths @ 88: *const XrPath,
        localized_action_name @ 96: [u8; XR_MAX_LOCALIZED_ACTION_NAME_SIZE],
    }
    /// What a program does with one kind of controller.
    XrInteractionProfileSuggestedBinding = INTERACTION_PROFILE_SUGGESTED_BINDING, 40 {
        interaction_profile @ 16: XrPath,
        count_suggested_bindings @ 24: u32,
        suggested_bindings @ 32: *const XrActionSuggestedBinding,
    }
    /// The action sets of a session.
    XrSessionActionSetsAttachInfo = SESSION_ACTION_SETS_ATTACH_INFO, 32 {
        count_action_sets @ 16: u32,
        action_sets @ 24: *const XrActionSet,
    }
    /// Which controller is used.
    XrInteractionProfileState = INTERACTION_PROFILE_STATE, 24 {
        interaction_profile @ 16: XrPath,
    }
    /// Which action, and with which hand.
    XrActionStateGetInfo = ACTION_STATE_GET_INFO, 32 {
        action @ 16: XrAction,
        subaction_path @ 24: XrPath,
    }
    /// A boolean action.
    XrActionStateBoolean = ACTION_STATE_BOOLEAN, 40 {
        current_state @ 16: XrBool32,
        changed_since_last_sync @ 20: XrBool32,
        last_change_time @ 24: XrTime,
        is_active @ 32: XrBool32,
    }
    /// A float action.
    XrActionStateFloat = ACTION_STATE_FLOAT, 40 {
        current_state @ 16: f32,
        changed_since_last_sync @ 20: XrBool32,
        last_change_time @ 24: XrTime,
        is_active @ 32: XrBool32,
    }
    /// A vector action.
    XrActionStateVector2f = ACTION_STATE_VECTOR2F, 48 {
        current_state @ 16: XrVector2f,
        changed_since_last_sync @ 24: XrBool32,
        last_change_time @ 32: XrTime,
        is_active @ 40: XrBool32,
    }
    /// A pose action.
    XrActionStatePose = ACTION_STATE_POSE, 24 {
        is_active @ 16: XrBool32,
    }
    /// Which action sets to read.
    XrActionsSyncInfo = ACTIONS_SYNC_INFO, 32 {
        count_active_action_sets @ 16: u32,
        active_action_sets @ 24: *const XrActiveActionSet,
    }
    /// Other priorities for this time (`XR_EXT_active_action_set_priority`).
    XrActiveActionSetPrioritiesEXT = ACTIVE_ACTION_SET_PRIORITIES_EXT, 32 {
        action_set_priority_count @ 16: u32,
        action_set_priorities @ 24: *const XrActiveActionSetPriorityEXT,
    }
    /// Which output, and of which hand.
    XrHapticActionInfo = HAPTIC_ACTION_INFO, 32 {
        action @ 16: XrAction,
        subaction_path @ 24: XrPath,
    }
    /// A vibration.
    XrHapticVibration = HAPTIC_VIBRATION, 32 {
        duration @ 16: XrDuration,
        frequency @ 24: f32,
        amplitude @ 28: f32,
    }
    /// Which action a program wants to know the inputs of.
    XrBoundSourcesForActionEnumerateInfo = BOUND_SOURCES_FOR_ACTION_ENUMERATE_INFO, 24 {
        action @ 16: XrAction,
    }
    /// Which input a program wants the name of.
    XrInputSourceLocalizedNameGetInfo = INPUT_SOURCE_LOCALIZED_NAME_GET_INFO, 32 {
        source_path @ 16: XrPath,
        which_components @ 24: XrInputSourceLocalizedNameFlags,
    }
}

/// The beginning of everything that can be felt.
pub type XrHapticBaseHeader = XrBaseStructure;
