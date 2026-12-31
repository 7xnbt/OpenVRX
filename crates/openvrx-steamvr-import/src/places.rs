//! Where SteamVR keeps its files.

use std::path::{Path, PathBuf};

use crate::files;

/// The folders that SteamVR's files are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// Steam's folder.
    steam: PathBuf,
    /// The user's documents, where SteamVR saves the bindings somebody made
    /// or changed in it.
    documents: Option<PathBuf>,
}

impl Places {
    /// The files of the SteamVR that belongs to the Steam in this folder,
    /// for the user who is signed in.
    pub fn new(steam: &Path) -> Self {
        Self::with_documents(steam, documents())
    }

    /// The same with another folder of documents.
    pub fn with_documents(steam: &Path, documents: Option<PathBuf>) -> Self {
        Self { steam: steam.to_owned(), documents }
    }

    /// The file with the play areas.
    pub fn boundary_file(&self) -> PathBuf {
        self.steam.join("config").join("chaperone_info.vrchap")
    }

    /// The file with SteamVR's settings.
    pub fn settings_file(&self) -> PathBuf {
        self.steam.join("config").join("steamvr.vrsettings")
    }

    /// The folder with the bindings that SteamVR saves by itself.
    pub(crate) fn saved_bindings(&self) -> Option<PathBuf> {
        Some(self.documents.as_ref()?.join("steamvr").join("input"))
    }

    /// The `steamapps` folder of each of Steam's libraries, its own first.
    pub(crate) fn libraries(&self) -> Vec<PathBuf> {
        let own = self.steam.join("steamapps");
        let list = files::text(&own.join("libraryfolders.vdf")).unwrap_or_default();
        let mut libraries = vec![own];
        for path in files::values(&list, "path") {
            let library = PathBuf::from(path).join("steamapps");
            let same = |known: &PathBuf| known.to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(&library.to_string_lossy().replace('\\', "/"));
            if library.is_dir() && !libraries.iter().any(same) {
                libraries.push(library);
            }
        }
        libraries
    }
}

/// The folder of the user's documents.  It can be anywhere, so Windows is
/// asked for it.
#[cfg(windows)]
fn documents() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};

    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: the folder's id is a constant, no token means the user of this
    // process, and `text` is a place for one pointer.
    let result = unsafe { SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut text) };
    let folder = (result >= 0 && !text.is_null()).then(|| {
        // SAFETY: on success it is a text that ends with a zero, and nobody
        // changes it.
        let wide = unsafe { std::slice::from_raw_parts(text, (0..).take_while(|i| *text.add(*i) != 0).count()) };
        PathBuf::from(std::ffi::OsString::from_wide(wide))
    });
    // SAFETY: it was allocated for the caller, who has to free it whether
    // the call worked or not; a null pointer is allowed.
    unsafe { CoTaskMemFree(text.cast()) };
    if folder.is_none() {
        tracing::warn!(result, "Windows doesn't say where the user's documents are");
    }
    folder
}

/// The folder of the user's documents, as the desktop has it.
#[cfg(not(windows))]
fn documents() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let list = files::text(&config.join("user-dirs.dirs")).unwrap_or_default();
    let named = list.lines().find_map(|line| line.trim().strip_prefix("XDG_DOCUMENTS_DIR=")).map(|value| value.trim_matches('"'));
    Some(match named {
        Some(path) => path.strip_prefix("$HOME/").map_or_else(|| PathBuf::from(path), |rest| home.join(rest)),
        None => home.join("Documents"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn libraries_on_other_drives_are_found_once() {
        let steam = Folder::new("libraries");
        let other = Folder::new("libraries-other");
        std::fs::create_dir_all(other.path().join("steamapps")).unwrap();
        let written = |path: &Path| path.to_string_lossy().replace('\\', "\\\\");
        let list = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\" {{ \"path\" \"{}\" \"apps\" {{ \"1\" \"2\" }} }}\n\t\"2\" {{ \"path\" \"X:\\\\gone\" }}\n}}",
            written(steam.path()),
            written(other.path())
        );
        steam.write("steamapps/libraryfolders.vdf", &list);
        let libraries = Places::with_documents(steam.path(), None).libraries();
        assert_eq!(libraries, [steam.path().join("steamapps"), other.path().join("steamapps")]);
    }

    #[test]
    fn the_system_knows_a_folder_for_documents() {
        assert!(documents().is_none_or(|folder| folder.is_absolute()));
    }
}
