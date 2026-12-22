//! Handing textures and fences to another program.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;

use openvrx_ipc::session::RemoteHandle;
use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Longest path Windows has.
const LONGEST_PATH: usize = 32_768;

/// Full path of the program a process runs; `None` when it has ended, or
/// Windows doesn't tell.
pub fn program_of(pid: u32) -> Option<PathBuf> {
    // SAFETY: plain Win32 calls; the handle gets one owner, and the buffer is
    // as long as the function is told.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut path = vec![0u16; LONGEST_PATH];
        let mut length = LONGEST_PATH as u32;
        let found = QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length) != 0;
        found.then(|| OsString::from_wide(&path[..length as usize]).into())
    }
}

/// A program that gets handles.
pub struct ClientProcess {
    pid: u32,
    /// `None` when Windows doesn't let this process put handles into it.
    process: Option<OwnedHandle>,
}

impl ClientProcess {
    /// The program with this process id.
    pub fn open(pid: u32) -> Self {
        // SAFETY: plain Win32 call; the new handle gets one owner.
        let process = unsafe {
            let handle = OpenProcess(PROCESS_DUP_HANDLE, 0, pid);
            (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
        };
        if process.is_none() {
            tracing::debug!(pid, error = %std::io::Error::last_os_error(), "the program has to fetch its handles itself");
        }
        Self { pid, process }
    }

    /// Give the program a copy of `handle`, or tell it where to get one.
    /// Until it has done that, the original must stay open.
    pub fn pass(&self, handle: u64) -> RemoteHandle {
        if let Some(process) = &self.process {
            let mut theirs: HANDLE = std::ptr::null_mut();
            // SAFETY: plain Win32 call; the handle that is made belongs to
            // the other process.
            let passed = unsafe {
                DuplicateHandle(GetCurrentProcess(), handle as HANDLE, process.as_raw_handle(), &mut theirs, 0, 0, DUPLICATE_SAME_ACCESS)
            };
            if passed != 0 {
                return RemoteHandle { pid: self.pid, handle: theirs as u64 };
            }
            tracing::warn!(pid = self.pid, error = %std::io::Error::last_os_error(), "a handle could not be passed on");
        }
        RemoteHandle { pid: std::process::id(), handle }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_has_a_program() {
        assert_eq!(program_of(std::process::id()), std::env::current_exe().ok());
        assert_eq!(program_of(0), None, "the idle process has none");
    }
}
