//! The programs that run in VR.
//!
//! [`SessionManager`] sits between three things that don't know each other:
//!
//! ```text
//!   devices (openvrx-core) ──poses, buttons──► shared memory ──► programs
//!                                                  ▲                │
//!   settings, room ────────limits, origins─────────┤          requests (pipe)
//!                                                  │                ▼
//!   compositor ◄──sessions, overlays, textures── SessionManager ◄───┘
//! ```
//!
//! * [`publisher`] writes what the devices do into the block that every
//!   program reads, on the thread it happens on;
//! * [`manager`] answers the requests of programs, decides which of them the
//!   user sees and hears, and applies the limits of their profiles;
//! * [`process`] puts handles into other programs, and ends those that don't
//!   close by themselves.
//!
//! With the feature `testing` there is a [`testing::TestRuntime`], a runtime
//! with a simulated headset and a compositor that shows nothing, for tests of
//! everything on the other side of the pipe.

#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

pub mod manager;
pub mod process;
pub mod publisher;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use manager::{Host, HostResult, Patience, SessionManager};
pub use openvrx_compositor::api::DrawnLine;
pub use publisher::StatePublisher;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Lock a mutex even if a thread panicked while it had it.  One misbehaving
/// request must not stop VR for every other program, and everything these
/// mutexes guard is valid between any two statements.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
