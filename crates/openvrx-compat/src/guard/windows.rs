//! Holding SteamVR's programs on Windows.

use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

use super::START_PROGRAMS;
use crate::place::same_folder;

/// SteamVR's start programs, held open so that Windows can't start them.
/// Dropping it lets go.
#[derive(Debug, Default)]
pub struct StartGuard {
    held: Vec<(PathBuf, File)>,
    /// Files that can't be held, each logged once.
    problems: Vec<PathBuf>,
}

impl StartGuard {
    /// Hold what can be held of the SteamVRs in `installs`, on top of what is
    /// held already.  Returns true when every start program that exists is
    /// held here; otherwise another part of OpenVRX may have it.
    pub fn hold(&mut self, installs: &[PathBuf]) -> bool {
        let mut all = true;
        for install in installs {
            for name in START_PROGRAMS {
                let file = install.join("bin").join("win64").join(name);
                if self.held.iter().any(|(held, _)| same_folder(held, &file)) {
                    continue;
                }
                match OpenOptions::new().read(true).share_mode(0).open(&file) {
                    Ok(open) => {
                        tracing::info!(file = %file.display(), "SteamVR can't be started with this program for now");
                        self.held.push((file, open));
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => {
                        all = false;
                        // The other part of OpenVRX has it, or it is just being read.
                        let in_use = error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32);
                        if !in_use && !self.problems.contains(&file) {
                            tracing::warn!(file = %file.display(), %error, "SteamVR can't be kept from starting with this program");
                            self.problems.push(file);
                        }
                    }
                }
            }
        }
        all
    }

    /// Let go of all of them.
    pub fn release(&mut self) {
        if !self.held.is_empty() {
            tracing::info!(files = self.held.len(), "SteamVR can be started again");
            self.held.clear();
        }
    }

    /// The programs held here.
    pub fn held(&self) -> impl Iterator<Item = &Path> {
        self.held.iter().map(|(file, _)| file.as_path())
    }
}
