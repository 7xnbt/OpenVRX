//! OpenXR's default runtime on Linux: the file `openxr/1/active_runtime.json`
//! in the user's folder for settings, or in one of the system's.  It is the
//! runtime's manifest or a link to it.
//!
//! A file for one kind of processor (`active_runtime.x86_64.json`) comes
//! before the general one, wherever it is, but older loaders don't know about
//! it.  So OpenVRX takes the place of the general one, and of the other only
//! when there is one.  All of that belongs to the user, so it takes no rights.

use std::fs::Permissions;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{io_error, DefaultError, Restored};
use crate::application::same_path;
use crate::files::{replace_by_link, replace_entry};
use crate::linux::config_home;

/// The file for all programs.
const GENERAL: &str = "active_runtime.json";
/// The file for 64-bit programs.
pub(super) const KEY: &str = "active_runtime.x86_64.json";
/// The same for 32-bit programs.
pub(super) const KEY_32: &str = "active_runtime.i686.json";

/// Where the default is.
#[derive(Debug)]
pub(super) struct Place {
    /// The user's folder.
    pub user: PathBuf,
    /// The system's folders, which come after it.
    pub system: Vec<PathBuf>,
}

/// The one of this PC.
pub(super) fn of_this_pc() -> Option<Place> {
    let below = |folder: PathBuf| folder.join("openxr").join("1");
    let variable = std::env::var_os("XDG_CONFIG_DIRS").filter(|folders| !folders.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
    // The last two are where the loader looks when none of the others has it.
    let system = std::env::split_paths(&variable).filter(|folder| folder.is_absolute()).chain(["/usr/local/etc".into(), "/etc".into()]);
    Some(Place { user: below(config_home()?), system: system.map(below).collect() })
}

/// What was there before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Saved {
    /// OpenVRX's manifest.
    ours: PathBuf,
    /// The user's files that lead to it, with what they were.
    files: Vec<(String, Was)>,
}

/// What a file was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Was {
    /// There was none.
    Missing,
    /// A link that leads there, as it was written.
    Link(PathBuf),
    /// A file with this in it and these permissions.
    File { content: String, mode: u32 },
}

impl Place {
    fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.user).chain(&self.system)
    }

    /// The names of the user's files that have to lead to OpenVRX.
    fn names(&self) -> Vec<&'static str> {
        let special = self.folders().any(|folder| folder.join(KEY).symlink_metadata().is_ok());
        [Some(GENERAL), special.then_some(KEY)].into_iter().flatten().collect()
    }
}

/// The default runtime's manifest.
pub(super) fn present(place: &Place, name: &str) -> Option<PathBuf> {
    let find = |name: &str| place.folders().map(|folder| folder.join(name)).find(|file| file.is_file());
    let file = find(name).or_else(|| find(GENERAL))?;
    Some(target(&file).unwrap_or(file))
}

/// Where a link leads; `None` when it is none.
fn target(file: &Path) -> Option<PathBuf> {
    let written = std::fs::read_link(file).ok()?;
    let mut path = file.parent()?.to_owned();
    for part in written.components() {
        match part {
            Component::CurDir => {}
            part => path.push(part),
        }
    }
    Some(path)
}

fn read(file: &Path) -> Result<Was, DefaultError> {
    if let Ok(link) = std::fs::read_link(file) {
        return Ok(Was::Link(link));
    }
    let mode = |file: &Path| std::io::Result::Ok(std::fs::metadata(file)?.permissions().mode() & 0o7777);
    match std::fs::read(file).and_then(|content| Ok((content, mode(file)?))) {
        Ok((content, mode)) => {
            let broken = |_| DefaultError::Broken { path: file.to_owned(), reason: "it isn't text".into() };
            String::from_utf8(content).map(|content| Was::File { content, mode }).map_err(broken)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Was::Missing),
        Err(error) => Err(io_error(format!("The default OpenXR runtime in {} can't be read", file.display()))(error)),
    }
}

fn leads_to(file: &Path, manifest: &Path) -> bool {
    target(file).is_some_and(|target| same_path(&target, manifest))
}

