//! File descriptors that come from the runtime.

use std::io;
use std::os::fd::OwnedFd;

use openvrx_ipc::session::RemoteHandle;

/// What a texture or a fence of the runtime is in this process.
pub type Handle = OwnedFd;

/// Why [`crate::Session::take_fence`] has none to give.
pub(crate) const NO_FENCE: &str = "OpenVRX can't share its fences with programs on Linux yet";

/// Take possession of what a message of the runtime names.  The runtime
/// doesn't hand out anything yet, so this always fails.
pub fn take(_remote: RemoteHandle) -> io::Result<Handle> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "OpenVRX can't share textures and fences with programs on Linux yet"))
}
