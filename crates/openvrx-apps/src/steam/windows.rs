//! Where Steam is and whether it runs, from the registry.

use std::path::{Path, PathBuf};

use crate::application::same_path;
use crate::inspect::shown;
use crate::win::registry::Root;
use crate::win::Process;

/// The systems whose way to start an app is taken, best first.
pub(super) const SYSTEMS: &[&str] = &["windows"];

/// The programs that start an app end like this.
pub(super) const PROGRAMS: &[&str] = &[".exe"];

/// Steam's folder, as Steam notes it in the registry.
pub(crate) fn find() -> Option<PathBuf> {
    let noted = [
        (Root::CurrentUser, r"Software\Valve\Steam", "SteamPath"),
        (Root::LocalMachine, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        (Root::LocalMachine, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ];
    let noted: Vec<PathBuf> = noted
        .iter()
        .filter_map(|(root, key, name)| root.read_text(key, name))
        // Steam writes it with the wrong kind of slashes.
        .map(|path| Path::new(&path).components().collect())
        .collect();
    let found = noted.iter().find(|path| path.join("steamapps").is_dir())?;
    // It also writes it in lower case there, and properly in the other places.
    let proper = |path: &&PathBuf| same_path(path, found) && path.to_string_lossy().chars().any(char::is_uppercase);
    Some(noted.iter().skip(1).find(proper).unwrap_or(found).clone())
}

/// True when Steam is running.  Games that use Steam's library look at the
/// same note to find out.
pub(crate) fn is_running() -> bool {
    let id = match Root::CurrentUser.read(r"Software\Valve\Steam\ActiveProcess", "pid") {
        Ok(value) => value.and_then(|value| value.number()).unwrap_or(0),
        Err(error) => {
            tracing::debug!(%error, "it is unknown whether Steam is running");
            0
        }
    };
    // Windows may have given the number to another process since.
    let program = (id != 0).then(|| Process::open(id)?.program()).flatten();
    program.is_some_and(|program| shown(&program).eq_ignore_ascii_case("steam.exe"))
}