/// What to save, or `None` when there is nothing to do.
pub(super) fn plan(place: &Place, ours: &Path, earlier: Option<&Saved>) -> Result<Option<Saved>, DefaultError> {
    let names = place.names();
    if names.iter().all(|name| leads_to(&place.user.join(name), ours)) {
        return Ok(None);
    }
    let was = |name: &str| {
        let file = place.user.join(name);
        // OpenVRX may have it already, also from another folder before an
        // update.
        let saved = earlier.filter(|saved| leads_to(&file, &saved.ours)).and_then(|saved| saved.files.iter().find(|(other, _)| other == name));
        match saved {
            Some((_, was)) => Ok(was.clone()),
            None if leads_to(&file, ours) => Ok(Was::Missing),
            None => read(&file),
        }
    };
    let files = names.iter().map(|name| Ok(((*name).to_owned(), was(name)?))).collect::<Result<_, DefaultError>>()?;
    Ok(Some(Saved { ours: ours.to_owned(), files }))
}

/// Make our manifest the default.
pub(super) fn write(place: &Place, saved: &Saved) -> Result<(), DefaultError> {
    for (index, (name, _)) in saved.files.iter().enumerate() {
        let file = place.user.join(name);
        if let Err(error) = replace_by_link(&file, &saved.ours) {
            // All of them or none.
            for (name, was) in &saved.files[..index] {
                if let Err(error) = put_back(&place.user.join(name), was) {
                    tracing::warn!(name, "after the default OpenXR runtime couldn't be changed: {error}");
                }
            }
            return Err(cannot_change(&file)(error));
        }
    }
    Ok(())
}

/// Put back what was there.
pub(super) fn restore(place: &Place, saved: &Saved) -> Result<Restored, DefaultError> {
    let mut restored = Restored::AsItWas;
    for (name, was) in &saved.files {
        let file = place.user.join(name);
        if leads_to(&file, &saved.ours) {
            put_back(&file, was)?;
        } else if read(&file).ok().as_ref() != Some(was) {
            restored = Restored::ChangedByOthers;
        }
    }
    // They may have been made for this.  An empty one says nothing, so it
    // doesn't matter whose it was, and one that isn't empty stays.
    for folder in place.user.ancestors().take(2) {
        if std::fs::remove_dir(folder).is_err() {
            break;
        }
    }
    Ok(restored)
}

fn put_back(file: &Path, was: &Was) -> Result<(), DefaultError> {
    match was {
        Was::Missing => std::fs::remove_file(file),
        Was::Link(target) => replace_by_link(file, target),
        Was::File { content, mode } => {
            replace_entry(file, content.as_bytes()).and_then(|()| std::fs::set_permissions(file, Permissions::from_mode(*mode)))
        }
    }
    .map_err(cannot_change(file))
}

