//! The folder `updates`: downloads, and what was found out last.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::download::PART;
use crate::place::PARKED;
use crate::updater::Newer;
use crate::version::Version;

/// Its name in OpenVRX's data folder.
pub const FOLDER: &str = "updates";

/// The folder for updates, in OpenVRX's data folder.
pub fn folder() -> PathBuf {
    openvrx_core::logging::runtime_dir().join(FOLDER)
}

/// What GitHub answered last, in `last.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Last {
    pub checked: SystemTime,
    /// The newest version at that time, and the size of its installer.
    pub newest: Newer,
}

#[derive(Serialize, Deserialize)]
struct Written {
    /// Seconds since 1970.
    checked: u64,
    version: String,
    size: u64,
}

fn last_path(folder: &Path) -> PathBuf {
    folder.join("last.json")
}

impl Last {
    /// `None` when there is nothing, or nothing that makes sense: then GitHub
    /// is just asked again.
    pub fn read(folder: &Path) -> Option<Last> {
        let written: Written = serde_json::from_slice(&std::fs::read(last_path(folder)).ok()?).ok()?;
        let checked = UNIX_EPOCH.checked_add(Duration::from_secs(written.checked))?;
        Some(Last { checked, newest: Newer { version: Version::parse(&written.version)?, size: written.size } })
    }

    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let checked = self.checked.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let written = Written { checked, version: self.newest.version.to_string(), size: self.newest.size };
        write_whole(&last_path(folder), &serde_json::to_vec(&written)?)
    }
}

/// Write a file through another one beside it, so that nobody reads half of
/// it.  Its folder is made if it isn't there.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    let new = path.with_file_name(name);
    std::fs::write(&new, bytes)?;
    crate::place::patiently(Duration::from_secs(2), || std::fs::rename(&new, path)).inspect_err(|_| {
        // The error is what counts; a leftover file does no harm.
        let _ = std::fs::remove_file(&new);
    })
}

/// Delete downloads that were never finished.  Only while none runs.
pub(crate) fn remove_partial(folder: &Path) {
    remove(folder, |name| name.ends_with(PART));
}

/// Delete installers, except the one of `keep`.  Returns whether all are gone:
/// the one that installed this version may still run.
pub(crate) fn remove_installers(folder: &Path, keep: Option<Version>) -> bool {
    remove(folder, |name| {
        let version = name.strip_prefix("openvrx-").and_then(|rest| Version::parse(rest.strip_suffix("-setup.exe")?));
        version.is_some_and(|version| Some(version) != keep)
    })
}

/// Delete what was in the place of `program` before it.  Returns whether all
/// is gone.
pub(crate) fn remove_replaced(program: &Path) -> bool {
    let (Some(folder), Some(name)) = (program.parent(), program.file_name().and_then(|name| name.to_str())) else { return true };
    let parked = format!("{name}{PARKED}");
    remove(folder, |name| name.strip_prefix(&parked).is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())))
}

fn remove(folder: &Path, which: impl Fn(&str) -> bool) -> bool {
    // A folder that isn't there has nothing to delete.
    let Ok(files) = std::fs::read_dir(folder) else { return true };
    let mut all_gone = true;
    for file in files.flatten().filter(|file| file.file_name().to_str().is_some_and(&which)) {
        if let Err(error) = std::fs::remove_file(file.path()) {
            tracing::debug!(file = %file.path().display(), %error, "it can't be deleted yet");
            all_gone = false;
        }
    }
    all_gone
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A folder for one test, deleted after it.
    pub struct Temp(pub PathBuf);

    impl Temp {
        pub fn new(name: &str) -> Temp {
            let folder = std::env::temp_dir().join(format!("openvrx-update-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Temp(folder)
        }

        pub fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn the_last_answer_is_remembered() {
        let temp = Temp::new("last");
        let folder = temp.0.join("updates");
        assert_eq!(Last::read(&folder), None);
        let last = Last { checked: UNIX_EPOCH + Duration::from_secs(1_798_000_000), newest: Newer { version: version("0.1.10"), size: 60 << 20 } };
        last.write(&folder).unwrap();
        assert_eq!(Last::read(&folder), Some(last));
        for broken in ["", "{}", "{\"checked\":1,\"version\":\"new\",\"size\":1}", "{\"checked\":18446744073709551615,\"version\":\"0.1.4\",\"size\":1}"] {
            std::fs::write(last_path(&folder), broken).unwrap();
            assert_eq!(Last::read(&folder), None, "{broken}");
        }
    }

    #[test]
    fn only_old_downloads_are_deleted() {
        let temp = Temp::new("old");
        for name in ["openvrx-0.1.3-setup.exe", "openvrx-0.1.4-setup.exe", "openvrx-0.1.5-setup.exe.3.part", "last.json", "my-setup.exe", "openvrx-my-setup.exe"] {
            std::fs::write(temp.0.join(name), "x").unwrap();
        }
        remove_partial(&temp.0);
        assert!(remove_installers(&temp.0, Some(version("0.1.4"))));
        assert_eq!(temp.files(), ["last.json", "my-setup.exe", "openvrx-0.1.4-setup.exe", "openvrx-my-setup.exe"]);
        assert!(remove_installers(&temp.0, None));
        assert_eq!(temp.files(), ["last.json", "my-setup.exe", "openvrx-my-setup.exe"]);
        assert!(remove_installers(&temp.0.join("missing"), None));
    }

    #[test]
    fn a_replaced_program_is_deleted_once_it_doesnt_run() {
        let temp = Temp::new("replaced");
        for name in ["My VR.exe", "My VR.exe.replaced-0", "My VR.exe.replaced-12", "My VR.exe.replaced-", "My VR.exe.replaced-old", "openvrx.exe.replaced-0"] {
            std::fs::write(temp.0.join(name), "x").unwrap();
        }
        let program = temp.0.join("My VR.exe");
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // As a program that runs: nobody may delete it.
            let running = std::fs::File::options().read(true).share_mode(1).open(temp.0.join("My VR.exe.replaced-12")).unwrap();
            assert!(!remove_replaced(&program));
            drop(running);
        }
        assert!(remove_replaced(&program));
        assert_eq!(temp.files(), ["My VR.exe", "My VR.exe.replaced-", "My VR.exe.replaced-old", "openvrx.exe.replaced-0"]);
    }
}
