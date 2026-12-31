//! OpenVRX's own list of applications: `applications.json` in its data folder.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::application::same_path;
use crate::files::replace_file;
use crate::{json, ScanProblem};

/// Name of the file.
const FILE: &str = "applications.json";
/// What a file that can't be read is renamed to.
const BROKEN: &str = "applications.broken.json";

/// A program that the user added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OwnProgram {
    /// Its key.
    pub key: String,
    /// Name to show.
    pub name: String,
    /// The program.
    pub path: PathBuf,
}

/// What is in the file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Content {
    /// Programs that the user added.
    pub programs: Vec<OwnProgram>,
    /// Manifests that programs registered, the latest last.
    pub manifest_paths: Vec<PathBuf>,
    /// Manifests that SteamVR has, and that a program took out of OpenVRX's
    /// list.  SteamVR's own list isn't touched.
    pub forgotten_manifests: Vec<PathBuf>,
    /// Keys of what starts along with OpenVRX.
    pub auto_launch: BTreeSet<String>,
    /// When OpenVRX started an application last, in seconds since 1970.
    pub last_launch: BTreeMap<String, u64>,
    /// Whether an application drew the world when it last used OpenVRX, or
    /// was something beside it.
    pub draws_world: BTreeMap<String, bool>,
}

/// The list, and where it is kept.
#[derive(Debug)]
pub(crate) struct Store {
    folder: PathBuf,
    content: Content,
    /// Why the file must not be written: it has something in it that couldn't
    /// be read and couldn't be put aside.
    locked: Option<String>,
}

impl Store {
    /// Read the list in `folder`, which doesn't have to exist.
    pub fn open(folder: PathBuf, problems: &mut Vec<ScanProblem>) -> Self {
        let path = folder.join(FILE);
        let mut store = Self { folder, content: Content::default(), locked: None };
        let text = match json::read_limited(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return store,
            Err(error) => {
                let message = format!("OpenVRX's list of applications can't be read, and won't be changed until it can: {error}");
                problems.push(ScanProblem::new(&path, message.clone()));
                store.locked = Some(message);
                return store;
            }
        };
        match json::parse(&text) {
            Ok(content) => store.content = content,
            Err(error) => {
                let aside = store.folder.join(BROKEN);
                let message = match std::fs::rename(&path, &aside) {
                    Ok(()) => {
                        let aside = aside.display();
                        format!("OpenVRX's list of applications was damaged ({error}) and starts anew. The old one is now {aside}.")
                    }
                    Err(failure) => {
                        let message = format!("OpenVRX's list of applications is damaged ({error}) and can't be put aside: {failure}");
                        store.locked = Some(message.clone());
                        message
                    }
                };
                problems.push(ScanProblem::new(&path, message));
            }
        }
        store
    }

    /// What is in the list.
    pub fn content(&self) -> &Content {
        &self.content
    }

    /// Change the list and write it.  When that fails nothing has changed.
    pub fn change(&mut self, edit: impl FnOnce(&mut Content)) -> io::Result<()> {
        let mut content = self.content.clone();
        edit(&mut content);
        if content == self.content {
            return Ok(());
        }
        if let Some(reason) = &self.locked {
            return Err(io::Error::other(reason.clone()));
        }
        // A name that isn't valid Unicode would be an error here.
        let text = serde_json::to_vec_pretty(&content)?;
        replace_file(&self.folder.join(FILE), &text)?;
        self.content = content;
        Ok(())
    }
}

/// Take a path out of a list; true when it was there.
pub(crate) fn take_out(list: &mut Vec<PathBuf>, path: &Path) -> bool {
    let before = list.len();
    list.retain(|other| !same_path(other, path));
    list.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    fn open(folder: &TempFolder) -> (Store, Vec<ScanProblem>) {
        let mut problems = Vec::new();
        let store = Store::open(folder.path().join("data"), &mut problems);
        (store, problems)
    }

    #[test]
    fn the_list_is_remembered() {
        let folder = TempFolder::new("store");
        let (mut store, problems) = open(&folder);
        assert_eq!((store.content(), problems.len()), (&Content::default(), 0));
        store.change(|_| {}).unwrap();
        assert!(!folder.path().join("data").exists(), "nothing had changed");
        store
            .change(|content| {
                content.programs.push(OwnProgram { key: "cube.exe".into(), name: "Würfel".into(), path: r"C:\Spiele\Cube.exe".into() });
                content.manifest_paths.push(r"C:\a.vrmanifest".into());
                content.auto_launch.insert("maker.panel".into());
                content.last_launch.insert("cube.exe".into(), 5);
            })
            .unwrap();
        let (again, problems) = open(&folder);
        assert_eq!((again.content(), problems.len()), (store.content(), 0));
    }

    #[test]
    fn a_damaged_list_is_put_aside_and_not_lost() {
        let folder = TempFolder::new("store-broken");
        folder.write(r"data\applications.json", "{ \"programs\": [ half");
        let (mut store, problems) = open(&folder);
        assert!(problems[0].message.contains("starts anew"));
        store.change(|content| content.manifest_paths.push("x".into())).unwrap();
        assert!(std::fs::read_to_string(folder.at(r"data\applications.broken.json")).unwrap().ends_with("half"));
        assert_eq!(open(&folder).1, []);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_never_overwritten() {
        let folder = TempFolder::new("store-locked");
        std::fs::create_dir_all(folder.at(r"data\applications.json")).unwrap();
        let (mut store, problems) = open(&folder);
        assert_eq!(problems.len(), 1);
        assert!(store.change(|content| content.manifest_paths.push("x".into())).is_err());
        assert_eq!(store.content(), &Content::default());
    }

    #[cfg(windows)]
    #[test]
    fn paths_are_taken_out_however_they_are_written() {
        let mut list = vec![PathBuf::from(r"C:\A\app.vrmanifest"), PathBuf::from(r"C:\b")];
        assert!(take_out(&mut list, Path::new("c:/a/APP.vrmanifest")));
        assert!(!take_out(&mut list, Path::new("c:/a/app.vrmanifest")));
        assert_eq!(list, [Path::new(r"C:\b")]);
    }
}
