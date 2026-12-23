//! One process at a time: the app and the runtime both change the same files.
//! And a mark that tells the runtime whether the app is open.

use std::io;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW, ReleaseMutex, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE};

/// Held until dropped.
pub struct Locked(HANDLE);

/// Wait for the lock named `name` (in the user's session), at most `longest`.
pub fn lock(name: &str, longest: Duration) -> io::Result<Locked> {
    let handle = named(name)?;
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

/// Open the mutex named `name`, made if there is none.
fn named(name: &str) -> io::Result<HANDLE> {
    let wide = wide(name);
    // SAFETY: a name that ends with a zero; the caller owns the handle.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(handle)
}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(Some(0)).collect()
}

/// Seen by other processes until it is dropped or its process ends, however
/// that happens.
pub struct Mark(HANDLE);

// SAFETY: the handle isn't waited for, and may be closed from any thread.
unsafe impl Send for Mark {}

impl Mark {
    /// Set the mark named `name` (in the user's session).
    pub fn set(name: &str) -> io::Result<Self> {
        named(name).map(Self)
    }

    /// Whether some process has set it.
    pub fn is_set(name: &str) -> bool {
        let wide = wide(name);
        // SAFETY: a name that ends with a zero; the handle is closed below.
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide.as_ptr()) };
        if handle.is_null() {
            // One that can't be opened is there: a process with more rights set it.
            // SAFETY: no preconditions.
            return unsafe { GetLastError() } != ERROR_FILE_NOT_FOUND;
        }
        // SAFETY: the handle is open and owned here.
        unsafe { CloseHandle(handle) };
        true
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here.
        unsafe { CloseHandle(self.0) };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_seen_until_the_last_one_is_gone() {
        let name = format!("Local\\OpenVRX-compat-test-mark-{}", std::process::id());
        assert!(!Mark::is_set(&name));
        let (first, second) = (Mark::set(&name).unwrap(), Mark::set(&name).unwrap());
        assert!(Mark::is_set(&name));
        drop(first);
        assert!(Mark::is_set(&name));
        drop(second);
        assert!(!Mark::is_set(&name));
    }
}
