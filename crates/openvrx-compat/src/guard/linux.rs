//! Linux starts a program whoever else has its file open.  Keeping SteamVR from
//! starting would take a change of its files, which belong to Steam, so that
//! isn't done.

use std::path::{Path, PathBuf};

/// What holds SteamVR's start programs on Windows.  Here it never holds any.
#[derive(Debug, Default)]
pub struct StartGuard {
    /// It was logged that nothing is held.
    told: bool,
}

impl StartGuard {
    /// Nothing can be held on Linux, so this returns false, except when there
    /// is no SteamVR in `installs`.
    pub fn hold(&mut self, installs: &[PathBuf]) -> bool {
        if !installs.is_empty() && !std::mem::replace(&mut self.told, true) {
            tracing::info!("SteamVR can't be kept from starting on Linux; one that starts while OpenVRX is in use is closed again");
        }
        installs.is_empty()
    }

    /// There is nothing to let go of.
    pub fn release(&mut self) {}

    /// The programs held here: none.
    pub fn held(&self) -> impl Iterator<Item = &Path> {
        std::iter::empty()
    }
}
