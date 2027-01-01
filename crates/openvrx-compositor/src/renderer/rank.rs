//! Seeing to it that the graphics card does the compositor's work before that of
//! programs: otherwise its pictures wait behind a game's, and come too late.
//!
//! On Windows a device and the whole process have a rank, and the process' can
//! change at any time.  With Vulkan it is settled when the device is made, so
//! there is nothing to give back there.

#[cfg_attr(windows, path = "rank/windows.rs")]
#[cfg_attr(target_os = "linux", path = "rank/linux.rs")]
mod system;

pub use system::{lower, open, report, report_device};

const NOT_FIRST: &str = "the picture may stutter when a game keeps it busy";
