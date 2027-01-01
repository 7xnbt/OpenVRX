//! What comes from the runtime as a file descriptor.

use std::io;
use std::time::Duration;

use openvrx_ipc::descriptors::{self, Contents};
use openvrx_ipc::finished::Finished;
use openvrx_ipc::protocol::{endpoint, Endpoint};
use openvrx_ipc::session::RemoteHandle;

/// How long the runtime may take to pass one on.
const PATIENCE: Duration = Duration::from_secs(5);

/// What a texture of the runtime is in this process: a descriptor, and what
/// the compositor says about it.
pub type Handle = Contents;

/// What tells the compositor how far the program's graphics card is: a number
/// in shared memory.
#[derive(Debug)]
pub struct Fence(Finished);

impl Fence {
    /// The same one once more.
    pub fn try_clone(&self) -> io::Result<Self> {
        Finished::open(self.0.descriptor()?).map(Self)
    }

    /// The number behind it.
    pub fn into_number(self) -> Finished {
        self.0
    }
}

/// Why [`crate::Session::take_fence`] has none to give.
pub(crate) const NO_FENCE: &str = "the session's fence is in use already, or the runtime has none because it can't use the graphics card";

/// Take possession of what a message of the runtime names.  That works once.
pub fn take(remote: RemoteHandle) -> io::Result<Handle> {
    let Endpoint::Unix(socket) = endpoint() else {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "the runtime can only pass on descriptors over a socket of this PC"));
    };
    descriptors::fetch(&socket, remote, PATIENCE)
}

/// The same for the session's fence.
pub fn take_fence(remote: RemoteHandle) -> io::Result<Fence> {
    Finished::open(take(remote)?.descriptor).map(Fence)
}
