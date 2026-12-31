//! The libraries that VR programs load.
//!
//! Programs load a runtime's library from a file, so the libraries that are
//! part of OpenVRX's one program are written to disk whenever the runtime
//! starts.  The folder never changes, because the system's settings name it.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
use openvrx_core::logging;
#[cfg(windows)]
use windows as system;

/// Both libraries, and the tool that drivers' installers run.
#[derive(Debug, Clone, Copy)]
pub struct ClientLibraries {
    /// OpenVR's, which programs know as `vrclient_x64.dll`, or on Linux
    /// `vrclient.so`.
    pub openvr: &'static [u8],
    /// The OpenXR runtime.
    pub openxr: &'static [u8],
    /// `bin\win64\vrpathreg.exe` (`bins/vrpathreg`): installers of SteamVR
    /// drivers run it from the runtime's folder to register their driver.
    /// `bin/linux64/vrpathreg` on Linux.
    pub vrpathreg: &'static [u8],
}

const OPENXR_MANIFEST: &str = "openvrx_openxr.json";

/// Folder of the OpenVR runtime; it has `bin\vrclient_x64.dll`, or on Linux
/// `bin/linux64/vrclient.so`.
pub fn openvr_folder() -> PathBuf {
    logging::runtime_dir().join("client")
}

/// The OpenXR runtime's manifest.
pub fn openxr_manifest() -> PathBuf {
    openvr_folder().join(OPENXR_MANIFEST)
}

impl ClientLibraries {
    /// Write what isn't there yet or comes from another version.
    pub fn write(&self) -> io::Result<()> {
        self.write_to(&openvr_folder())
    }

    fn write_to(&self, folder: &Path) -> io::Result<()> {
        system::write(self, folder)
    }
}
