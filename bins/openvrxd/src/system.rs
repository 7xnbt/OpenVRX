//! What the system does for the runtime as a whole: telling it to end, and
//! giving it its turn in time.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use linux::{end_process, notice_ended_children, raise_priority, remove_left_behind, FineTimer, Told};
#[cfg(windows)]
pub use windows::{end_process, raise_priority, FineTimer, Told};
