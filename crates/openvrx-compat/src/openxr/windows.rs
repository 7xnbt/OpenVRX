//! Changing the OpenXR runtime on Windows, in a process with administrator
//! rights.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use openvrx_apps::RuntimeFiles;
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::COMMAND;

/// How long the user may take to answer Windows' question.
const LONGEST: Duration = Duration::from_secs(120);

/// Start `program` with administrator rights to make OpenVRX the OpenXR
/// runtime (`on`) or to put back the one before, and wait for it.  Windows
/// asks the user first.  The error says what went wrong, for the user.
pub fn change_as_administrator(program: &Path, on: bool, files: &RuntimeFiles, data: &Path) -> Result<(), String> {
    let quote = |path: &Path| format!("\"{}\"", path.display());
    let parameters = format!(
        "compat {COMMAND} {} --manifest {} --data {}",
        if on { "on" } else { "off" },
        quote(&files.openxr_manifest),
        quote(data)
    );
    let wide = |text: &OsStr| -> Vec<u16> { text.encode_wide().chain(Some(0)).collect() };
    let (verb, file, parameters) = (wide(OsStr::new("runas")), wide(program.as_os_str()), wide(OsStr::new(&parameters)));
    // SAFETY: plain data; the zeroed parts are optional.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: the texts end with a zero and outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        // ERROR_CANCELLED: the user said no.
        if error.raw_os_error() == Some(1223) {
            return Err("The change was cancelled.".into());
        }
        return Err(format!("{} can't be started with administrator rights: {error}", program.display()));
    }
    if info.hProcess.is_null() {
        return Err("Windows didn't say whether the change was made.".into());
    }
    // SAFETY: the process handle is open and owned here.
    let code = unsafe {
        let waited = WaitForSingleObject(info.hProcess, LONGEST.as_millis() as u32);
        let mut code = u32::MAX;
        let known = waited == WAIT_OBJECT_0 && GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        known.then_some(code)
    };
    match code {
        Some(0) => Ok(()),
        Some(code) => Err(format!("The change didn't work (code {code}); OpenVRX's log has the reason.")),
        None => Err("The change takes too long; it may still be waiting for an answer.".into()),
    }
}
