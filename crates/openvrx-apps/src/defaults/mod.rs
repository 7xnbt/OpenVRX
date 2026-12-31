//! The PC's default VR runtimes: which ones they are, and making OpenVRX one
//! of them, which can be taken back.
//!
//! An application that isn't started by OpenVRX uses the default runtime.
//! OpenVR's is the first entry of a list in a file of the user's, OpenXR's a
//! value in the part of the registry that only administrators may change.  On
//! Linux OpenXR's is a file of the user's too.
//!
//! **Changing a default affects every VR program on the PC.**  Nothing in
//! OpenVRX does that on its own: [`make_default`] is only called after the
//! user has asked for exactly that.

mod openvr;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "openxr_linux.rs"]
mod openxr;
#[cfg(windows)]
#[path = "openxr_windows.rs"]
mod openxr;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::files::replace_file;
use crate::json;
use crate::launch::RuntimeFiles;
use crate::system::usual_openvr_path_file;

/// Name of the file in OpenVRX's data folder with what was there before.
const FILE: &str = "default-runtimes.json";

/// The default runtimes of this PC.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultRuntimes {
    /// Manifest of the OpenXR runtime for 64-bit programs.
    pub openxr: Option<PathBuf>,
    /// Manifest of the OpenXR runtime for 32-bit programs.  OpenVRX has none
    /// and leaves it alone.
    pub openxr_32: Option<PathBuf>,
    /// Folder of the OpenVR runtime.
    pub openvr: Option<PathBuf>,
}

/// One of the two defaults that OpenVRX can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultOf {
    /// OpenVR's.  Any program of the user may change it, SteamVR among them.
    OpenVr,
    /// OpenXR's, for 64-bit programs.  Changing it takes administrator
    /// rights on Windows.
    OpenXr,
}

/// What taking OpenVRX back out has come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restored {
    /// The default is what it was before OpenVRX took its place.
    AsItWas,
    /// The default was changed by somebody else in the meantime, and their
    /// change stays.  OpenVRX is no longer part of it.
    ChangedByOthers,
}

/// Why a default wasn't changed, in words for the user.
#[derive(Debug, thiserror::Error)]
pub enum DefaultError {
    /// The change takes administrator rights.  The caller can start a program
    /// that has them, after asking the user, and do the same thing there.
    #[error("Only an administrator may change the default OpenXR runtime.")]
    NeedsAdministrator,
    /// A file that the runtime has to have isn't there.
    #[error("OpenVRX isn't installed completely: {} is missing.", path.display())]
    Incomplete {
        /// The file.
        path: PathBuf,
    },
    /// OpenVRX was never made the default, or that was taken back already.
    #[error("OpenVRX hasn't changed this default, so there is nothing to take back.")]
    NothingToRestore,
    /// A file has something in it that can't be understood, and stays as it is.
    #[error("{} can't be understood and wasn't changed: {reason}", path.display())]
    Broken {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// Something couldn't be read or written.
    #[error("{what}: {error}")]
    Io {
        /// What didn't work, as a sentence.
        what: String,
        /// What came of it.
        #[source]
        error: io::Error,
    },
}

fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> DefaultError {
    let what = what.into();
    move |error| DefaultError::Io { what, error }
}

/// The PC's default runtimes.  This only reads; what can't be read counts as
/// missing.
pub fn default_runtimes() -> DefaultRuntimes {
    Defaults::of_this_pc(PathBuf::new()).map(|defaults| defaults.present()).unwrap_or_default()
}

/// Make OpenVRX the default runtime of this PC.
///
/// `data` is OpenVRX's data folder, where the present default is written down
/// first.  It has to be the same one for [`restore_default`], also when
/// another program with administrator rights does this for OpenXR.
///
/// The OpenVR folder has to have `bin\version.txt`: Steam puts SteamVR back
/// when the default runtime lacks that file.
pub fn make_default(which: DefaultOf, runtime: &RuntimeFiles, data: &Path) -> Result<(), DefaultError> {
    Defaults::of_this_pc(data.to_owned())?.make(which, runtime)
}

/// Take back what [`make_default`] did.
pub fn restore_default(which: DefaultOf, data: &Path) -> Result<Restored, DefaultError> {
    Defaults::of_this_pc(data.to_owned())?.restore(which)
}

/// What was there before, as it is kept in [`FILE`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    openvr: Option<openvr::Saved>,
    openxr: Option<openxr::Saved>,
}

/// Where the defaults are.
#[derive(Debug)]
struct Defaults {
    /// OpenVR's file.
    path_file: PathBuf,
    /// Where OpenXR's is.
    machine: openxr::Place,
    /// OpenVRX's data folder.
    data: PathBuf,
}

