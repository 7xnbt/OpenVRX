//! What programs do with actions.

use openvrx_openxr::sys::*;

use crate::app::App;
use crate::call;
use crate::xr::{fixed, list, long_text, ok};

/// Both hands.
pub const HANDS: [&str; 2] = ["/user/hand/left", "/user/hand/right"];

/// What an action says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Said<T> {
    /// What it is.
    pub value: T,
    /// Whether it was something else before.
    pub changed: bool,
    /// When it became what it is.
    pub since: XrTime,
    /// Whether there is anything that does it.
    pub active: bool,
}

impl App {
    /// The paths of both hands.
    pub fn hands(&self) -> [XrPath; 2] {
        HANDS.map(|hand| self.path(hand))
    }

    /// Create an action set, or fail to.
    pub fn try_action_set(&self, name: &str, label: &str, priority: u32) -> Result<XrActionSet, XrResult> {
        let info = XrActionSetCreateInfo { action_set_name: fixed(name), localized_action_set_name: fixed(label), priority, ..Default::default() };
        let mut set = XrActionSet::NULL;
        match call!(self.xr.xrCreateActionSet(self.instance, &info, &mut set)) {
            XrResult::SUCCESS => Ok(set),
            error => Err(error),
        }
    }

    /// Create an action set.
    #[track_caller]
    pub fn action_set(&self, name: &str, priority: u32) -> XrActionSet {
        self.try_action_set(name, name, priority).expect("an action set")
    }

    /// Create an action, or fail to.
    pub fn try_action(&self, set: XrActionSet, name: &str, label: &str, kind: XrActionType, hands: &[XrPath]) -> Result<XrAction, XrResult> {
        let info = XrActionCreateInfo {
            action_name: fixed(name),
            action_type: kind,
            count_subaction_paths: hands.len() as u32,
            subaction_paths: hands.as_ptr(),
            localized_action_name: fixed(label),
            ..Default::default()
        };
        let mut action = XrAction::NULL;
        match call!(self.xr.xrCreateAction(set, &info, &mut action)) {
            XrResult::SUCCESS => Ok(action),
            error => Err(error),
        }
    }

    /// Create an action that tells the hands apart.
    #[track_caller]
    pub fn action(&self, set: XrActionSet, name: &str, kind: XrActionType) -> XrAction {
        self.try_action(set, name, name, kind, &self.hands()).expect("an action")
    }

    /// Suggest bindings for a profile.  Paths that don't begin with `/` are
    /// meant for both hands.
    pub fn suggest(&self, profile: &str, bindings: &[(XrAction, &str)]) -> XrResult {
        let mut all = Vec::new();
        for (action, path) in bindings {
            if path.starts_with('/') {
                all.push(XrActionSuggestedBinding { action: *action, binding: self.path(path) });
            } else {
                all.extend(HANDS.map(|hand| XrActionSuggestedBinding { action: *action, binding: self.path(&format!("{hand}/{path}")) }));
            }
        }
        let info = XrInteractionProfileSuggestedBinding {
            interaction_profile: self.path(&format!("/interaction_profiles/{profile}")),
            count_suggested_bindings: all.len() as u32,
            suggested_bindings: all.as_ptr(),
            ..Default::default()
        };
        call!(self.xr.xrSuggestInteractionProfileBindings(self.instance, &info))
    }

    /// Attach action sets to the session.
    pub fn attach(&self, sets: &[XrActionSet]) -> XrResult {
        let info = XrSessionActionSetsAttachInfo { count_action_sets: sets.len() as u32, action_sets: sets.as_ptr(), ..Default::default() };
        call!(self.xr.xrAttachSessionActionSets(self.session, &info))
    }

    /// Read what the user does, for these sets and hands.
    pub fn sync_for(&self, sets: &[(XrActionSet, XrPath)]) -> XrResult {
        let active =
            |(action_set, subaction_path): &(XrActionSet, XrPath)| XrActiveActionSet { action_set: *action_set, subaction_path: *subaction_path };
        let sets: Vec<_> = sets.iter().map(active).collect();
        let info = XrActionsSyncInfo { count_active_action_sets: sets.len() as u32, active_action_sets: sets.as_ptr(), ..Default::default() };
        call!(self.xr.xrSyncActions(self.session, &info))
    }

    /// Read what the user does, for both hands.
    pub fn sync(&self, sets: &[XrActionSet]) -> XrResult {
        self.sync_for(&sets.iter().map(|set| (*set, XR_NULL_PATH)).collect::<Vec<_>>())
    }

    fn state_of(&self, action: XrAction, hand: XrPath) -> XrActionStateGetInfo {
        XrActionStateGetInfo { action, subaction_path: hand, ..Default::default() }
    }

