//! There is no picture on Linux yet and none on macOS, and so no dashboard.

use std::io;

use super::Program;

/// The dashboard's process.  There can't be one.
pub enum DashboardProcess {}

impl DashboardProcess {
    /// Always an error.
    pub fn start(_program: Program, _failed: impl Fn(String) + Send + 'static) -> io::Result<Self> {
        let problem = if cfg!(target_os = "macos") { "it isn't available on macOS" } else { "it isn't available on Linux yet" };
        Err(io::Error::new(io::ErrorKind::Unsupported, problem))
    }

    /// Nothing runs.
    pub fn let_go(&self) {
        match *self {}
    }
}