/// The variable with which Valve's `openvr_api.dll` reads another file than
/// [`openvr_path_file`]'s usual one (`vrpathregistry_public.cpp` of the
/// OpenVR SDK, `CVRPathRegistry_Public::BLoadFromFile`).
pub const PATH_FILE_VARIABLE: &str = "VR_PATHREG_OVERRIDE";

/// The file in which `openvr_api.dll` looks up the runtime:
/// `%LOCALAPPDATA%\openvr\openvrpaths.vrpath`, on Linux
/// `~/.config/openvr/openvrpaths.vrpath`, or the one that
/// [`PATH_FILE_VARIABLE`] names.  Everything here that reads or writes the
/// default OpenVR runtime goes through this, so that a process with the
/// variable set (a test, for example) works on the same file as the programs
/// it starts, and never on the PC's own.
pub fn openvr_path_file() -> Option<PathBuf> {
    if let Some(file) = std::env::var_os(PATH_FILE_VARIABLE).filter(|file| !file.is_empty()) {
        return Some(PathBuf::from(file));
    }
    usual_openvr_path_file()
}

impl Defaults {
    fn of_this_pc(data: PathBuf) -> Result<Self, DefaultError> {
        let unknown = || io_error("The user's folder for data is unknown")(ErrorKind::NotFound.into());
        let path_file = openvr_path_file().ok_or_else(unknown)?;
        let machine = openxr::of_this_pc().ok_or_else(unknown)?;
        Ok(Self { path_file, machine, data })
    }

    fn present(&self) -> DefaultRuntimes {
        DefaultRuntimes {
            openxr: openxr::present(&self.machine, openxr::KEY),
            openxr_32: openxr::present(&self.machine, openxr::KEY_32),
            openvr: openvr::present(&self.path_file),
        }
    }

    /// What was there is written down before anything changes: should
    /// something go wrong in between, it can still be put back.
    fn make(&self, which: DefaultOf, runtime: &RuntimeFiles) -> Result<(), DefaultError> {
        let before = self.saved()?;
        let done = match which {
            DefaultOf::OpenVr => {
                require(runtime.openvr_library())?;
                require(runtime.openvr_folder.join("bin").join("version.txt"))?;
                let Some(saved) = openvr::plan(&self.path_file, runtime, before.openvr.as_ref())? else {
                    return Ok(());
                };
                self.save(&Saved { openvr: Some(saved.clone()), ..before.clone() })?;
                openvr::write(&self.path_file, &saved.after)
            }
            DefaultOf::OpenXr => {
                require(runtime.openxr_manifest.clone())?;
                let Some(saved) = openxr::plan(&self.machine, &runtime.openxr_manifest, before.openxr.as_ref())? else {
                    return Ok(());
                };
                self.save(&Saved { openxr: Some(saved.clone()), ..before.clone() })?;
                openxr::write(&self.machine, &saved)
            }
        };
        match done {
            Ok(()) => tracing::info!(?which, "OpenVRX is the default runtime now"),
            // Nothing has changed, so there is nothing to take back either.
            Err(_) => {
                if let Err(error) = self.save(&before) {
                    tracing::warn!("after the default runtime couldn't be changed: {error}");
                }
            }
        }
        done
    }

    fn restore(&self, which: DefaultOf) -> Result<Restored, DefaultError> {
        let mut saved = self.saved()?;
        let restored = match which {
            DefaultOf::OpenVr => openvr::restore(&self.path_file, &saved.openvr.take().ok_or(DefaultError::NothingToRestore)?)?,
            DefaultOf::OpenXr => openxr::restore(&self.machine, &saved.openxr.take().ok_or(DefaultError::NothingToRestore)?)?,
        };
        tracing::info!(?which, ?restored, "OpenVRX is no longer the default runtime");
        self.save(&saved)?;
        Ok(restored)
    }

    fn saved(&self) -> Result<Saved, DefaultError> {
        let path = self.data.join(FILE);
        match json::read_limited(&path) {
            // Starting anew would lose what the user had.
            Ok(text) => json::parse(&text).map_err(|reason| DefaultError::Broken { path, reason }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Saved::default()),
            Err(error) => Err(io_error(format!("{} can't be read", path.display()))(error)),
        }
    }

    fn save(&self, saved: &Saved) -> Result<(), DefaultError> {
        let path = self.data.join(FILE);
        let written = if *saved == Saved::default() {
            match fs::remove_file(&path) {
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                result => result,
            }
        } else {
            serde_json::to_vec_pretty(saved).map_err(io::Error::from).and_then(|text| replace_file(&path, &text))
        };
        written.map_err(io_error(format!("{} can't be written", path.display())))
    }
}

fn require(path: PathBuf) -> Result<(), DefaultError> {
    if path.is_file() {
        Ok(())
    } else {
        Err(DefaultError::Incomplete { path })
    }
}
