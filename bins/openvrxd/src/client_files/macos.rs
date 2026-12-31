//! There are no VR programs for macOS that could load the libraries.

use std::io;
use std::path::Path;

use super::ClientLibraries;

/// Always an error.
pub(super) fn write(_libraries: &ClientLibraries, _folder: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "VR programs can't use OpenVRX on macOS"))
}
