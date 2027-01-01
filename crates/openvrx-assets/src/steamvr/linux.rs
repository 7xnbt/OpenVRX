//! Where Steam and SteamVR can be on Linux.
//!
//! Steam is installed in the user's own folder. As a Flatpak or a Snap it
//! runs in a box and has a folder there that stands in for the user's: what
//! is written down inside the box as `~/.local/share/Steam` is somewhere else
//! for everybody outside. SteamVR can also be in any other folder that Steam
//! installs games in (a "library"), which Steam lists in a file.

use std::path::{Path, PathBuf};

use super::xdg_folder;

/// Steam's folders below the user's own, or below what stands in for it. The
/// first two are links that Steam makes itself, the last is the Flatpak's.
const STEAM: [&str; 4] = [".steam/steam", ".steam/root", ".local/share/Steam", "data/Steam"];
/// The folder that the Flatpak of Steam sees as the user's.
const FLATPAK: &str = ".var/app/com.valvesoftware.Steam";
/// The same for the Snap.
const SNAP: &str = "snap/steam/common";

/// The user's folders, as far as Steam cares.
#[derive(Debug, Clone)]
struct Home {
    home: Option<PathBuf>,
    config: Option<PathBuf>,
    data: Option<PathBuf>,
}

impl Home {
    fn of_user() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
        Self { home, config: xdg_folder("XDG_CONFIG_HOME", ".config"), data: xdg_folder("XDG_DATA_HOME", ".local/share") }
    }

    /// The folders that stand in for the user's in a box.
    fn boxes(&self) -> Vec<PathBuf> {
        self.home.iter().flat_map(|home| [FLATPAK, SNAP].map(|folder| home.join(folder))).collect()
    }

    fn registration_files(&self) -> Vec<PathBuf> {
        let boxed = self.boxes().into_iter().flat_map(|home| [".config", "config"].map(|folder| home.join(folder)));
        self.config.iter().cloned().chain(boxed).map(|config| config.join("openvr").join("openvrpaths.vrpath")).collect()
    }

    fn runtime_candidates(&self, steam_hint: Option<&Path>) -> Vec<PathBuf> {
        let mut steams: Vec<PathBuf> = steam_hint.map(Path::to_owned).into_iter().collect();
        let in_home = |home: &PathBuf| STEAM.map(|folder| home.join(folder));
        steams.extend(self.home.iter().flat_map(in_home));
        steams.extend(self.data.iter().map(|data| data.join("Steam")));
        steams.extend(self.boxes().iter().flat_map(in_home));
        let mut candidates: Vec<PathBuf> = Vec::new();
        for steam in steams {
            let list = std::fs::read(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
            let others = libraries(&String::from_utf8_lossy(&list)).into_iter().map(|library| self.outside(library));
            for library in std::iter::once(steam.clone()).chain(others) {
                let folder = library.join("steamapps").join("common").join("SteamVR");
                if !candidates.contains(&folder) {
                    candidates.push(folder);
                }
            }
        }
        candidates
    }

    /// Where a folder is that was written down by a program in the Flatpak's
    /// box: there, if it isn't where it says.
    fn outside(&self, folder: PathBuf) -> PathBuf {
        let Some(home) = self.home.as_ref().filter(|_| !folder.exists()) else { return folder };
        let boxed = folder.strip_prefix(home).ok().map(|rest| home.join(FLATPAK).join(rest)).filter(|boxed| boxed.exists());
        boxed.unwrap_or(folder)
    }
}

/// The files in which SteamVR may keep track of folders, the usual one first.
pub fn registration_files() -> Vec<PathBuf> {
    Home::of_user().registration_files()
}

/// Where a folder is that one of [`registration_files`] names.
pub fn outside(folder: PathBuf) -> PathBuf {
    Home::of_user().outside(folder)
}

/// Where SteamVR can be when nothing says where it is.
pub(super) fn runtime_candidates(steam_hint: Option<&Path>) -> Vec<PathBuf> {
    Home::of_user().runtime_candidates(steam_hint)
}

