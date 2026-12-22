//! Error and result types shared by the whole runtime.
//!
//! Every subsystem converts its local failure modes into [`OpenVrXError`] so a
//! single `Result` flows through the IPC boundary and out to the UI.  Variants
//! are kept coarse on purpose: hardware failures carry the driver/provider id so
//! the diagnostics crate can attribute them, while protocol errors keep the
//! offending request for log correlation.

/// Top level error type for the runtime.
#[derive(Debug, thiserror::Error)]
pub enum OpenVrXError {
    /// A named subsystem failed to start; carries the subsystem id.
    #[error("subsystem `{subsystem}` failed to start: {source}")]
    Startup {
        subsystem: &'static str,
        #[source]
        source: Box<OpenVrXError>,
    },

    /// The requested device (by id or serial) is not present in the registry.
    #[error("device `{0}` not found")]
    DeviceNotFound(String),

    /// The device exists but does not implement the requested interface.
    #[error("device `{device}` does not provide interface `{interface}`")]
    InterfaceNotProvided { device: String, interface: String },

    /// A device provider reported a hardware or transport failure.
    #[error("device provider `{provider}` reported a hardware failure: {message}")]
    Hardware { provider: String, message: String },

    /// A driver (native or built in) failed during load or activation.
    #[error("driver `{driver}` could not be loaded: {message}")]
    DriverLoad { driver: String, message: String },

    /// An API call targeted a runtime that is not in the required state.
    #[error("runtime is in state `{actual}` but `{expected}` was required")]
    InvalidState { actual: String, expected: String },

    /// A value supplied by the caller was out of range or malformed.
    #[error("invalid argument `{0}`")]
    InvalidArgument(String),

    /// The compositor could not present the frame (no GPU, device removed, ...).
    #[error("compositor presentation failed: {0}")]
    Presentation(String),

    /// An IPC session failed or a peer disconnected unexpectedly.
    #[error("ipc failure: {0}")]
    Ipc(String),

    /// Configuration file could not be read, parsed or validated.
    #[error("configuration error: {0}")]
    Config(String),

    /// A request was made against an unimplemented interface.
    ///
    /// This is deliberately *not* silent: unimplemented APIs must fail loudly
    /// with a documented reason rather than return fabricated success.
    #[error("interface `{interface}` is not implemented by this runtime: {reason}")]
    NotImplemented { interface: String, reason: String },

    /// Serialization/de-serialization failure of a protocol message.
    #[error("serialization failure: {0}")]
    Serialization(String),

    /// Catch-all for I/O style failures that cross subsystem boundaries.
    #[error("io failure: {0}")]
    Io(String),
}

/// Convenience alias used throughout the codebase.
pub type OpenResult<T> = Result<T, OpenVrXError>;

impl OpenVrXError {
    /// Wrap an error with the subsystem that produced it.
    pub fn in_subsystem(self, subsystem: &'static str) -> Self {
        OpenVrXError::Startup {
            subsystem,
            source: Box::new(self),
        }
    }

    /// True when this error means "not implemented" (as opposed to broken).
    pub fn is_not_implemented(&self) -> bool {
        matches!(self, OpenVrXError::NotImplemented { .. })
    }

    /// Stable machine readable code for IPC/diagnostics consumers.
    pub fn code(&self) -> &'static str {
        match self {
            OpenVrXError::Startup { .. } => "startup",
            OpenVrXError::DeviceNotFound(_) => "device_not_found",
            OpenVrXError::InterfaceNotProvided { .. } => "interface_not_provided",
            OpenVrXError::Hardware { .. } => "hardware",
            OpenVrXError::DriverLoad { .. } => "driver_load",
            OpenVrXError::InvalidState { .. } => "invalid_state",
            OpenVrXError::InvalidArgument(_) => "invalid_argument",
            OpenVrXError::Presentation(_) => "presentation",
            OpenVrXError::Ipc(_) => "ipc",
            OpenVrXError::Config(_) => "config",
            OpenVrXError::NotImplemented { .. } => "not_implemented",
            OpenVrXError::Serialization(_) => "serialization",
            OpenVrXError::Io(_) => "io",
        }
    }
}

impl From<std::io::Error> for OpenVrXError {
    fn from(err: std::io::Error) -> Self {
        OpenVrXError::Io(err.to_string())
    }
}

impl From<serde_json::Error> for OpenVrXError {
    fn from(err: serde_json::Error) -> Self {
        OpenVrXError::Serialization(err.to_string())
    }
}

#[allow(dead_code)]
fn assert_send_sync() {
    fn is_send_sync<T: Send + Sync>() {}
    is_send_sync::<OpenVrXError>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_subsystem_context() {
        let err = OpenVrXError::DeviceNotFound("SN-1".into()).in_subsystem("lighthouse");
        let text = err.to_string();
        assert!(text.contains("lighthouse"), "{text}");
        assert!(text.contains("SN-1"), "{text}");
    }

    #[test]
    fn not_implemented_is_distinguishable() {
        let err = OpenVrXError::NotImplemented {
            interface: "IVROverlay".into(),
            reason: "roadmap item".into(),
        };
        assert!(err.is_not_implemented());
        assert_eq!(err.code(), "not_implemented");
        assert!(!OpenVrXError::Ipc("x".into()).is_not_implemented());
    }

    #[test]
    fn every_variant_has_a_stable_code() {
        let errors = [
            OpenVrXError::DeviceNotFound("d".into()),
            OpenVrXError::Hardware {
                provider: "p".into(),
                message: "m".into(),
            },
            OpenVrXError::InvalidArgument("a".into()),
        ];
        for err in errors {
            let code = err.code();
            assert_eq!(code, code.to_ascii_lowercase());
        }
    }

    #[test]
    fn io_errors_convert() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        let err: OpenVrXError = io.into();
        assert_eq!(err.code(), "io");
        assert!(err.to_string().contains("missing"));
    }

    #[test]
    fn serialization_errors_convert() {
        let json_err = serde_json::from_str::<i32>("nope").unwrap_err();
        let err: OpenVrXError = json_err.into();
        assert_eq!(err.code(), "serialization");
    }
}