    /// What a button says.
    #[track_caller]
    pub fn boolean(&self, action: XrAction, hand: XrPath) -> Said<bool> {
        let (info, mut state) = (self.state_of(action, hand), XrActionStateBoolean::default());
        ok(call!(self.xr.xrGetActionStateBoolean(self.session, &info, &mut state)));
        Said {
            value: state.current_state == XR_TRUE,
            changed: state.changed_since_last_sync == XR_TRUE,
            since: state.last_change_time,
            active: state.is_active == XR_TRUE,
        }
    }

    /// What a trigger says.
    #[track_caller]
    pub fn number(&self, action: XrAction, hand: XrPath) -> Said<f32> {
        let (info, mut state) = (self.state_of(action, hand), XrActionStateFloat::default());
        ok(call!(self.xr.xrGetActionStateFloat(self.session, &info, &mut state)));
        Said {
            value: state.current_state,
            changed: state.changed_since_last_sync == XR_TRUE,
            since: state.last_change_time,
            active: state.is_active == XR_TRUE,
        }
    }

    /// What a stick says.
    #[track_caller]
    pub fn vector(&self, action: XrAction, hand: XrPath) -> Said<[f32; 2]> {
        let (info, mut state) = (self.state_of(action, hand), XrActionStateVector2f::default());
        ok(call!(self.xr.xrGetActionStateVector2f(self.session, &info, &mut state)));
        Said {
            value: [state.current_state.x, state.current_state.y],
            changed: state.changed_since_last_sync == XR_TRUE,
            since: state.last_change_time,
            active: state.is_active == XR_TRUE,
        }
    }

    /// Whether there is something that has this pose.
    #[track_caller]
    pub fn has_pose(&self, action: XrAction, hand: XrPath) -> bool {
        let (info, mut state) = (self.state_of(action, hand), XrActionStatePose::default());
        ok(call!(self.xr.xrGetActionStatePose(self.session, &info, &mut state)));
        state.is_active == XR_TRUE
    }

    /// The space of a pose action.
    #[track_caller]
    pub fn action_space(&self, action: XrAction, hand: XrPath, pose: XrPosef) -> XrSpace {
        let info = XrActionSpaceCreateInfo { action, subaction_path: hand, pose_in_action_space: pose, ..Default::default() };
        let mut space = XrSpace::NULL;
        ok(call!(self.xr.xrCreateActionSpace(self.session, &info, &mut space)));
        space
    }

    /// The profile in use for somebody, without what all of them begin with.
    #[track_caller]
    pub fn profile(&self, user: XrPath) -> Option<String> {
        let mut state = XrInteractionProfileState::default();
        ok(call!(self.xr.xrGetCurrentInteractionProfile(self.session, user, &mut state)));
        let text = (state.interaction_profile != XR_NULL_PATH).then(|| self.path_text(state.interaction_profile))?;
        Some(text.strip_prefix("/interaction_profiles/").expect("an interaction profile").to_owned())
    }

    /// Have an action vibrate for a duration with a frequency and a strength.
    pub fn vibrate(&self, action: XrAction, hand: XrPath, (duration, frequency, amplitude): (XrDuration, f32, f32)) -> XrResult {
        let info = XrHapticActionInfo { action, subaction_path: hand, ..Default::default() };
        let vibration = XrHapticVibration { duration, frequency, amplitude, ..Default::default() };
        call!(self.xr.xrApplyHapticFeedback(self.session, &info, (&raw const vibration).cast()))
    }

    /// Have it stop.
    pub fn hold_still(&self, action: XrAction, hand: XrPath) -> XrResult {
        let info = XrHapticActionInfo { action, subaction_path: hand, ..Default::default() };
        call!(self.xr.xrStopHapticFeedback(self.session, &info))
    }

    /// The inputs that do an action.
    #[track_caller]
    pub fn sources(&self, action: XrAction) -> Vec<XrPath> {
        let info = XrBoundSourcesForActionEnumerateInfo { action, ..Default::default() };
        list(XR_NULL_PATH, |capacity, count, room| call!(self.xr.xrEnumerateBoundSourcesForAction(self.session, &info, capacity, count, room)))
    }

    /// What to call an input.
    #[track_caller]
    pub fn source_name(&self, source: XrPath, which: XrInputSourceLocalizedNameFlags) -> String {
        let info = XrInputSourceLocalizedNameGetInfo { source_path: source, which_components: which, ..Default::default() };
        long_text(|capacity, count, room| call!(self.xr.xrGetInputSourceLocalizedName(self.session, &info, capacity, count, room)))
    }
}
