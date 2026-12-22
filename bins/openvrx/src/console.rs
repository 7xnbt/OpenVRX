//! Writing to the terminal the program was started from.
//!
//! Windows gives a program with windows no terminal.  One that was started
//! in a terminal may join it, though; one whose output goes to a file or
//! another program has what it needs already.

use windows_sys::w;
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::Console::{
    AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE,
};

fn is_missing(which: STD_HANDLE) -> bool {
    // SAFETY: only asks.
    let handle = unsafe { GetStdHandle(which) };
    handle.is_null() || handle == INVALID_HANDLE_VALUE
}

/// Join the terminal, if there is one.
pub fn attach() {
    let missing: Vec<STD_HANDLE> = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].into_iter().filter(|which| is_missing(*which)).collect();
    if missing.is_empty() {
        return;
    }
    // SAFETY: plain calls.  The handle stays open as long as the process
    // runs, like every standard handle.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let screen = CreateFileW(w!("CONOUT$"), GENERIC_READ | GENERIC_WRITE, share, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if screen != INVALID_HANDLE_VALUE {
            for which in missing {
                SetStdHandle(which, screen);
            }
        }
    }
}
