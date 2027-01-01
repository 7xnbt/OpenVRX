//! Handles that came from the runtime.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use openvrx_ipc::session::RemoteHandle;
use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_DUP_HANDLE};

/// What a texture or a fence of the runtime is in this process.
pub type Handle = OwnedHandle;
/// What tells the compositor how far the program's graphics card is.
pub type Fence = OwnedHandle;

/// Why [`crate::Session::take_fence`] has none to give.
pub(crate) const NO_FENCE: &str = "the session's fence is in use already";

/// Take possession of a handle from a message of the runtime.
///
/// It usually is a handle of this process already.  When the runtime was not
/// allowed to put it here, because this program runs as administrator, it is
/// fetched from the runtime's process.
pub fn take(remote: RemoteHandle) -> io::Result<OwnedHandle> {
    if remote.handle == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the runtime sent an empty handle"));
    }
    let theirs = remote.handle as HANDLE;
    // SAFETY: plain Win32 calls; every handle made here is owned by exactly
    // one `OwnedHandle`.
    unsafe {
        if remote.pid == GetCurrentProcessId() {
            return Ok(OwnedHandle::from_raw_handle(theirs));
        }
        let process = OpenProcess(PROCESS_DUP_HANDLE, 0, remote.pid);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut ours: HANDLE = std::ptr::null_mut();
        if DuplicateHandle(process.as_raw_handle(), theirs, GetCurrentProcess(), &mut ours, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(ours))
    }
}

/// The same for the session's fence.
pub fn take_fence(remote: RemoteHandle) -> io::Result<Fence> {
    take(remote)
}
