//! What can go wrong with the list of applications.

use std::io;
use std::path::PathBuf;

use openvrx_ipc::session::AppErrorCode;

/// Why something didn't work, in words for the user.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// No application has this key.
    #[error("There is no application {key}.")]
    UnknownKey {
        /// The key.
        key: String,
    },
    /// The manifest isn't registered.
    #[error("The manifest {} isn't registered.", path.display())]
    UnknownManifest {
        /// The manifest.
        path: PathBuf,
    },
    /// The manifest is missing, can't be read or describes nothing usable.
    #[error("The manifest {} can't be used: {reason}", path.display())]
    BrokenManifest {
        /// The manifest.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The application is known, but it can't be started.
    #[error("{name} can't be started. {reason}")]
    CannotStart {
        /// Its name.
        name: String,
        /// Why not, as a sentence.
        reason: String,
    },
    /// Another application has the key.
    #[error("There already is another application {key}.")]
    KeyTaken {
        /// The key.
        key: String,
    },
    /// OpenVRX has no way to do this.
    #[error("{0}")]
    NotSupported(String),
    /// The request makes no sense for this application.
    #[error("{0}")]
    Invalid(String),
    /// The change couldn't be written, and wasn't made.
    #[error("OpenVRX's list of applications can't be saved: {0}")]
    NotSaved(#[from] io::Error),
}

impl AppError {
    /// How the runtime tells a program about it.
    pub fn code(&self) -> AppErrorCode {
        match self {
            AppError::UnknownKey { .. } | AppError::UnknownManifest { .. } => AppErrorCode::NotFound,
            AppError::BrokenManifest { .. } | AppError::Invalid(_) => AppErrorCode::Invalid,
            AppError::KeyTaken { .. } => AppErrorCode::AlreadyExists,
            AppError::NotSupported(_) => AppErrorCode::NotImplemented,
            AppError::CannotStart { .. } | AppError::NotSaved(_) => AppErrorCode::Internal,
        }
    }
}