/// The folders in Steam's list of its libraries: the values of `path`, or in
/// lists of older versions those of the numbers.
fn libraries(list: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut name: Option<String> = None;
    let mut rest = list.chars();
    while let Some(next) = rest.next() {
        match next {
            '"' => {
                let mut text = String::new();
                while let Some(letter) = rest.next().filter(|&letter| letter != '"') {
                    // A backslash stands before one, or before a quote.
                    text.extend(if letter == '\\' { rest.next() } else { Some(letter) });
                }
                match name.take() {
                    Some(name) => {
                        let is_library = name.eq_ignore_ascii_case("path") || name.parse::<u32>().is_ok();
                        found.extend(Some(PathBuf::from(text)).filter(|path| is_library && path.is_absolute()));
                    }
                    None => name = Some(text),
                }
            }
            // The name was that of a list.
            '{' | '}' => name = None,
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A user's folder with files in it, that is gone after the test.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("openvrx-assets-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn home(&self) -> Home {
            Home { home: Some(self.0.clone()), config: Some(self.0.join(".config")), data: Some(self.0.join(".local/share")) }
        }

        fn write(&self, file: &str, text: &str) {
            let file = self.0.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }

        /// Install SteamVR in a folder of Steam.
        fn steamvr(&self, library: &str) -> PathBuf {
            let folder = self.0.join(library).join("steamapps/common/SteamVR");
            std::fs::create_dir_all(folder.join("drivers/lighthouse")).unwrap();
            folder
        }

        fn found(&self) -> Option<PathBuf> {
            self.home().runtime_candidates(None).into_iter().find(|folder| super::super::looks_like_steamvr(folder))
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn libraries_are_read_from_lists_of_all_versions() {
        let new = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/me/.local/share/Steam\"\n\t\t\"label\"\t\t\"\"\n\
                   \t\t\"apps\"\n\t\t{\n\t\t\t\"250820\"\t\t\"5551234\"\n\t\t}\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/mnt/a \\\"b\\\" \\\\ c\"\n\t}\n}\n";
        assert_eq!(libraries(new), [PathBuf::from("/home/me/.local/share/Steam"), PathBuf::from(r#"/mnt/a "b" \ c"#)]);
        let old = "\"LibraryFolders\" { \"TimeNextStatsReport\" \"1561832478\" \"1\" \"/mnt/games\" }";
        assert_eq!(libraries(old), [PathBuf::from("/mnt/games")]);
        for odd in ["", "\"", "{}}", "\"path\"", "\"path\" \"relative\"", "\"path\" { \"/a\" }", "\"path\" \"\\"] {
            assert!(libraries(odd).is_empty(), "{odd}");
        }
    }

    #[test]
    fn steamvr_is_found_in_another_library() {
        let temp = Temp::new("library");
        assert_eq!(temp.found(), None);
        let games = temp.0.join("games");
        let list = format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{}\" }} }}", games.display());
        temp.write(".local/share/Steam/steamapps/libraryfolders.vdf", &list);
        assert_eq!(temp.found(), None);
        let there = temp.steamvr("games");
        assert_eq!(temp.found(), Some(there));
        let usual = temp.steamvr(".local/share/Steam");
        assert_eq!(temp.found(), Some(usual), "Steam's own folder comes first");
    }

    #[test]
    fn steamvr_is_found_in_steams_boxes() {
        let flatpak = [".local/share/Steam", "data/Steam"].map(|folder| format!("{FLATPAK}/{folder}"));
        for steam in flatpak.into_iter().chain([format!("{SNAP}/.local/share/Steam")]) {
            let temp = Temp::new("box");
            let there = temp.steamvr(&steam);
            assert_eq!(temp.found(), Some(there), "{steam}");
        }
    }

    #[test]
    fn what_a_flatpak_wrote_down_is_looked_for_in_its_box() {
        let temp = Temp::new("flatpak");
        let real = temp.steamvr(".var/app/com.valvesoftware.Steam/.local/share/Steam");
        let written = temp.0.join(".local/share/Steam/steamapps/common/SteamVR");
        assert_eq!(temp.home().outside(written.clone()), real);
        temp.steamvr(".local/share/Steam");
        assert_eq!(temp.home().outside(written.clone()), written, "it's there after all");
        let elsewhere = PathBuf::from("/nowhere/at/all");
        assert_eq!(temp.home().outside(elsewhere.clone()), elsewhere);
    }

    #[test]
    fn the_usual_file_comes_before_those_in_boxes() {
        let files = Temp::new("files").home().registration_files();
        assert_eq!(files.len(), 5);
        assert!(files[0].ends_with(".config/openvr/openvrpaths.vrpath") && !files[0].to_string_lossy().contains("app"));
        assert!(files[1..3].iter().all(|file| file.to_string_lossy().contains("com.valvesoftware.Steam")));
        assert!(files[3].to_string_lossy().contains("snap/steam/common"));
    }
}
