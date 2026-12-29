//! Other programs' processes: handing textures and fences to them, finding
//! out who started whom, and closing one.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use openvrx_ipc::session::RemoteHandle;
use windows_sys::Win32::Foundation::{DuplicateHandle, BOOL, DUPLICATE_SAME_ACCESS, FILETIME, HANDLE, HWND, LPARAM, WAIT_TIMEOUT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_DUP_HANDLE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowThreadProcessId, IsHungAppWindow, IsWindow, IsWindowVisible, PostMessageW, GW_OWNER, WM_CLOSE,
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
        program_behind(&OwnedHandle::from_raw_handle(process))
    }
}

fn program_behind(process: &OwnedHandle) -> Option<PathBuf> {
    let mut path = vec![0u16; LONGEST_PATH];
    let mut length = LONGEST_PATH as u32;
    // SAFETY: a valid handle, and a buffer as long as the function is told.
    let found = unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length) } != 0;
    found.then(|| OsString::from_wide(&path[..length as usize]).into())
}

/// Tells one window from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WindowNumber(usize);

impl WindowNumber {
    /// Whether it belongs to another window, as a question does, and closes
    /// with that.
    pub fn belongs_to_another(&self) -> bool {
        // SAFETY: plain call; a window that is gone by now has no owner.
        unsafe { !GetWindow(self.0 as HWND, GW_OWNER).is_null() }
    }

    /// Whether its program still looks at what happens to it: not when that
    /// hasn't done so for some seconds.
    pub fn reacts(&self) -> bool {
        // SAFETY: plain calls, which don't wait for the window; one that is
        // gone by now is none.
        unsafe { IsWindow(self.0 as HWND) != 0 && IsHungAppWindow(self.0 as HWND) == 0 }
    }
}

/// Another program's process.  Windows gives its number to nobody else as
/// long as this exists, also after its end: whatever is done to it can't hit
/// a stranger.
#[derive(Debug)]
pub struct RunningProcess {
    pid: u32,
    handle: OwnedHandle,
}

impl RunningProcess {
    /// The process with this number; `None` when there is none, or Windows
    /// doesn't let this process look at it.
    pub fn open(pid: u32) -> Option<Self> {
        const LOOK: u32 = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        // One with more rights than this process can be watched, but not
        // ended.
        [LOOK | PROCESS_TERMINATE, LOOK].into_iter().find_map(|rights| {
            // SAFETY: plain Win32 call; the new handle gets one owner.
            unsafe {
                let handle = OpenProcess(rights, 0, pid);
                (!handle.is_null()).then(|| Self { pid, handle: OwnedHandle::from_raw_handle(handle) })
            }
        })
    }

    /// Its number.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether it has ended.
    pub fn has_ended(&self) -> bool {
        // SAFETY: a valid handle; doesn't wait.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) != WAIT_TIMEOUT }
    }

    /// The program it runs.
    pub fn program(&self) -> Option<PathBuf> {
        program_behind(&self.handle)
    }

