//! OpenVRX as the PC's OpenXR runtime.  That is a value in the part of the
//! registry that only administrators may change, so it is never done while
//! OpenVRX merely runs: the user presses a button, Windows asks for the
//! rights, and `openvrx compat openxr-default on|off` does it in a process
//! of its own.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use openvrx_apps::{default_runtimes, make_default, restore_default, DefaultOf, Restored, RuntimeFiles};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::place::same_folder;

/// The word after `compat` for this.
pub const COMMAND: &str = "openxr-default";
/// How long the user may take to answer Windows' question.
const LONGEST: Duration = Duration::from_secs(120);

/// The OpenXR runtime of 64-bit programs, and whether it is OpenVRX's.
pub fn openxr_runtime(files: &RuntimeFiles) -> (Option<PathBuf>, bool) {
    let active = default_runtimes().openxr;
    let ours = active.as_deref().is_some_and(|active| same_folder(active, &files.openxr_manifest));
    (active, ours)
}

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

/// `openvrx compat openxr-default on|off --manifest <file> --data <folder>`:
/// what runs with administrator rights.  Returns the exit code.
pub fn command(arguments: &[String]) -> i32 {
    match run(arguments) {
        Ok(text) => {
            tracing::info!("{text}");
            println!("{text}");
            0
        }
        Err(text) => {
            tracing::error!("{text}");
            eprintln!("{text}");
            1
        }
    }
}

fn run(arguments: &[String]) -> Result<String, String> {
    let usage = || format!("usage: compat {COMMAND} on|off --manifest <file> --data <folder>");
    let [command, which, rest @ ..] = arguments else { return Err(usage()) };
    if command != COMMAND {
        return Err(usage());
    }
    let (mut manifest, mut data) = (None, None);
    let mut rest = rest.iter();
    while let Some(name) = rest.next() {
        let value = rest.next().ok_or_else(usage)?;
        match name.as_str() {
            "--manifest" => manifest = Some(PathBuf::from(value)),
            "--data" => data = Some(PathBuf::from(value)),
            _ => return Err(usage()),
        }
    }
    let (Some(manifest), Some(data)) = (manifest, data) else { return Err(usage()) };
    let folder = manifest.parent().map(Path::to_owned).unwrap_or_default();
    // Only the manifest matters for OpenXR.
    let files = RuntimeFiles { openxr_manifest: manifest, openvr_folder: folder.clone(), config: folder.clone(), logs: folder };
    match which.as_str() {
        "on" => make_default(DefaultOf::OpenXr, &files, &data).map(|()| "OpenVRX is the OpenXR runtime now.".to_owned()),
        "off" => restore_default(DefaultOf::OpenXr, &data).map(|restored| match restored {
            Restored::AsItWas => "The OpenXR runtime from before OpenVRX is back.".to_owned(),
            Restored::ChangedByOthers => "Another program had made another OpenXR runtime the default; it stays.".to_owned(),
        }),
        _ => return Err(usage()),
    }
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_command_line_changes_nothing() {
        for line in ["", "openxr-default", "openxr-default on", "openxr-default maybe --manifest a --data b", "other on --manifest a --data b"] {
            let arguments: Vec<String> = line.split_whitespace().map(String::from).collect();
            assert!(run(&arguments).unwrap_err().starts_with("usage"), "{line}");
        }
    }
}
