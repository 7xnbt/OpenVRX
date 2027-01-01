//! Where things are on Windows.

use std::path::{Path, PathBuf};

/// The folder in `bin` with what this system can load.
pub(super) const BIN: &str = "win64";

/// What a driver's library is called.
pub(super) fn library_name(driver: &str) -> String {
    format!("driver_{driver}.dll")
}

/// The file in which SteamVR keeps track of folders.
pub(super) fn registrations() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("openvr").join("openvrpaths.vrpath"))
}

/// A folder that this file names.
pub(super) fn named_folder(path: &str) -> PathBuf {
    PathBuf::from(path)
}

/// Folders where programs are installed, in which drivers that nothing
/// registered may be: `Program Files` and `Program Files (x86)`.  Callers
/// add Steam's game folders.
pub fn program_folders() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    for name in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        let Some(folder) = std::env::var_os(name).map(PathBuf::from) else { continue };
        if folder.is_dir() && !places.iter().any(|known| path_key(known) == path_key(&folder)) {
            places.push(folder);
        }
    }
    places
}

/// Two spellings of one Windows path give the same key.
pub(super) fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}
