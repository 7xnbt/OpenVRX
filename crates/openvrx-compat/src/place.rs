//! Where everything is.  Tests move all of it: OpenVRX's folder with
//! `OPENVRX_HOME`, the file of OpenVR's runtimes with `VR_PATHREG_OVERRIDE`.

use std::path::{Path, PathBuf};

use openvrx_apps::{RuntimeFiles, PATH_FILE_VARIABLE};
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
    if instance_suffix().is_empty() || std::env::var_os(PATH_FILE_VARIABLE).is_some_and(|file| !file.is_empty()) {
        return Ok(());
    }
    Err(format!("{INSTANCE_VARIABLE} is set without {PATH_FILE_VARIABLE}, so the PC's OpenVR runtime stays as it is"))
}

/// Name of the lock that the parts of one OpenVRX share.
pub(crate) fn lock_name() -> String {
    format!("Local\\OpenVRX-compat{}", instance_suffix())
}

/// Two spellings of one folder: Windows doesn't tell upper from lower case,
/// and SteamVR writes folders with a slash at the end.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_the_same_however_they_are_spelled() {
        assert!(same_folder(Path::new(r"C:\Steam\SteamVR"), Path::new("c:/steam/steamvr/")));
        assert!(!same_folder(Path::new(r"C:\Steam\SteamVR"), Path::new(r"C:\Steam\SteamVR2")));
    }
}
