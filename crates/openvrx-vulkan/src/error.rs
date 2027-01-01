//! What can go wrong.

use ash::vk;

/// Why something didn't work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Vulkan refused a call.
    #[error("{what} failed: {}", in_words(*.result))]
    Vulkan {
        /// What was tried.
        what: &'static str,
        /// Its answer.
        result: vk::Result,
    },
    /// This card, its driver or this system can't do it.  The text is for the
    /// user.
    #[error("{0}")]
    Refused(String),
}

/// What everything here returns.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Something this system can't do.
    pub fn refused(why: impl Into<String>) -> Self {
        Self::Refused(why.into())
    }

    /// The device is gone, and with it everything that was made with it.
    pub fn is_lost(&self) -> bool {
        matches!(self, Self::Vulkan { result: vk::Result::ERROR_DEVICE_LOST, .. })
    }

    /// What Vulkan said, if it was Vulkan.
    pub fn result(&self) -> Option<vk::Result> {
        match self {
            Self::Vulkan { result, .. } => Some(*result),
            Self::Refused(_) => None,
        }
    }
}

/// Vulkan's answers that a user may meet.  The others keep their names.
fn in_words(result: vk::Result) -> String {
    let words = match result {
        vk::Result::ERROR_OUT_OF_HOST_MEMORY => "the PC is out of memory",
        vk::Result::ERROR_OUT_OF_DEVICE_MEMORY => "the graphics card is out of memory",
        vk::Result::ERROR_DEVICE_LOST => "the graphics card stopped working or its driver was replaced",
        vk::Result::ERROR_INCOMPATIBLE_DRIVER => "no graphics driver for Vulkan works here",
        vk::Result::ERROR_EXTENSION_NOT_PRESENT => "the graphics driver lacks an extension",
        vk::Result::ERROR_FEATURE_NOT_PRESENT => "the graphics driver lacks a feature",
        vk::Result::ERROR_FORMAT_NOT_SUPPORTED => "the graphics card doesn't have this format",
        vk::Result::ERROR_INVALID_EXTERNAL_HANDLE => "the driver doesn't accept what another program shared",
        vk::Result::TIMEOUT => "it took too long",
        other => return format!("{other:?}"),
    };
    format!("{words} ({result:?})")
}

/// Says what was tried when Vulkan refuses it.
pub trait Tried<T> {
    /// `what` finishes the sentence "... failed".
    fn tried(self, what: &'static str) -> Result<T>;
}

impl<T> Tried<T> for std::result::Result<T, vk::Result> {
    fn tried(self, what: &'static str) -> Result<T> {
        self.map_err(|result| Error::Vulkan { what, result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_say_what_was_tried_and_why_it_failed() {
        let failed: std::result::Result<(), _> = Err(vk::Result::ERROR_DEVICE_LOST);
        let error = failed.tried("handing work to the graphics card").unwrap_err();
        assert!(error.is_lost());
        assert_eq!(
            error.to_string(),
            "handing work to the graphics card failed: the graphics card stopped working or its driver was replaced (ERROR_DEVICE_LOST)"
        );
        assert!(!Error::refused("no").is_lost());
    }
}
