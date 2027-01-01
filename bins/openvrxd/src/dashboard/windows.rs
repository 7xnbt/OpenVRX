//! How Windows ends a program together with the one that started it.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Settle what has to be settled before the program starts.
pub(super) fn prepare(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Ends the processes in it when this process ends, however it does.
pub(super) struct Job(HANDLE);

impl Job {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: the structure is plain data for which zeros are valid, and
        // it outlives the call.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let job = Self(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of_val(&limits) as u32;
            let set = SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, std::ptr::from_ref(&limits).cast(), size);
            (set != 0).then_some(job)
        }
    }

    pub(super) fn add(&self, child: &Child) {
        // SAFETY: both handles are valid for the duration of the call.
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            // It still notices by itself when the runtime is gone.
            tracing::debug!(error = %std::io::Error::last_os_error(), "the dashboard isn't in the runtime's job");
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this object alone.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
pub(super) mod testing {
    use std::path::PathBuf;

    use crate::dashboard::Program;

    /// What the shell does with a line.
    pub fn program(line: &str) -> Program {
        let shell = std::env::var_os("ComSpec").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows\System32\cmd.exe".into());
        Program { file: shell, arguments: vec!["/d".into(), "/c".into(), line.into()] }
    }

    /// A line that takes this long.
    pub fn waits(seconds: u32) -> String {
        format!("ping -n {} 127.0.0.1 >nul", seconds + 1)
    }
}
