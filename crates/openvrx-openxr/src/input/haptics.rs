//! What the user feels.

use openvrx_client::ClientError;
use openvrx_core::components::HapticEvent;
use openvrx_ipc::session::AppErrorCode;

use super::action_of;
use super::sources::Source;
use crate::border::{guard, input};
use crate::error::{Failure, Outcome};
use crate::sys::*;

/// A vibration as drivers want it.
fn event(vibration: &XrHapticVibration) -> Outcome<HapticEvent> {
    let XrHapticVibration { duration, frequency, amplitude, .. } = *vibration;
    if !frequency.is_finite() || !amplitude.is_finite() {
        return Err(Failure::invalid(format!("a vibration with the amplitude {amplitude} and the frequency {frequency}")));
    }
    Ok(HapticEvent {
        // The shortest one is -1 here and 0 there.
        duration_secs: if duration > 0 { (duration as f64 / 1e9) as f32 } else { 0.0 },
        frequency_hz: frequency.max(0.0),
        amplitude: amplitude.clamp(0.0, 1.0),
    })
}

/// Have all motors of an action do something.
///
/// # Safety
/// `info` must be null or point to what its type says.
unsafe fn send(session: XrSession, info: *const XrHapticActionInfo, event: HapticEvent) -> Outcome {
    let session = session.get()?;
    // SAFETY: passed on to the caller.
    let info = unsafe { input(info, "hapticActionInfo") }?;
    let code = session.code()?;
    let action = action_of(&session, info.action)?;
    action.check_kind(XR_ACTION_TYPE_VIBRATION_OUTPUT)?;
    action.check_hand(info.subaction_path, &session.instance.paths)?;
    // The daemon is asked without holding the lock.
    let motors: Vec<(u32, u32)> = session.input.with_action(&action, |attached| {
        let motor = |binding: &super::plan::Binding| match binding.source {
            Source::Motor(component) => Some((attached.holder(binding).device, component as u32)),
            _ => None,
        };
        attached.bindings(&action, info.subaction_path).filter_map(motor).collect()
    })?;
    if code != XrResult::SUCCESS {
        return Ok(code);
    }
    if !session.life().is_focused() {
        return Ok(XrResult::SESSION_NOT_FOCUSED);
    }
    for (device, component) in motors {
        match session.link().trigger_haptic(device, Some(component), event) {
            Ok(()) => {}
            // A controller that was switched off just now, or one that has no
            // motor although its driver says so.  Programs needn't care.
            Err(ClientError::Refused { code: AppErrorCode::NotFound, message }) => tracing::debug!(device, message, "nothing vibrates"),
            Err(error) => return Err(Failure::runtime("the controller can't vibrate", &error)),
        }
    }
    Ok(code)
}

/// `xrApplyHapticFeedback`
pub unsafe extern "system" fn apply(session: XrSession, info: *const XrHapticActionInfo, feedback: *const XrHapticBaseHeader) -> XrResult {
    guard("xrApplyHapticFeedback", || {
        // SAFETY: the program passes pointers as the specification says.
        // Vibrations are the only kind of feedback there is without further
        // extensions.
        unsafe {
            let vibration = input(feedback.cast::<XrHapticVibration>(), "hapticFeedback")?;
            send(session, info, event(vibration)?)
        }
    })
}

/// `xrStopHapticFeedback`
pub unsafe extern "system" fn stop(session: XrSession, info: *const XrHapticActionInfo) -> XrResult {
    guard("xrStopHapticFeedback", || {
        // A new vibration takes the place of the old one.
        let nothing = HapticEvent { duration_secs: 0.0, frequency_hz: 0.0, amplitude: 0.0 };
        // SAFETY: the program passes pointers as the specification says.
        unsafe { send(session, info, nothing) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibrations_are_what_drivers_understand() {
        let of = |duration, frequency, amplitude| event(&XrHapticVibration { duration, frequency, amplitude, ..Default::default() });
        let expected = |duration_secs, frequency_hz, amplitude| Ok(HapticEvent { duration_secs, frequency_hz, amplitude });
        assert_eq!(of(250_000_000, 160.0, 0.5), expected(0.25, 160.0, 0.5));
        assert_eq!(of(XR_MIN_HAPTIC_DURATION, XR_FREQUENCY_UNSPECIFIED, 7.0), expected(0.0, 0.0, 1.0));
        assert_eq!(of(1, 0.0, f32::NAN).unwrap_err().code, XrResult::ERROR_VALIDATION_FAILURE);
    }
}
