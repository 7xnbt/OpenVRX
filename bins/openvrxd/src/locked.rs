//! Whether the PC is locked, for "Pause VR when computer is locked".

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::is_locked;
#[cfg(windows)]
pub use windows::is_locked;
