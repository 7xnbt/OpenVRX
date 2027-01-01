//! OpenVRX' OpenXR runtime: `openvrx_openxr.dll`, on Linux `libopenvrx_openxr.so`.
//!
//! A program that uses OpenXR talks to the OpenXR loader, and the loader
//! loads the library that the active runtime's manifest names ([`manifest`]).
//! This is that library.  It lives in the program's process and is a thin
//! layer over `openvrx-client`, which talks to the daemon.
//!
//! ```text
//! loader ─► loader.rs ─► table.rs ─► one function per entry of the table
//!                                        │ border.rs: what the program passes
//!                                        │ handles.rs: which object it means
//!                                        ▼
//!  instance.rs  system.rs  session.rs  frame.rs  swapchain.rs  space.rs  views.rs  input/
//!                                        │
//!                                        ▼
//!                                  openvrx-client ─► shared memory, pipe or socket
//! ```
//!
//! # Rules
//!
//! * Nothing here trusts the program: a wrong handle, a null pointer or a
//!   call at the wrong time gets the error the specification names, with a
//!   sentence in the log.  What can't be checked is a pointer that points to
//!   nowhere.
//! * Nothing here has a thread of its own.  The library notices what the
//!   runtime wants when the program calls `xrPollEvent`, `xrWaitFrame` or
//!   `xrSyncActions`, which every program does all the time.
//! * Extensions are offered only when they are implemented ([`extensions`]).
//! * No lock is held while something waits, calls back into the program or
//!   asks the daemon, except where a comment says why it has to be.

mod border;
mod debug;
mod error;
mod events;
pub mod extensions;
mod frame;
mod graphics;
mod handles;
mod hands;
mod input;
mod instance;
mod layers;
mod loader;
pub mod manifest;
mod refresh;
mod session;
mod space;
mod state;
mod swapchain;
pub mod sys;
mod system;
mod table;
mod time;
mod views;

use std::sync::{Mutex, MutexGuard};

pub use loader::{xrNegotiateLoaderRuntimeInterface, API_VERSION};

/// The runtime's name, as programs see it.
pub const RUNTIME_NAME: &str = "OpenVRX";

/// Lock, also after another thread panicked while it held the lock.  Every
/// lock in this crate guards data that is consistent after each statement.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
