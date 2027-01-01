//! Where things are on Linux.

use std::path::{Path, PathBuf};

/// The folder in `bin` with what this system can load.
pub(super) const BIN: &str = "linux64";

/// What a driver's library is called.
pub(super) fn library_name(driver: &str) -> String {
    format!("driver_{driver}.so")
}

/// A folder of the user's: what a variable says, else one in the home folder.
fn users_folder(variable: &str, otherwise: &str) -> Option<PathBuf> {
    let said = std::env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute());
    said.or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(otherwise)))
}

/// The file in which SteamVR keeps track of folders.  Steam in a Flatpak or a
/// Snap has its own.
pub(super) fn registrations() -> Option<PathBuf> {
    openvrx_assets::steamvr::registration_files().into_iter().find(|file| file.is_file())
}

/// A folder that this file names.
pub(super) fn named_folder(path: &str) -> PathBuf {
    openvrx_assets::steamvr::outside(PathBuf::from(path))
}

/// Folders where programs are installed, in which drivers that nothing
/// registered may be.  Callers add Steam's game folders.
pub fn program_folders() -> Vec<PathBuf> {
    let everybodys = ["/opt", "/usr/local", "/usr/share"].map(PathBuf::from);
    everybodys.into_iter().chain(users_folder("XDG_DATA_HOME", ".local/share")).filter(|folder| folder.is_dir()).collect()
}

/// Two spellings of one path give the same key.  Large and small letters
/// make a difference on Linux.
pub(super) fn path_key(path: &Path) -> String {
    path.components().collect::<PathBuf>().to_string_lossy().into_owned()
}
