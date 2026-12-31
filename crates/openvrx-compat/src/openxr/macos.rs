//! There are no VR programs for macOS that could use OpenVRX.

use std::path::Path;

use openvrx_apps::RuntimeFiles;

/// Always an error, for the user.
pub fn change_as_administrator(_program: &Path, _on: bool, _files: &RuntimeFiles, _data: &Path) -> Result<(), String> {
    Err("OpenVRX's OpenXR runtime isn't available on macOS.".into())
}
