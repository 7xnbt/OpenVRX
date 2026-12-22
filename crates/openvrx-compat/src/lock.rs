//! One process at a time: the app and the runtime both change the same files.

use std::io;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// Held until dropped.
pub struct Locked(HANDLE);

/// Wait for the lock named `name` (in the user's session), at most `longest`.
pub fn lock(name: &str, longest: Duration) -> io::Result<Locked> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a name that ends with a zero; the handle gets one owner.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let milliseconds = u32::try_from(longest.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: the handle is open.
    match unsafe { WaitForSingleObject(handle, milliseconds) } {
        // A process that ended while it held the lock has left nothing half
        // written: every file here is replaced as a whole.
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Locked(handle)),
        _ => {
            // SAFETY: the handle is open and not held.
            unsafe { CloseHandle(handle) };
            Err(io::Error::new(io::ErrorKind::TimedOut, format!("another part of OpenVRX holds {name}")))
        }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: held by this thread, and owned here.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}
