//! What SteamVR keeps about applications.  It is only read: OpenVRX has lists
//! of its own.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{json, ScanProblem};

/// The file in which OpenVR's library looks up the runtime
/// (`%LOCALAPPDATA%\openvr\openvrpaths.vrpath`).  Of each list the first
/// entry counts.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct PathFile {
    /// Folders of runtimes.
    pub runtime: Vec<PathBuf>,
    /// Folders with the runtime's settings.
    pub config: Vec<PathBuf>,
}

/// What SteamVR has noted about an application.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Noted {
    /// It starts along with SteamVR.
    pub auto_launch: bool,
    /// When SteamVR started it last, in seconds since 1970; 0 for never.
    pub last_launch: u64,
}

/// SteamVR's folder for settings, when there is one.
pub(crate) fn config_folder(path_file: Option<&Path>, steam: Option<&Path>) -> Option<PathBuf> {
    let noted = path_file.and_then(|path| match json::read::<PathFile>(path) {
        // SteamVR writes it with a slash at the end.
        Ok(paths) => paths.config.first().map(|folder| folder.components().collect()),
        Err(error) => {
            tracing::debug!(path = %path.display(), error, "the list of OpenVR's folders can't be read");
            None
        }
    });
    noted.into_iter().chain(steam.map(|steam| steam.join("config"))).find(|folder| folder.join("appconfig.json").is_file())
}

/// The manifests that are registered with SteamVR.
pub(crate) fn manifests(config: &Path, problems: &mut Vec<ScanProblem>) -> Vec<PathBuf> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct List {
        manifest_paths: Vec<PathBuf>,
    }
    let path = config.join("appconfig.json");
    match json::read::<List>(&path) {
        Ok(list) => list.manifest_paths,
        Err(error) => {
            problems.push(ScanProblem::new(&path, format!("SteamVR's list of applications can't be read: {error}")));
            Vec::new()
        }
    }
}

/// What SteamVR has noted about the application `key`.
pub(crate) fn noted(config: &Path, key: &str) -> Noted {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct File {
        autolaunch: bool,
        /// A number in quotes.
        last_launch_time: String,
    }
    let path = config.join("vrappconfig").join(format!("{key}.vrappconfig"));
    // Most applications have none, and it is only shown.
    match std::fs::metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Noted::default(),
        _ => {}
    }
    match json::read::<File>(&path) {
        Ok(file) => Noted { auto_launch: file.autolaunch, last_launch: file.last_launch_time.trim().parse().unwrap_or(0) },
        Err(error) => {
            tracing::debug!(path = %path.display(), error, "SteamVR's note about an application can't be read");
            Noted::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn steamvrs_settings_are_where_openvr_says_or_in_steams_folder() {
        let folder = TempFolder::new("steamvr");
        let file = folder.path().join("openvrpaths.vrpath");
        assert_eq!(config_folder(None, None), None);
        assert_eq!(config_folder(Some(&file), Some(folder.path())), None);
        folder.write(r"config\appconfig.json", "{}");
        let in_steam = Some(folder.path().join("config"));
        assert_eq!(config_folder(Some(&file), Some(folder.path())), in_steam);
        folder.write("openvrpaths.vrpath", "broken");
        assert_eq!(config_folder(Some(&file), Some(folder.path())), in_steam);

        folder.write(r"elsewhere\appconfig.json", "{}");
        let elsewhere = folder.path().join("elsewhere");
        let text = serde_json::json!({ "config": [format!("{}/", elsewhere.display())], "runtime": ["x"], "version": 1 });
        folder.write("openvrpaths.vrpath", text.to_string());
        assert_eq!(config_folder(Some(&file), Some(folder.path())).as_deref(), Some(elsewhere.as_path()));
        assert!(!config_folder(Some(&file), None).unwrap().to_string_lossy().ends_with('/'));
    }

    #[test]
    fn lists_and_notes_are_read_and_broken_ones_reported() {
        let folder = TempFolder::new("steamvr-lists");
        let mut problems = Vec::new();
        folder.write("appconfig.json", r#"{ "manifest_paths": [ "C:\\a\\a.vrmanifest", "D:\\b.vrmanifest" ] }"#);
        assert_eq!(manifests(folder.path(), &mut problems), [Path::new(r"C:\a\a.vrmanifest"), Path::new(r"D:\b.vrmanifest")]);
        assert_eq!(problems, []);
        folder.write("appconfig.json", "{ \"manifest_paths\": 1 }");
        assert!(manifests(folder.path(), &mut problems).is_empty());
        assert_eq!(problems.len(), 1);

        folder.write(r"vrappconfig\maker.panel.vrappconfig", r#"{ "autolaunch": true, "last_launch_time": "1766000000" }"#);
        folder.write(r"vrappconfig\broken.vrappconfig", "{");
        assert_eq!(noted(folder.path(), "maker.panel"), Noted { auto_launch: true, last_launch: 1_766_000_000 });
        assert_eq!(noted(folder.path(), "broken"), Noted::default());
        assert_eq!(noted(folder.path(), "missing"), Noted::default());
    }
}
