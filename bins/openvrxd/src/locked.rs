//! Whether the PC is locked, for "Pause VR when computer is locked".

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::is_locked;
#[cfg(target_os = "macos")]
pub use macos::is_locked;
#[cfg(windows)]
pub use windows::is_locked;
