//! The VR applications on this PC: which there are, and starting them so that
//! they use OpenVRX.
//!
//! [`AppLibrary`] is the list.  It finds what Steam has installed, what
//! programs have registered with an application manifest, and remembers what
//! the user adds.  It is also what OpenVR's `IVRApplications` is about, so it
//! has every application under the keys that programs know from SteamVR.
//!
//! ```no_run
//! use openvrx_apps::{AppLibrary, LibraryOptions, RuntimeFiles};
//!
//! # fn main() -> Result<(), openvrx_apps::AppError> {
//! # let (data, installed) = (std::path::PathBuf::new(), std::path::PathBuf::new());
//! let library = AppLibrary::new(LibraryOptions::new(&data));
//! for problem in library.refresh() {
//!     println!("{problem}");
//! }
//! let runtime = RuntimeFiles {
//!     openxr_manifest: installed.join("openvrx_openxr.json"),
//!     openvr_folder: installed.join("openvr"),
//!     config: data.join("config"),
//!     logs: data.join("logs"),
//! };
//! let launched = library.launch("steam.app.620980", &runtime)?;
//! println!("process {}", launched.pid);
//! # Ok(())
//! # }
//! ```
//!
//! Starting an application changes nothing on the PC: the way to OpenVRX is in
//! the new process' environment.  Apart from that, and only when the user asks
//! for it, [`make_default`] makes OpenVRX the runtime of programs that are
//! started in any other way, and [`restore_default`] takes that back.
//!
//! On Linux most VR games are programs for Windows that Steam runs through
//! Proton, so Steam has to start them, and they find OpenVRX only while it is
//! the default runtime.  Programs for Linux are started like on Windows.
//!
//! Steam, SteamVR and other programs' files are only ever read.  What is in
//! them is taken for data: something broken costs one entry, and is reported.

#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

mod application;
mod defaults;
mod error;
mod files;
mod inspect;
mod json;
mod keyvalues;
mod launch;
mod library;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
mod manifest;
mod recall;
mod steam;
mod steamvr;
mod store;
#[cfg(test)]
mod testing;
mod together;
mod view;
#[cfg(windows)]
mod win;

/// What is different on each system, under the same names.
#[cfg(any(target_os = "linux", target_os = "macos"))]
use linux as system;
#[cfg(windows)]
use win as system;

use std::fmt;
use std::path::{Path, PathBuf};

pub use application::Application;
pub use defaults::{
    default_runtimes, make_default, openvr_path_file, restore_default, DefaultError, DefaultOf, DefaultRuntimes, Restored, PATH_FILE_VARIABLE,
};
pub use error::AppError;
pub use launch::{open_ahead, open_ahead_of, Launched, RuntimeFiles};
pub use library::{AppLibrary, LibraryOptions, Place};
pub use steam::game_folders as steam_game_folders;
pub(crate) use manifest::MAX_KEY;

/// Something that couldn't be read while looking for applications.  It costs
/// the applications it is about, and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProblem {
    /// The file or folder.
    pub place: PathBuf,
    /// What is wrong with it, in words for the user.
    pub message: String,
}

impl ScanProblem {
    pub(crate) fn new(place: &Path, message: String) -> Self {
        Self { place: place.to_owned(), message }
    }
}

impl fmt::Display for ScanProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.place.display())
    }
}
