//! Changing the OpenXR runtime on Linux, where it is a file of the user's.

use std::path::Path;

use openvrx_apps::RuntimeFiles;

/// Make OpenVRX the OpenXR runtime (`on`) or put back the one before.  That
/// takes no other rights than the user's here, so it is done at once and
/// `program` isn't needed.  The error says what went wrong, for the user.
pub fn change_as_administrator(_program: &Path, on: bool, files: &RuntimeFiles, data: &Path) -> Result<(), String> {
    super::change(on, files, data).map(|text| tracing::info!("{text}"))
}
