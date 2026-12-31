//! Where everything is.  Tests move all of it: OpenVRX's folder with
//! `OPENVRX_HOME`, the file of OpenVR's runtimes with `VR_PATHREG_OVERRIDE`.

use std::path::{Path, PathBuf};

use openvrx_apps::{openvr_path_file, steam_game_folders, RuntimeFiles, PATH_FILE_VARIABLE};
use openvrx_core::logging;
use openvrx_ipc::protocol::{instance_suffix, INSTANCE_VARIABLE};

/// The folder with what this crate keeps: who holds the registration, and
/// what was registered before.
pub fn data_folder() -> PathBuf {
    logging::runtime_dir().join("compat")
}

/// Where the OpenXR registration from before OpenVRX is kept.  A folder of
/// its own, because a process with administrator rights writes it while the
/// app and the runtime may write the other one.
pub fn openxr_data_folder() -> PathBuf {
    data_folder().join("openxr")
}

/// OpenVRX's files for programs, as the runtime writes them each time it
/// starts (`bins/openvrxd/src/client_files.rs` and `apps.rs`; a test there
/// compares the two).
pub fn runtime_files() -> RuntimeFiles {
    let data = logging::runtime_dir();
    let client = data.join("client");
    RuntimeFiles {
        openxr_manifest: client.join("openvrx_openxr.json"),
        openvr_folder: client,
        config: data.join("openvr"),
        logs: logging::log_dir(),
    }
}

/// Whether this process may change which OpenVR runtime programs use.
///
/// A second runtime for tests (one with [`INSTANCE_VARIABLE`]) must never
/// change the PC's registration, only one in a file of its own
/// ([`PATH_FILE_VARIABLE`]).  The error says why, for the log.
pub fn may_register() -> Result<(), String> {
    if cfg!(target_os = "macos") {
        return Err("macOS has neither SteamVR nor VR programs, so OpenVRX doesn't stand in for SteamVR there".into());
    }
    if instance_suffix().is_empty() || std::env::var_os(PATH_FILE_VARIABLE).is_some_and(|file| !file.is_empty()) {
        return Ok(());
    }
    Err(format!("{INSTANCE_VARIABLE} is set without {PATH_FILE_VARIABLE}, so the PC's OpenVR runtime stays as it is"))
}

/// Where SteamVR is on this PC.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SteamVrFolders {
    /// The folders that have `bin\win64\vrserver.exe` (see [`server_in`]).
    pub installs: Vec<PathBuf>,
    /// Other SteamVRs are none of this process' business: it is a test with a
    /// file of OpenVR runtimes of its own ([`PATH_FILE_VARIABLE`]).
    pub only_these: bool,
}

/// The folder below SteamVR's `bin` with its programs for this system.
pub(crate) const PROGRAM_FOLDER: &str = if cfg!(windows) { "win64" } else { "linux64" };

/// SteamVR's server, by which a folder of SteamVR is known:
/// `bin\win64\vrserver.exe`, or `bin/linux64/vrserver` on Linux.
pub(crate) fn server_in(install: &Path) -> PathBuf {
    install.join("bin").join(PROGRAM_FOLDER).join(if cfg!(windows) { "vrserver.exe" } else { "vrserver" })
}

/// Find SteamVR: the registered OpenVR runtimes, and the usual folder in each
/// of Steam's libraries.
pub(crate) fn steamvr_folders() -> SteamVrFolders {
    let only_these = std::env::var_os(PATH_FILE_VARIABLE).is_some_and(|file| !file.is_empty());
    let mut candidates = registered_runtimes();
    if !only_these {
        candidates.extend(steam_game_folders().into_iter().map(|common| common.join("SteamVR")));
    }
    let mut installs: Vec<PathBuf> = Vec::new();
    for folder in candidates {
        let is_steamvr = server_in(&folder).is_file();
        if is_steamvr && !installs.iter().any(|known| same_folder(known, &folder)) {
            installs.push(folder);
        }
    }
    SteamVrFolders { installs, only_these }
}

/// Every runtime in the file of OpenVR runtimes.
fn registered_runtimes() -> Vec<PathBuf> {
    let Some(file) = openvr_path_file() else { return Vec::new() };
    let text = match std::fs::read(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::debug!(file = %file.display(), %error, "the registered OpenVR runtimes can't be read");
            return Vec::new();
        }
    };
    // SteamVR's files may have something behind the first value.
    let first = serde_json::Deserializer::from_slice(&text).into_iter::<serde_json::Value>().next();
    let Some(Ok(content)) = first else {
        tracing::debug!(file = %file.display(), "the file of OpenVR runtimes can't be understood");
        return Vec::new();
    };
    let runtimes = content.get("runtime").and_then(|runtimes| runtimes.as_array());
    runtimes.into_iter().flatten().filter_map(|folder| folder.as_str()).map(PathBuf::from).collect()
}

/// Name of the lock for closing a SteamVR that shouldn't have started.
pub(crate) fn closing_lock_name() -> String {
    format!("Local\\OpenVRX-closes-SteamVR{}", instance_suffix())
}

/// Name of the mark that is set while the app is open.
pub(crate) fn app_mark_name() -> String {
    format!("Local\\OpenVRX-app-is-open{}", instance_suffix())
}

/// Name of the lock that the parts of one OpenVRX share.
pub(crate) fn lock_name() -> String {
    format!("Local\\OpenVRX-compat{}", instance_suffix())
}

/// Two spellings of one folder: SteamVR writes folders with a slash at the
/// end.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn same_folder(a: &Path, b: &Path) -> bool {
    // Upper and lower case are different here.
    let plain = |path: &Path| path.to_string_lossy().trim_end_matches('/').to_owned();
    plain(a) == plain(b)
}

/// Two spellings of one folder: Windows doesn't tell upper from lower case,
/// and SteamVR writes folders with a slash at the end.
#[cfg(windows)]
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn folders_on_linux_are_the_same_with_a_slash_at_the_end() {
        assert!(same_folder(Path::new("/games/SteamVR"), Path::new("/games/SteamVR//")));
        assert!(!same_folder(Path::new("/games/SteamVR"), Path::new("/games/steamvr")));
        assert!(!same_folder(Path::new("/games/SteamVR"), Path::new("/games/SteamVR2")));
    }

    #[cfg(windows)]
    #[test]
    fn folders_are_the_same_however_they_are_spelled() {
        assert!(same_folder(Path::new(r"C:\Steam\SteamVR"), Path::new("c:/steam/steamvr/")));
        assert!(!same_folder(Path::new(r"C:\Steam\SteamVR"), Path::new(r"C:\Steam\SteamVR2")));
    }
}
