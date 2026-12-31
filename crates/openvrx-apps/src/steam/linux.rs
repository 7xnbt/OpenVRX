//! Where Steam is and whether it runs, from the folder `.steam` that every
//! version of Steam for Linux keeps in the user's home folder.

use std::path::{Path, PathBuf};

use crate::application::is_inside;
use crate::inspect::shown;
use crate::linux::{home, Process};

/// The systems whose way to start an app is taken, best first.  What is made
/// for Windows, Steam runs through Proton.
pub(super) const SYSTEMS: &[&str] = &["linux", "windows"];

/// The programs that start an app end like this.
pub(super) const PROGRAMS: &[&str] = &[".exe", ".x86_64"];

/// Where Steam's folder can be, below the user's own.  The first two are
/// links that Steam makes itself.
const FOLDERS: [&str; 5] = [
    ".steam/steam",
    ".steam/root",
    ".local/share/Steam",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ".var/app/com.valvesoftware.Steam/data/Steam",
];
/// Where the Flatpak version of Steam has everything.
const FLATPAK: &str = ".var/app/com.valvesoftware.Steam";

/// Steam's folder.
pub(crate) fn find() -> Option<PathBuf> {
    // Steam for macOS has no VR games any more.
    if cfg!(target_os = "macos") {
        return None;
    }
    find_in(&home()?)
}

fn find_in(home: &Path) -> Option<PathBuf> {
    let found = FOLDERS.iter().map(|folder| home.join(folder)).find(|folder| folder.join("steamapps").is_dir())?;
    // Steam's own files name the real folder and not the link to it.
    Some(std::fs::canonicalize(&found).unwrap_or(found))
}

/// The program that takes orders for Steam.  The error is a reason for the
/// user.
pub(crate) fn program() -> Result<PathBuf, String> {
    let home = home().ok_or("The user's home folder is unknown.")?;
    let folders: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    program_in(&home, &folders)
}

fn program_in(home: &Path, folders: &[PathBuf]) -> Result<PathBuf, String> {
    let steam = find_in(home).ok_or("Steam isn't installed, or was never started.")?;
    let flatpak = std::fs::canonicalize(home.join(FLATPAK)).is_ok_and(|flatpak| is_inside(&steam, &flatpak));
    if flatpak {
        return Err("Steam is installed as a Flatpak here, and OpenVRX can't start games in there yet.".into());
    }
    let mut places = folders.iter().filter(|folder| folder.is_absolute()).map(|folder| folder.join("steam")).chain(Some(steam.join("steam.sh")));
    places.find(|path| path.is_file()).ok_or_else(|| format!("Steam's program is missing in {}.", steam.display()))
}

/// True when Steam is running.
pub(crate) fn is_running() -> bool {
    home().is_some_and(|home| runs_in(&home, "steam"))
}

/// Steam writes down its process; the number may be another program's since.
fn runs_in(home: &Path, name: &str) -> bool {
    let noted = std::fs::read_to_string(home.join(".steam").join("steam.pid"));
    let id = noted.ok().and_then(|text| text.trim().parse().ok());
    id.and_then(|id| Process::open(id)?.program()).is_some_and(|program| shown(&program) == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;
    use std::os::unix::fs::symlink;

    #[test]
    fn steam_is_found_through_its_links_and_without_them() {
        let home = TempFolder::new("steam-home");
        assert_eq!(find_in(home.path()), None);
        assert!(program_in(home.path(), &[]).unwrap_err().contains("isn't installed"));
        std::fs::create_dir_all(home.at(".local/share/Steam/steamapps")).unwrap();
        let real = std::fs::canonicalize(home.at(".local/share/Steam")).unwrap();
        assert_eq!(find_in(home.path()).as_ref(), Some(&real));
        std::fs::create_dir_all(home.at(".steam")).unwrap();
        symlink(&real, home.at(".steam/steam")).unwrap();
        assert_eq!(find_in(home.path()).as_ref(), Some(&real));
        // The link leads somewhere else after a move.
        std::fs::create_dir_all(home.at("Moved/steamapps")).unwrap();
        std::fs::remove_file(home.at(".steam/steam")).unwrap();
        symlink(home.at("Moved"), home.at(".steam/steam")).unwrap();
        assert_eq!(find_in(home.path()), std::fs::canonicalize(home.at("Moved")).ok());
    }

    #[test]
    fn the_program_on_the_path_comes_before_steams_own_script() {
        let home = TempFolder::new("steam-program");
        std::fs::create_dir_all(home.at(".local/share/Steam/steamapps")).unwrap();
        let bin = home.at("bin");
        let folders = [PathBuf::from("relative"), bin.clone()];
        assert!(program_in(home.path(), &folders).unwrap_err().contains("missing"));
        home.write(".local/share/Steam/steam.sh", "");
        assert!(program_in(home.path(), &folders).unwrap().ends_with("steam.sh"));
        home.write("bin/steam", "");
        assert_eq!(program_in(home.path(), &folders), Ok(bin.join("steam")));
    }

    #[test]
    fn steam_from_flatpak_is_found_but_cannot_be_used_for_starting() {
        let home = TempFolder::new("steam-flatpak");
        std::fs::create_dir_all(home.at(".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps")).unwrap();
        assert!(find_in(home.path()).unwrap().ends_with("com.valvesoftware.Steam/.local/share/Steam"));
        home.write("bin/steam", "");
        assert!(program_in(home.path(), &[home.at("bin")]).unwrap_err().contains("Flatpak"));
    }

    #[test]
    fn steam_runs_when_the_process_it_noted_is_steam() {
        let home = TempFolder::new("steam-pid");
        let own = shown(&std::env::current_exe().unwrap());
        assert!(!runs_in(home.path(), &own));
        home.write(".steam/steam.pid", format!("{}\n", std::process::id()));
        assert!(runs_in(home.path(), &own));
        assert!(!runs_in(home.path(), "steam"), "another program has the number now");
        home.write(".steam/steam.pid", "");
        assert!(!runs_in(home.path(), &own));
    }
}
