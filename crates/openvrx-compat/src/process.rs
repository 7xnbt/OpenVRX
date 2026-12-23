//! Processes of this PC: which there are, whether one still runs, and ending
//! one.  Only what this crate needs, on top of the Win32 API.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, BOOL, ERROR_NO_MORE_FILES, FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, STILL_ACTIVE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};

/// How long Windows gets to end a process, in ms.  It takes a moment on a busy
/// PC, longer when a driver still works for the process.
const END_WITHIN: u32 = 2000;

/// A process in the list of all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its number.
    pub pid: u32,
    /// Its program's file name, such as `vrserver.exe`.
    pub name: String,
}

/// All processes, or an error when not all of them could be read.  The list
/// may be out of date by the time it is read.
pub fn list() -> io::Result<Vec<Listed>> {
    // SAFETY: plain call; the handle is closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let handle = Handle(snapshot);
    let mut read = Process32FirstW as unsafe extern "system" fn(HANDLE, *mut PROCESSENTRY32W) -> BOOL;
    entries(|entry| {
        // SAFETY: the snapshot is open and the entry says how big it is.
        let ok = unsafe { read(handle.0, entry) } != 0;
        read = Process32NextW;
        // Asked at once, before another call changes it.
        if ok { Ok(()) } else { Err(io::Error::last_os_error()) }
    })
}

/// Read entries with `next` until it says that there are no more.  Any other
/// error is one of the whole list, and so is an empty list: at least this
/// process is always there.
fn entries(mut next: impl FnMut(&mut PROCESSENTRY32W) -> io::Result<()>) -> io::Result<Vec<Listed>> {
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..unsafe_zeroed() };
    let mut all = Vec::new();
    loop {
        match next(&mut entry) {
            Ok(()) => {
                let length = entry.szExeFile.iter().position(|&unit| unit == 0).unwrap_or(entry.szExeFile.len());
                all.push(Listed { pid: entry.th32ProcessID, name: String::from_utf16_lossy(&entry.szExeFile[..length]) });
            }
            Err(error) if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) => break,
            Err(error) => return Err(error),
        }
    }
    if all.is_empty() {
        return Err(io::Error::other("Windows listed no process at all"));
    }
    Ok(all)
}

/// A zeroed `PROCESSENTRY32W`, which is plain data.
fn unsafe_zeroed() -> PROCESSENTRY32W {
    // SAFETY: the structure has only numbers and arrays of numbers.
    unsafe { std::mem::zeroed() }
}

/// A process told apart from later ones with the same number: Windows gives
/// numbers out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// Its number.
    pub pid: u32,
    /// When it started, in Windows' 100 ns units since 1601.
    pub started: u64,
}

impl Identity {
    /// This process.
    pub fn current() -> Self {
        let pid = std::process::id();
        Self { pid, started: Process::open(pid, false).and_then(|p| p.started()).unwrap_or(0) }
    }

    /// Whether it still runs.  A process that can't be opened counts as
    /// ended: the processes of OpenVRX belong to the user and can be.
    pub fn is_alive(&self) -> bool {
        let Some(process) = Process::open(self.pid, false) else { return false };
        process.is_running() && process.started().is_some_and(|started| started == self.started)
    }
}

/// An open process.
pub struct Process {
    handle: Handle,
    pid: u32,
}

impl Process {
    /// Open it to ask about it, and to end it if `terminate`.
    pub fn open(pid: u32, terminate: bool) -> Option<Self> {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | if terminate { PROCESS_TERMINATE | PROCESS_SYNCHRONIZE } else { 0 };
        // SAFETY: plain call; the handle gets one owner.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then(|| Self { handle: Handle(handle), pid })
    }

