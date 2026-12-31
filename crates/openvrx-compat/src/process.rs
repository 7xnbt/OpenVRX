//! Processes of this PC: which there are, whether one still runs, and ending
//! one.  Only what this crate needs.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{list, Identity, Listed, Process};
#[cfg(windows)]
pub use windows::{list, Identity, Listed, Process};
