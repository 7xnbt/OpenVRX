//! OpenVRX as the PC's OpenXR runtime.  That is a value in the part of the
//! registry that only administrators may change, so it is never done while
//! OpenVRX merely runs: the user presses a button, Windows asks for the
//! rights, and `openvrx compat openxr-default on|off` does it in a process
//! of its own.  On Linux it is a file of the user's, and changes at once when
//! the button is pressed.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
pub use linux::change_as_administrator;
#[cfg(target_os = "macos")]
pub use macos::change_as_administrator;
use openvrx_apps::{default_runtimes, make_default, restore_default, DefaultOf, Restored, RuntimeFiles};
#[cfg(windows)]
pub use windows::change_as_administrator;

use crate::place::same_folder;

/// The word after `compat` for this.
pub const COMMAND: &str = "openxr-default";

/// The OpenXR runtime of 64-bit programs, and whether it is OpenVRX's.
pub fn openxr_runtime(files: &RuntimeFiles) -> (Option<PathBuf>, bool) {
    let active = default_runtimes().openxr;
    let ours = active.as_deref().is_some_and(|active| same_folder(active, &files.openxr_manifest));
    (active, ours)
}

/// `openvrx compat openxr-default on|off --manifest <file> --data <folder>`:
/// what runs with administrator rights on Windows.  Returns the exit code.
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
    let on = match which.as_str() {
        "on" => true,
        "off" => false,
        _ => return Err(usage()),
    };
    change(on, &files, &data)
}

/// Make OpenVRX the OpenXR runtime, or put back the one before.  Both the
/// answer and the error are for the user.
fn change(on: bool, files: &RuntimeFiles, data: &Path) -> Result<String, String> {
    match on {
        true => make_default(DefaultOf::OpenXr, files, data).map(|()| "OpenVRX is the OpenXR runtime now.".to_owned()),
        false => restore_default(DefaultOf::OpenXr, data).map(|restored| match restored {
            Restored::AsItWas => "The OpenXR runtime from before OpenVRX is back.".to_owned(),
            Restored::ChangedByOthers => "Another program had made another OpenXR runtime the default; it stays.".to_owned(),
        }),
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
