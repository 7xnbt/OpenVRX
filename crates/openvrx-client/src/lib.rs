//! The application side of OpenVRX.
//!
//! This library lives inside somebody else's program: the OpenVR and OpenXR
//! libraries that games load are thin layers over it.  That sets the rules
//! for everything in here:
//!
//! * no async runtime and no threads of its own; calls block at most as long
//!   as their documentation says.  (On Linux a program that draws has one
//!   thread that waits for its graphics card: see [`handles::Fence`]);
//! * nothing panics on purpose, and what a program or the runtime may get
//!   wrong comes back as a [`ClientError`];
//! * what happens every frame goes through shared memory and takes
//!   microseconds; only setting things up uses the pipe.
//!
//! The way through it:
//!
//! 1. [`RuntimeLink::connect`] finds (or starts) the runtime.  That is all a
//!    program needs that only reads devices.
//! 2. [`RuntimeLink::open_session`] makes it one that draws, and gives it a
//!    [`Session`].
//! 3. A [`graphics::GraphicsDevice`] for the program's graphics API opens the
//!    textures of a [`Swapchain`].
//! 4. Every frame: [`Session::wait_frame`], [`Session::begin_frame`], poses
//!    from [`RuntimeLink::device_pose`] and views from [`ViewSetup`], then
//!    [`Session::submit`].
//!
//! Coordinates that the program sees are converted by a [`TrackingSpace`],
//! which is also where the world scale comes in.

#![cfg(any(windows, target_os = "linux"))]

pub mod connection;
pub mod foveation;
pub mod graphics;
#[cfg_attr(target_os = "linux", path = "handles/linux.rs")]
pub mod handles;
pub mod identity;
pub mod inputs;
#[cfg_attr(target_os = "linux", path = "library/linux.rs")]
pub mod library;
pub mod log;
pub mod mask;
#[cfg_attr(target_os = "linux", path = "pipe/linux.rs")]
pub mod pipe;
#[cfg_attr(target_os = "linux", path = "power/linux.rs")]
pub mod power;
pub mod runtime;
pub mod session;
pub mod space;
pub mod swapchain;
pub mod views;

pub use connection::Connection;
pub use identity::AppIdentity;
pub use inputs::Inputs;
pub use runtime::{ConnectOptions, RuntimeLink};
pub use session::{Overlay, Session};
pub use space::{Space, TrackingSpace};
pub use swapchain::Swapchain;
pub use views::ViewSetup;

use openvrx_ipc::session::AppErrorCode;

/// Why something didn't work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    /// No runtime is running, and none was to be started.
    #[error("OpenVRX is not running")]
    NotRunning,
    /// The runtime could not be started.
    #[error("OpenVRX could not be started: {0}")]
    StartFailed(String),
    /// The runtime ended, or the connection to it broke.
    #[error("the connection to OpenVRX was lost: {0}")]
    Disconnected(String),
    /// The runtime is another version than this library.
    #[error("{0}")]
    Incompatible(String),
    /// The runtime said no.
    #[error("{message}")]
    Refused {
        /// Kind of failure.
        code: AppErrorCode,
        /// For the log.
        message: String,
    },
    /// The graphics device could not do it.
    #[error("{0}")]
    Graphics(String),
    /// It took longer than allowed.
    #[error("OpenVRX did not answer in time")]
    Timeout,
}

impl ClientError {
    /// The runtime's code, when it was the runtime that refused.
    pub fn code(&self) -> Option<AppErrorCode> {
        match self {
            ClientError::Refused { code, .. } => Some(*code),
            _ => None,
        }
    }
}
