//! What goes wrong, and who is told.
//!
//! A program only gets a number back.  The sentence that explains it goes to
//! the log of this program, and to the messengers it may have set up with
//! `XR_EXT_debug_utils`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Mutex;

use openvrx_client::ClientError;
use openvrx_ipc::session::AppErrorCode;

use crate::sys::*;
use crate::{debug, lock};

/// A call that didn't work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What the program gets.
    pub code: XrResult,
    /// What happened, for people.
    pub text: Cow<'static, str>,
    /// Programs run into this in normal operation, for example when they try
    /// whether something exists.
    pub expected: bool,
}

/// The result of a call: a code of 0 or more, or a failure.
pub type Outcome<T = XrResult> = Result<T, Failure>;

impl Failure {
    /// A failure and its explanation.
    pub fn new(code: XrResult, text: impl Into<Cow<'static, str>>) -> Self {
        Self { code, text: text.into(), expected: false }
    }

    /// One that isn't worth a line in the log.
    pub fn expected(code: XrResult, text: impl Into<Cow<'static, str>>) -> Self {
        Self { code, text: text.into(), expected: true }
    }

    /// The program broke a rule of the interface.
    pub fn invalid(text: impl Into<Cow<'static, str>>) -> Self {
        Self::new(XrResult::ERROR_VALIDATION_FAILURE, text)
    }

    /// Something failed between this library and the runtime, or on the
    /// graphics card, while a program used its session.
    pub fn runtime(what: &str, error: &ClientError) -> Self {
        let code = match error {
            ClientError::Disconnected(_) | ClientError::NotRunning => XrResult::ERROR_SESSION_LOST,
            ClientError::Refused { code: AppErrorCode::NoSession, .. } => XrResult::ERROR_SESSION_LOST,
            ClientError::Refused { code: AppErrorCode::UnsupportedFormat, .. } => XrResult::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED,
            _ => XrResult::ERROR_RUNTIME_FAILURE,
        };
        Self::new(code, format!("{what}: {error}"))
    }

    /// The same failure with a code that says more about this call.  Which
    /// codes a call may return is part of the interface.
    pub fn with_code(self, code: XrResult) -> Self {
        Self { code, ..self }
    }
}

/// Whether a failure that happened so many times is worth another line.
fn worth_a_line(times: u64) -> bool {
    times <= 3 || 10u64.pow(times.ilog10()) == times
}

/// Tell the log and the program's messengers that `function` failed.  No
/// lock may be held: a messenger calls back into the program.
pub fn report(function: &'static str, failure: &Failure) {
    static TIMES: Mutex<Option<HashMap<(&'static str, XrResult), u64>>> = Mutex::new(None);
    if failure.expected {
        // Loaders and layers ask for hundreds of functions nobody has.
        if failure.code == XrResult::ERROR_FUNCTION_UNSUPPORTED {
            tracing::trace!("{function}: {}: {}", failure.code, failure.text);
        } else {
            tracing::debug!("{function}: {}: {}", failure.code, failure.text);
        }
        return;
    }
    let times = {
        let mut times = lock(&TIMES);
        let times = times.get_or_insert_with(HashMap::new).entry((function, failure.code)).or_insert(0);
        *times += 1;
        *times
    };
    if worth_a_line(times) {
        let again = if times > 3 { format!(" (for the {times}th time)") } else { String::new() };
        tracing::warn!("{function}: {}: {}{again}", failure.code, failure.text);
    }
    let kind = match failure.code {
        // Nothing the program did wrong.
        XrResult::ERROR_RUNTIME_FAILURE
        | XrResult::ERROR_RUNTIME_UNAVAILABLE
        | XrResult::ERROR_INITIALIZATION_FAILED
        | XrResult::ERROR_OUT_OF_MEMORY => XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT,
        _ => XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT,
    };
    debug::tell(XR_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT, kind, function, &failure.code.to_string(), &failure.text);
}

/// Say something the program should know although the call worked.  Once per
/// `what`, because such things tend to happen every frame.
pub fn advise(function: &'static str, what: &'static str, text: &str) {
    static SAID: Mutex<Vec<(&'static str, &'static str)>> = Mutex::new(Vec::new());
    {
        let mut said = lock(&SAID);
        if said.contains(&(function, what)) {
            return;
        }
        said.push((function, what));
    }
    tracing::warn!("{function}: {text}");
    debug::tell(XR_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT, XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT, function, what, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_failure_fills_no_disk() {
        let written: Vec<u64> = (1..=10_000).filter(|n| worth_a_line(*n)).collect();
        assert_eq!(written, [1, 2, 3, 10, 100, 1000, 10_000]);
    }

    #[test]
    fn the_runtimes_refusals_become_codes_a_program_can_act_on() {
        let refused = |code| Failure::runtime("cannot do it", &ClientError::Refused { code, message: "because".into() });
        assert_eq!(refused(AppErrorCode::NoSession).code, XrResult::ERROR_SESSION_LOST);
        assert_eq!(refused(AppErrorCode::UnsupportedFormat).code, XrResult::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
        assert_eq!(refused(AppErrorCode::Internal).text, "cannot do it: because");
        assert_eq!(Failure::runtime("x", &ClientError::Graphics("y".into())).code, XrResult::ERROR_RUNTIME_FAILURE);
        let unavailable = Failure::runtime("x", &ClientError::NotRunning).with_code(XrResult::ERROR_RUNTIME_UNAVAILABLE);
        assert_eq!((unavailable.code, &*unavailable.text), (XrResult::ERROR_RUNTIME_UNAVAILABLE, "x: OpenVRX is not running"));
    }
}
