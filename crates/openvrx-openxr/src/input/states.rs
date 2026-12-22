//! What actions say, as of the last `xrSyncActions`.

use super::action_of;
use super::sync::State;
use crate::border::{guard, input, output, truth};
use crate::error::Outcome;
use crate::sys::*;

/// The state a program asks for, and what the call returns.
///
/// # Safety
/// `info` must be null or point to what its type says.
unsafe fn state(session: XrSession, info: *const XrActionStateGetInfo, kind: XrActionType) -> Outcome<(State, XrResult)> {
    let session = session.get()?;
    // SAFETY: passed on to the caller.
    let info = unsafe { input(info, "getInfo") }?;
    let code = session.code()?;
    let action = action_of(&session, info.action)?;
    action.check_kind(kind)?;
    action.check_hand(info.subaction_path, &session.instance.paths)?;
    let state = session.input.with_action(&action, |attached| attached.state(&action, info.subaction_path))?;
    Ok((state, code))
}

/// When an action got its value; 0 for one that isn't active.
fn changed_at(state: &State) -> XrTime {
    XrTime::try_from(state.changed_ns).unwrap_or(XrTime::MAX)
}

/// `xrGetActionStateBoolean`
pub unsafe extern "system" fn boolean(session: XrSession, info: *const XrActionStateGetInfo, data: *mut XrActionStateBoolean) -> XrResult {
    guard("xrGetActionStateBoolean", || {
        // SAFETY: the program passes pointers as the specification says.
        let (data, (state, code)) =
            unsafe { (output(data, "xrGetActionStateBoolean", "state")?, state(session, info, XR_ACTION_TYPE_BOOLEAN_INPUT)?) };
        data.current_state = truth(state.value[0] > 0.5);
        data.changed_since_last_sync = truth(state.changed);
        data.last_change_time = changed_at(&state);
        data.is_active = truth(state.active);
        Ok(code)
    })
}

/// `xrGetActionStateFloat`
pub unsafe extern "system" fn float(session: XrSession, info: *const XrActionStateGetInfo, data: *mut XrActionStateFloat) -> XrResult {
    guard("xrGetActionStateFloat", || {
        // SAFETY: the program passes pointers as the specification says.
        let (data, (state, code)) = unsafe { (output(data, "xrGetActionStateFloat", "state")?, state(session, info, XR_ACTION_TYPE_FLOAT_INPUT)?) };
        data.current_state = state.value[0];
        data.changed_since_last_sync = truth(state.changed);
        data.last_change_time = changed_at(&state);
        data.is_active = truth(state.active);
        Ok(code)
    })
}

/// `xrGetActionStateVector2f`
pub unsafe extern "system" fn vector(session: XrSession, info: *const XrActionStateGetInfo, data: *mut XrActionStateVector2f) -> XrResult {
    guard("xrGetActionStateVector2f", || {
        // SAFETY: the program passes pointers as the specification says.
        let (data, (state, code)) =
            unsafe { (output(data, "xrGetActionStateVector2f", "state")?, state(session, info, XR_ACTION_TYPE_VECTOR2F_INPUT)?) };
        data.current_state = XrVector2f { x: state.value[0], y: state.value[1] };
        data.changed_since_last_sync = truth(state.changed);
        data.last_change_time = changed_at(&state);
        data.is_active = truth(state.active);
        Ok(code)
    })
}

/// `xrGetActionStatePose`
pub unsafe extern "system" fn pose(session: XrSession, info: *const XrActionStateGetInfo, data: *mut XrActionStatePose) -> XrResult {
    guard("xrGetActionStatePose", || {
        // SAFETY: the program passes pointers as the specification says.
        let (data, (state, code)) = unsafe { (output(data, "xrGetActionStatePose", "state")?, state(session, info, XR_ACTION_TYPE_POSE_INPUT)?) };
        data.is_active = truth(state.active);
        Ok(code)
    })
}