    /// Its number.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// When it started.
    pub fn started(&self) -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the handle is open with the right to ask.
        let ok = unsafe { GetProcessTimes(self.handle.0, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
        ok.then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    /// Whether it hasn't ended.
    pub fn is_running(&self) -> bool {
        let mut code = 0;
        // SAFETY: as above.
        let ok = unsafe { GetExitCodeProcess(self.handle.0, &mut code) } != 0;
        ok && code == STILL_ACTIVE as u32
    }

    /// Its program file.
    pub fn program(&self) -> Option<PathBuf> {
        let mut path = vec![0u16; 1024];
        loop {
            let mut length = path.len() as u32;
            // SAFETY: the buffer has `length` units.
            let ok = unsafe { QueryFullProcessImageNameW(self.handle.0, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut length) } != 0;
            if ok {
                return Some(PathBuf::from(OsString::from_wide(&path[..length as usize])));
            }
            if path.len() >= 1 << 15 {
                return None;
            }
            path.resize(path.len() * 2, 0);
        }
    }

    /// End it at once.  It needs to have been opened for that.  Windows only
    /// notes the wish, so this waits a moment for the end: whoever lists the
    /// processes next would take a dying one for one that runs.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is open; 1 is the exit code.
        if unsafe { TerminateProcess(self.handle.0, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle is open with the right to wait.
        if unsafe { WaitForSingleObject(self.handle.0, END_WITHIN) } != WAIT_OBJECT_0 {
            tracing::warn!(pid = self.pid, "a process was told to end and is still ending");
        }
        Ok(())
    }

    /// Ask its visible windows to close, as the close button does.  Returns
    /// how many were asked.
    pub fn close_windows(&self) -> usize {
        struct Search {
            pid: u32,
            windows: Vec<HWND>,
        }
        unsafe extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
            // SAFETY: `data` is the search below, for as long as EnumWindows runs.
            let search = unsafe { &mut *(data as *mut Search) };
            let mut owner = 0;
            // SAFETY: a window that Windows passed.
            unsafe { GetWindowThreadProcessId(window, &mut owner) };
            // SAFETY: as above.
            if owner == search.pid && unsafe { IsWindowVisible(window) } != 0 {
                search.windows.push(window);
            }
            1
        }
        let mut search = Search { pid: self.pid, windows: Vec::new() };
        // SAFETY: the callback only uses the search, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut search as *mut Search as LPARAM) };
        let mut asked = 0;
        for window in search.windows {
            // SAFETY: posting a message to a window that may be gone by now is harmless.
            if unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0 {
                asked += 1;
            }
        }
        asked
    }
}

/// A handle that is closed when it is dropped.
struct Handle(HANDLE);

// SAFETY: a process or snapshot handle may be used and closed from any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_alive_and_listed() {
        let me = Identity::current();
        assert_ne!(me.started, 0);
        assert!(me.is_alive());
        assert!(!Identity { started: me.started + 1, ..me }.is_alive(), "another start time is another process");
        let all = list().unwrap();
        assert!(all.iter().any(|process| process.pid == me.pid));
        let program = Process::open(me.pid, false).unwrap().program().unwrap();
        assert_eq!(program, std::env::current_exe().unwrap());
    }

    #[test]
    fn a_list_that_breaks_off_is_an_error() {
        /// What `list` returns when Windows gives out `count` processes and then this error.
        fn listed(count: u32, error: u32) -> io::Result<usize> {
            let mut given = 0;
            let all = entries(|entry| {
                if given == count {
                    return Err(io::Error::from_raw_os_error(error as i32));
                }
                given += 1;
                entry.th32ProcessID = given;
                Ok(())
            })?;
            Ok(all.len())
        }
        use windows_sys::Win32::Foundation::ERROR_BAD_LENGTH;
        assert_eq!(listed(3, ERROR_NO_MORE_FILES).unwrap(), 3);
        assert_eq!(listed(3, ERROR_BAD_LENGTH).unwrap_err().raw_os_error(), Some(ERROR_BAD_LENGTH as i32), "the rest is missing");
        assert_eq!(listed(0, ERROR_BAD_LENGTH).unwrap_err().raw_os_error(), Some(ERROR_BAD_LENGTH as i32));
        assert!(listed(0, ERROR_NO_MORE_FILES).is_err(), "this process is always there");
    }

    #[test]
    fn an_ended_process_is_not_alive() {
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "exit 0"]).spawn().unwrap();
        let process = Process::open(child.id(), false).unwrap();
        let identity = Identity { pid: child.id(), started: process.started().unwrap() };
        child.wait().unwrap();
        assert!(!process.is_running());
        assert!(!identity.is_alive());
    }

    #[test]
    fn a_process_that_was_ended_is_gone_afterwards() {
        for _ in 0..20 {
            let mut child = std::process::Command::new("cmd.exe").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
            Process::open(child.id(), true).unwrap().terminate().unwrap();
            assert!(child.try_wait().unwrap().is_some(), "it is still ending");
        }
    }
}