fn cannot_change(file: &Path) -> impl FnOnce(std::io::Error) -> DefaultError {
    io_error(format!("The default OpenXR runtime in {} can't be changed", file.display()))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{files, Pc};
    use super::super::*;
    use super::{GENERAL, KEY};
    use std::fs::Permissions;
    use std::os::unix::fs::{symlink, PermissionsExt};

    impl Pc {
        fn user(&self, name: &str) -> PathBuf {
            self.defaults.machine.user.join(name)
        }

        fn is_ours(&self, name: &str) -> bool {
            std::fs::read_link(self.user(name)).is_ok_and(|target| target == self.files.openxr_manifest)
        }
    }

    #[test]
    fn a_link_to_another_runtime_comes_back_as_it_was() {
        let pc = Pc::new("openxr-link");
        let other = pc.folder.write("etc/other/runtime.json", "{}");
        std::fs::create_dir_all(pc.user("")).unwrap();
        let written = Path::new("../../../etc/other/./runtime.json");
        symlink(written, pc.user(GENERAL)).unwrap();
        let present = pc.defaults.present().openxr.unwrap();
        assert_eq!(std::fs::canonicalize(present).unwrap(), std::fs::canonicalize(&other).unwrap());
        pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
        assert!(pc.is_ours(GENERAL) && !pc.user(KEY).exists());
        assert_eq!(pc.defaults.present().openxr.as_ref(), Some(&pc.files.openxr_manifest));
        // After an update, and once more, it is still that one that comes back.
        let newer = files(&pc.folder, "newer");
        pc.defaults.make(DefaultOf::OpenXr, &newer).unwrap();
        pc.defaults.make(DefaultOf::OpenXr, &newer).unwrap();
        assert_eq!(pc.defaults.present().openxr.as_ref(), Some(&newer.openxr_manifest));
        assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::AsItWas);
        assert_eq!(std::fs::read_link(pc.user(GENERAL)).unwrap(), written);
        assert_eq!(std::fs::read(&other).unwrap(), b"{}", "the other runtime's own file is never touched");
        assert!(pc.nothing_is_saved());
        assert_eq!(std::fs::read_dir(pc.user("")).unwrap().count(), 1);
    }

    #[test]
    fn a_file_comes_back_with_what_was_in_it() {
        let pc = Pc::new("openxr-file");
        let text = "{ \"runtime\": { \"library_path\": \"/usr/lib/ü.so\" } }\n";
        std::fs::create_dir_all(pc.user("")).unwrap();
        std::fs::write(pc.user(GENERAL), text).unwrap();
        std::fs::set_permissions(pc.user(GENERAL), Permissions::from_mode(0o600)).unwrap();
        assert_eq!(pc.defaults.present().openxr, Some(pc.user(GENERAL)));
        pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
        assert!(pc.is_ours(GENERAL));
        assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::AsItWas);
        let about = pc.user(GENERAL).symlink_metadata().unwrap();
        assert!(about.is_file() && about.permissions().mode() & 0o7777 == 0o600, "{about:?}");
        assert_eq!(std::fs::read_to_string(pc.user(GENERAL)).unwrap(), text);
        std::fs::write(pc.user(GENERAL), b"\xFF").unwrap();
        assert!(matches!(pc.defaults.make(DefaultOf::OpenXr, &pc.files), Err(DefaultError::Broken { .. })));
        assert_eq!(std::fs::read(pc.user(GENERAL)).unwrap(), b"\xFF");
    }

    #[test]
    fn a_file_for_this_processor_is_not_forgotten() {
        let pc = Pc::new("openxr-processor");
        let system = pc.defaults.machine.system[0].join(KEY);
        std::fs::create_dir_all(system.parent().unwrap()).unwrap();
        std::fs::write(&system, "{}").unwrap();
        assert_eq!(pc.defaults.present().openxr.as_ref(), Some(&system));
        pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
        assert!(pc.is_ours(GENERAL) && pc.is_ours(KEY));
        assert_eq!(pc.defaults.present().openxr.as_ref(), Some(&pc.files.openxr_manifest));
        assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::AsItWas);
        assert!(!pc.user("").exists(), "the folders were made for this");
        assert_eq!(pc.defaults.present().openxr, Some(system));
    }

    #[test]
    fn a_runtime_that_took_over_stays() {
        let pc = Pc::new("openxr-others");
        pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
        std::fs::remove_file(pc.user(GENERAL)).unwrap();
        symlink("/other/runtime.json", pc.user(GENERAL)).unwrap();
        assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::ChangedByOthers);
        assert_eq!(std::fs::read_link(pc.user(GENERAL)).unwrap(), Path::new("/other/runtime.json"));
        assert!(pc.nothing_is_saved());
    }

    #[test]
    fn what_cannot_be_changed_leaves_everything_as_it_was() {
        let pc = Pc::new("openxr-refused");
        // A file where the folder would have to be.
        pc.folder.write("home/openxr", "in the way");
        assert!(matches!(pc.defaults.make(DefaultOf::OpenXr, &pc.files), Err(DefaultError::Io { .. })));
        assert!(pc.nothing_is_saved(), "there is nothing to take back");
        std::fs::remove_file(pc.folder.at("home/openxr")).unwrap();
        // The second of the two can't be replaced: neither changes.
        std::fs::create_dir_all(pc.user(KEY)).unwrap();
        std::fs::write(pc.user(KEY).join("x"), "").unwrap();
        assert!(pc.defaults.make(DefaultOf::OpenXr, &pc.files).is_err());
        assert!(pc.user(GENERAL).symlink_metadata().is_err() && pc.nothing_is_saved());
    }
}
