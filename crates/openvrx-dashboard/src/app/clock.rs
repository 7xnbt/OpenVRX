//! The time of day as the user is used to it.

#[cfg_attr(windows, path = "clock/windows.rs")]
#[cfg_attr(target_os = "linux", path = "clock/linux.rs")]
mod system;

pub(super) use system::clock;