    /// When it was started, in Windows' units of 100 ns since 1601.
    fn started(&self) -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: a valid handle, and four structures that outlive the call.
        let read = unsafe { GetProcessTimes(self.handle.as_raw_handle(), &mut created, &mut ended, &mut kernel, &mut user) };
        (read != 0).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
    }

    /// How long ago it was started.
    pub fn age(&self) -> Option<Duration> {
        /// From 1601 to 1970, in the same units.
        const UNIX: u64 = 116_444_736_000_000_000;
        let since_1970 = Duration::from_nanos(self.started()?.checked_sub(UNIX)?.checked_mul(100)?);
        SystemTime::UNIX_EPOCH.elapsed().ok()?.checked_sub(since_1970)
    }

    /// The windows that the user sees of it, also those that belong to
    /// others, such as a question.
    pub fn windows(&self) -> io::Result<BTreeSet<WindowNumber>> {
        struct Search {
            pid: u32,
            found: BTreeSet<WindowNumber>,
        }
        unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
            // SAFETY: the structure below, which nobody else uses meanwhile.
            let search = unsafe { &mut *(search as *mut Search) };
            let mut pid = 0;
            // SAFETY: plain calls; a window that is gone by now is an error
            // they return.
            unsafe {
                GetWindowThreadProcessId(window, &mut pid);
                // Those that are hidden do something else than being a window.
                if pid == search.pid && IsWindowVisible(window) != 0 {
                    search.found.insert(WindowNumber(window as usize));
                }
            }
            1
        }
        if self.has_ended() {
            return Ok(BTreeSet::new());
        }
        let mut search = Search { pid: self.pid, found: BTreeSet::new() };
        // SAFETY: the function above gets the structure it expects, which
        // outlives the call.
        if unsafe { EnumWindows(Some(look), (&raw mut search) as LPARAM) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(search.found)
    }

    /// Ask the windows that the user sees of it, but not `except`, to close,
    /// like Alt+F4 does.  Returns how many there are.  Doesn't wait for them.
    pub fn close_windows(&self, except: &BTreeSet<WindowNumber>) -> io::Result<usize> {
        let (mut asked, mut refused) = (0, None);
        // Windows that belong to others go with them.
        for window in self.windows()?.difference(except).filter(|window| !window.belongs_to_another()) {
            // SAFETY: plain call; a window that is gone by now is an error it
            // returns.
            if unsafe { PostMessageW(window.0 as HWND, WM_CLOSE, 0, 0) } == 0 {
                refused = Some(io::Error::last_os_error());
            } else {
                asked += 1;
            }
        }
        match refused {
            Some(error) if asked == 0 => Err(error),
            _ => Ok(asked),
        }
    }

    /// End it, whatever it is doing.
    pub fn end(&self) -> io::Result<()> {
        // SAFETY: a valid handle.
        if unsafe { TerminateProcess(self.handle.as_raw_handle(), 1) } == 0 && !self.has_ended() {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Most generations that are looked at, in case the list goes in circles.
const GENERATIONS: usize = 64;

/// Who started whom, at one moment.
pub struct Families {
    parents: BTreeMap<u32, u32>,
}

impl Families {
    /// Look at every process there is.  Takes some milliseconds.
    pub fn look() -> io::Result<Self> {
        // SAFETY: plain call; a failure is told by the value checked below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just created, and nobody else has it.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        // SAFETY: a structure of numbers, for which zero is a fine start.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut parents = BTreeMap::new();
        // SAFETY: a valid handle and a structure that says how large it is.
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
        while more != 0 {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        Ok(Self { parents })
    }

    /// Whether one of two processes started the other, directly or through
    /// others that still run, but not through one of `between`.
    pub fn are_related(&self, a: u32, b: u32, between: &[u32]) -> bool {
        self.is_ancestor(a, b, between, started) || self.is_ancestor(b, a, between, started)
    }

    /// Windows keeps the number of a parent that has ended, and somebody else
    /// may have it by now.  That one is younger than the child.
    fn is_ancestor(&self, ancestor: u32, of: u32, between: &[u32], started: impl Fn(u32) -> Option<u64>) -> bool {
        let mut child = of;
        for _ in 0..GENERATIONS {
            let Some(parent) = self.parents.get(&child).copied().filter(|parent| *parent != 0 && *parent != child) else { return false };
            match (started(parent), started(child)) {
                (Some(parent), Some(child)) if parent <= child => {}
                _ => return false,
            }
            if parent == ancestor {
                return true;
            }
            if between.contains(&parent) {
                return false;
            }
            child = parent;
        }
        false
    }
}

fn started(pid: u32) -> Option<u64> {
    RunningProcess::open(pid)?.started()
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

    #[test]
    fn only_those_who_were_there_first_are_ancestors() {
        // 1 started 2, 2 started 3.  4 says that 3 started it, but 3 is
        // younger: the number went to somebody else.
        let families = Families { parents: BTreeMap::from([(1, 0), (2, 1), (3, 2), (4, 3), (5, 9), (6, 7), (7, 6)]) };
        let started = |pid: u32| [(1, 10), (2, 20), (3, 30), (4, 25), (5, 50), (6, 60), (7, 60)].into_iter().find(|(p, _)| *p == pid).map(|(_, at)| at);
        let is = |ancestor, of| families.is_ancestor(ancestor, of, &[], started);
        assert!(is(1, 2) && is(2, 3) && is(1, 3));
        assert!(!is(3, 1) && !is(2, 2), "only in one direction");
        assert!(!is(3, 4) && !is(1, 4));
        assert!(!is(9, 5), "it has ended, and nobody knows anything about it");
        assert!(!is(1, 6), "a circle ends");
        // A game started the runtime (2), which started the next game.
        assert!(!families.is_ancestor(1, 3, &[2], started));
        assert!(families.is_ancestor(1, 2, &[2], started) && families.is_ancestor(2, 3, &[2], started));
    }

    #[test]
    fn a_process_is_known_until_and_after_its_end() {
        let mut child = std::process::Command::new(std::env::var("ComSpec").unwrap())
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let process = RunningProcess::open(child.id()).unwrap();
        assert!(!process.has_ended());
        assert!(process.program().unwrap().ends_with("cmd.exe"));
        let families = Families::look().unwrap();
        assert!(families.are_related(std::process::id(), child.id(), &[]) && families.are_related(child.id(), std::process::id(), &[]));
        process.end().unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1));
        assert!(process.has_ended());
        // Nothing happens to anybody any more.
        process.end().unwrap();
        assert_eq!(process.close_windows(&BTreeSet::new()).unwrap(), 0);
        assert!(RunningProcess::open(0).is_none());
    }
}
