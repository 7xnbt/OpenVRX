//! The dashboard is a program of its own, so that whatever goes wrong in it
//! can't take the runtime along.  This keeps it running.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use std::path::PathBuf;

#[cfg(target_os = "linux")]
pub use linux::DashboardProcess;
#[cfg(windows)]
pub use windows::DashboardProcess;

/// A program with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Its file.
    pub file: PathBuf,
    /// Its arguments.
    pub arguments: Vec<String>,
}
