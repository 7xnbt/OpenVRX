//! The system's side on Windows.

use std::ffi::c_void;
use std::io;
use std::ops::Range;

use windows_sys::Wdk::System::Threading::{NtQueryInformationThread, ThreadQuerySetWin32StartAddress};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Com::{CoDecrementMTAUsage, CoIncrementMTAUsage};
use windows_sys::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Performance::QueryPerformanceCounter;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessTimes, OpenProcess, OpenThread, ProcessPowerThrottling, SetProcessInformation,
    SetThreadPriority, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_LOWEST, THREAD_QUERY_INFORMATION,
};

/// The program that is SteamVR's server.
pub(crate) const STEAMVR_SERVER: &str = "vrserver.exe";
/// The Steam client's program.
pub(crate) const STEAM_CLIENT: &str = "steam.exe";

/// A handle that is closed when it's dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle came from a function that gives it away, and
        // nobody else closes it.
        unsafe { CloseHandle(self.0) };
    }
}

fn snapshot(what: u32) -> io::Result<Owned> {
    // SAFETY: no pointers are involved.
    let handle = unsafe { CreateToolhelp32Snapshot(what, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(Owned(handle))
}

/// Whether a program with this file name is running, whoever started it.
pub(crate) fn program_runs(name: &str) -> io::Result<bool> {
    let snapshot = snapshot(TH32CS_SNAPPROCESS)?;
    // SAFETY: the structure is plain data for which zeros are valid.
    let mut process: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    process.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the handle is a snapshot of processes, and the structure says
    // how large it is.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut process) };
    while more != 0 {
        let end = process.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(process.szExeFile.len());
        if String::from_utf16_lossy(&process.szExeFile[..end]).eq_ignore_ascii_case(name) {
            return Ok(true);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.0, &mut process) };
    }
    Ok(false)
}

/// When the process with this id was started.  Together with its id that is
/// unique; ids alone are used again.  `None` if there is no such process.
pub(crate) fn process_start(id: u32) -> Option<u64> {
    // SAFETY: no pointers are involved.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if handle.is_null() {
        return None;
    }
    let process = Owned(handle);
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the handle allows this question and the places for the answer
    // are ours.
    let answered = unsafe { GetProcessTimes(process.0, &mut created, &mut ended, &mut kernel, &mut user) };
    // An ended process whose handle somebody still holds has an end time.
    let over = ended.dwLowDateTime != 0 || ended.dwHighDateTime != 0;
    (answered != 0 && !over).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// How many threads of this process began in a piece of code at these
/// addresses.
pub(crate) fn threads_started_in(code: &Range<usize>) -> io::Result<usize> {
    let snapshot = snapshot(TH32CS_SNAPTHREAD)?;
    let this_process = std::process::id();
    // SAFETY: the structure is plain data for which zeros are valid.
    let mut thread: THREADENTRY32 = unsafe { std::mem::zeroed() };
    thread.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut count = 0;
    // SAFETY: the handle is a snapshot of threads, and the structure says
    // how large it is.
    let mut more = unsafe { Thread32First(snapshot.0, &mut thread) };
    while more != 0 {
        if thread.th32OwnerProcessID == this_process && thread_start(thread.th32ThreadID).is_some_and(|start| code.contains(&start)) {
            count += 1;
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot.0, &mut thread) };
    }
    Ok(count)
}

