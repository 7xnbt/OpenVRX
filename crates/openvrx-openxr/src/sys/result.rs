//! Result codes.

/// What a function returns: 0 or more when it worked, less when it didn't.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[must_use]
pub struct XrResult(pub i32);

macro_rules! results {
    ($($(#[$doc:meta])* $name:ident = $value:literal,)*) => {
        impl XrResult {
            $($(#[$doc])* pub const $name: Self = Self($value);)*

            /// The name in the specification, when it is known here.
            pub fn name(self) -> Option<&'static str> {
                match self.0 {
                    $($value => Some(concat!("XR_", stringify!($name))),)*
                    _ => None,
                }
            }
        }
    };
}

results! {
    /// It worked.
    SUCCESS = 0,
    /// It took longer than allowed.
    TIMEOUT_EXPIRED = 1,
    /// It worked, but the session is about to end.
    SESSION_LOSS_PENDING = 3,
    /// Nothing has happened.
    EVENT_UNAVAILABLE = 4,
    /// The space has no bounds.
    SPACE_BOUNDS_UNAVAILABLE = 7,
    /// The session has no input focus.
    SESSION_NOT_FOCUSED = 8,
    /// The frame before this one was never ended.
    FRAME_DISCARDED = 9,
    /// The call breaks a rule of the interface.
    ERROR_VALIDATION_FAILURE = -1,
    /// Something went wrong in the runtime.
    ERROR_RUNTIME_FAILURE = -2,
    /// No memory left.
    ERROR_OUT_OF_MEMORY = -3,
    /// The program wants another version of OpenXR.
    ERROR_API_VERSION_UNSUPPORTED = -4,
    /// The object could not be set up.
    ERROR_INITIALIZATION_FAILED = -6,
    /// There is no such function.
    ERROR_FUNCTION_UNSUPPORTED = -7,
    /// The runtime cannot do this.
    ERROR_FEATURE_UNSUPPORTED = -8,
    /// The runtime does not have the extension.
    ERROR_EXTENSION_NOT_PRESENT = -9,
    /// Too many of something.
    ERROR_LIMIT_REACHED = -10,
    /// The buffer is too small.
    ERROR_SIZE_INSUFFICIENT = -11,
    /// The handle is not one of ours, or no longer.
    ERROR_HANDLE_INVALID = -12,
    /// The instance cannot be used any more.
    ERROR_INSTANCE_LOST = -13,
    /// The session runs already.
    ERROR_SESSION_RUNNING = -14,
    /// The session does not run.
    ERROR_SESSION_NOT_RUNNING = -16,
    /// The session cannot be used any more.
    ERROR_SESSION_LOST = -17,
    /// There is no such system.
    ERROR_SYSTEM_INVALID = -18,
    /// There is no such path.
    ERROR_PATH_INVALID = -19,
    /// Too many paths.
    ERROR_PATH_COUNT_EXCEEDED = -20,
    /// That is not how a path is written.
    ERROR_PATH_FORMAT_INVALID = -21,
    /// The path means nothing here.
    ERROR_PATH_UNSUPPORTED = -22,
    /// The layer cannot be shown.
    ERROR_LAYER_INVALID = -23,
    /// Too many layers.
    ERROR_LAYER_LIMIT_EXCEEDED = -24,
    /// The rectangle is outside the image.
    ERROR_SWAPCHAIN_RECT_INVALID = -25,
    /// The format is not one of those on offer.
    ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED = -26,
    /// The action is of another type.
    ERROR_ACTION_TYPE_MISMATCH = -27,
    /// The session is not ready to begin.
    ERROR_SESSION_NOT_READY = -28,
    /// The session was not asked to stop.
    ERROR_SESSION_NOT_STOPPING = -29,
    /// That is not a time.
    ERROR_TIME_INVALID = -30,
    /// There is no such reference space.
    ERROR_REFERENCE_SPACE_UNSUPPORTED = -31,
    /// A file could not be read.
    ERROR_FILE_ACCESS_ERROR = -32,
    /// A file makes no sense.
    ERROR_FILE_CONTENTS_INVALID = -33,
    /// There are no devices of this kind.
    ERROR_FORM_FACTOR_UNSUPPORTED = -34,
    /// No device of this kind is there at the moment.
    ERROR_FORM_FACTOR_UNAVAILABLE = -35,
    /// There is no such API layer.
    ERROR_API_LAYER_NOT_PRESENT = -36,
    /// Another call has to come first.
    ERROR_CALL_ORDER_INVALID = -37,
    /// The graphics device cannot be used.
    ERROR_GRAPHICS_DEVICE_INVALID = -38,
    /// That is not a pose.
    ERROR_POSE_INVALID = -39,
    /// There are fewer than that.
    ERROR_INDEX_OUT_OF_RANGE = -40,
    /// The system has no such view configuration.
    ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED = -41,
    /// The system cannot blend like this.
    ERROR_ENVIRONMENT_BLEND_MODE_UNSUPPORTED = -42,
    /// The name is taken.
    ERROR_NAME_DUPLICATED = -44,
    /// The name is empty or has characters it must not have.
    ERROR_NAME_INVALID = -45,
    /// The action set is not attached to the session.
    ERROR_ACTIONSET_NOT_ATTACHED = -46,
    /// The action set is attached and cannot be changed any more.
    ERROR_ACTIONSETS_ALREADY_ATTACHED = -47,
    /// The name for the user is taken.
    ERROR_LOCALIZED_NAME_DUPLICATED = -48,
    /// The name for the user is empty.
    ERROR_LOCALIZED_NAME_INVALID = -49,
    /// The program did not ask for the graphics requirements.
    ERROR_GRAPHICS_REQUIREMENTS_CALL_MISSING = -50,
    /// The runtime cannot be reached.
    ERROR_RUNTIME_UNAVAILABLE = -51,
    /// The extension needs another one.
    ERROR_EXTENSION_DEPENDENCY_NOT_ENABLED = -1000710001,
    /// The program is not allowed to do this.
    ERROR_PERMISSION_INSUFFICIENT = -1000710000,
    /// The display has no such refresh rate.
    ERROR_DISPLAY_REFRESH_RATE_UNSUPPORTED_FB = -1000101000,
}

impl XrResult {
    /// Whether the call did what it was asked to.
    pub fn succeeded(self) -> bool {
        self.0 >= 0
    }
}

impl std::fmt::Display for XrResult {
    /// As `xrResultToString` writes it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None if self.succeeded() => write!(f, "XR_UNKNOWN_SUCCESS_{}", self.0),
            None => write!(f, "XR_UNKNOWN_FAILURE_{}", self.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_named_like_the_specification_names_them() {
        assert_eq!(XrResult::SUCCESS.to_string(), "XR_SUCCESS");
        assert_eq!(XrResult::ERROR_HANDLE_INVALID.to_string(), "XR_ERROR_HANDLE_INVALID");
        assert_eq!(XrResult(77_777).to_string(), "XR_UNKNOWN_SUCCESS_77777");
        assert_eq!(XrResult(-77_777).to_string(), "XR_UNKNOWN_FAILURE_-77777");
    }
}
