//! There is no picture on Linux yet, and so no dashboard.

use std::io;

use super::Program;

/// The dashboard's process.  There can't be one.
pub enum DashboardProcess {}

impl DashboardProcess {
    /// Always an error.
    pub fn start(_program: Program, _failed: impl Fn(String) + Send + 'static) -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "it isn't available on Linux yet"))
    }

    /// Nothing runs.
    pub fn let_go(&self) {
        match *self {}
    }
}