/// The address of a thread's first function.  `None` if the thread has ended
/// in the meantime.
fn thread_start(id: u32) -> Option<usize> {
    // SAFETY: no pointers are involved.
    let handle = unsafe { OpenThread(THREAD_QUERY_INFORMATION, 0, id) };
    if handle.is_null() {
        return None;
    }
    let thread = Owned(handle);
    let mut start = 0usize;
    // SAFETY: the answer to this question is one address, and that's the
    // size that's passed along.
    let status = unsafe {
        NtQueryInformationThread(
            thread.0,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    (status >= 0).then_some(start)
}

/// A value of [`clock_ticks`] in nanoseconds of the clock all of OpenVRX's
/// processes share.
pub(crate) use openvrx_core::time::performance_counter_to_ns as ticks_to_ns;

/// The performance counter, by which SteamVR and its drivers tell the time.
pub(crate) fn clock_ticks() -> i64 {
    let mut now = 0;
    // SAFETY: it's a place for the value.  The call can't fail on any
    // Windows that OpenVRX runs on.
    unsafe { QueryPerformanceCounter(&mut now) };
    now
}

/// Windows wakes sleeping threads every 15.6 ms unless a program asks for
/// more.  This asks as long as it exists.
pub(crate) struct FineTimer(bool);

/// Let the calling thread go before those of games: for short work somebody
/// waits for, such as turning a camera picture into colours.  A game that
/// keeps every core busy would hold it up for whole refreshes otherwise.
pub(crate) fn come_first() {
    // SAFETY: a plain call for the current thread.  If it fails, the thread
    // keeps its priority, which only matters on a very busy processor.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
}

/// Let the calling thread go after all others: for work nobody waits for.
pub(crate) fn go_last() {
    // SAFETY: as above; with another priority it only takes a little more of
    // the time of others.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
}

impl FineTimer {
    pub fn start() -> Self {
        // SAFETY: a plain call with a constant.
        let granted = unsafe { timeBeginPeriod(1) } == 0;
        if !granted {
            tracing::warn!("Windows doesn't grant a finer timer; devices may stutter");
        }
        Self(granted)
    }
}

impl Drop for FineTimer {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: it undoes the call in `start`.
            unsafe { timeEndPeriod(1) };
        }
    }
}

/// The state of a thread on which SteamVR's drivers feel at home.  It ends
/// when this is dropped, on the same thread.
pub(crate) struct DriversThreadSetup {
    /// Keeps COM running in this process.
    com: *mut c_void,
}

impl DriversThreadSetup {
    /// Prepare the calling thread.
    pub fn enter() -> Self {
        // COM is there for drivers that expect it, but the thread isn't
        // initialized for it: the driver of Windows Mixed Reality headsets
        // (Oasis) wants to do that itself, for several threads, and takes the
        // process down when it can't.  A driver that wants it for a single
        // thread gets that too.
        let mut com = std::ptr::null_mut();
        // SAFETY: a plain call; its counterpart is in `drop`.
        let result = unsafe { CoIncrementMTAUsage(&mut com) };
        if result < 0 {
            tracing::warn!("COM isn't available to drivers (error {result:#x})");
        }
        // Only means something from Windows 11 on.  There, a program without
        // a window gets a coarse timer whatever it asks for, unless it says
        // that it means it.
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        // SAFETY: the handles of this process and thread need no care, and
        // the structure has the size that's passed along.  None of these
        // calls is needed for drivers to work, so their results don't count.
        unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&raw const state).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            // A missing library is an error for the caller, not a window
            // that waits for somebody to close it.
            SetThreadErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX, std::ptr::null_mut());
        }
        Self { com }
    }
}

impl Drop for DriversThreadSetup {
    fn drop(&mut self) {
        if !self.com.is_null() {
            // SAFETY: it undoes the call in `enter`, once.
            unsafe { CoDecrementMTAUsage(self.com) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_program_runs_and_a_made_up_one_does_not() {
        let this = std::env::current_exe().unwrap();
        let name = this.file_name().unwrap().to_string_lossy().to_uppercase();
        assert!(program_runs(&name).unwrap());
        assert!(!program_runs("openvrx-there-is-no-such-program.exe").unwrap());
    }

    #[test]
    fn a_process_has_one_start_time() {
        let this = process_start(std::process::id()).unwrap();
        assert_eq!(process_start(std::process::id()), Some(this));
        let mut other = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        other.wait().unwrap();
        assert_eq!(process_start(other.id()), None, "it has ended, although its handle is still open");
    }

    #[test]
    fn threads_are_found_by_their_first_function() {
        assert_eq!(threads_started_in(&(0..1)).unwrap(), 0);
        assert!(threads_started_in(&(1..usize::MAX)).unwrap() >= 2, "the test itself runs on one, the harness on another");
    }
}
