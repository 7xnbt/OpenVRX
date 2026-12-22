//! A folder for each driver's own files.
//!
//! SteamVR gives every driver a folder in its settings folder; the
//! `lighthouse` driver keeps the calibration of every device and the places
//! of the base stations there.  OpenVRX has folders of its own, so that
//! nothing a driver does here changes what SteamVR finds.  The first time,
//! a folder starts as a copy of SteamVR's, which spares the user from
//! setting up the base stations again.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::marker::file_name;

/// Most files copied for one driver.  More than that isn't configuration.
const MOST_FILES: usize = 2000;
/// Most bytes copied for one driver.
const MOST_BYTES: u64 = 64 * 1024 * 1024;

/// What a copy has come to so far.
#[derive(Debug, Default)]
struct Copied {
    files: usize,
    bytes: u64,
}

/// The folder for a driver's files, below `folders`.  It's made when it
/// doesn't exist yet, from SteamVR's folder for this driver if there is one
/// in `steamvr_config`.
pub(crate) fn prepare(folders: &Path, driver: &str, steamvr_config: Option<&Path>) -> io::Result<PathBuf> {
    let folder = folders.join(file_name(driver));
    if folder.is_dir() {
        return Ok(folder);
    }
    fs::create_dir_all(folders)?;
    let Some(theirs) = steamvr_config.map(|config| config.join(driver)).filter(|path| path.is_dir()) else {
        fs::create_dir(&folder)?;
        return Ok(folder);
    };
    // Under another name until it's complete: what is interrupted half way
    // must not be taken for a finished copy next time.
    let unfinished = folders.join(format!("{}.unfinished", file_name(driver)));
    if unfinished.exists() {
        fs::remove_dir_all(&unfinished)?;
    }
    let mut copied = Copied::default();
    match copy(&theirs, &unfinished, &mut copied) {
        Ok(()) => {
            fs::rename(&unfinished, &folder)?;
            let (files, bytes) = (copied.files, copied.bytes);
            if files > 0 {
                tracing::info!(driver, files, bytes, from = %theirs.display(), "copied the files SteamVR keeps for a driver");
            }
        }
        Err(error) => {
            tracing::warn!(
                driver,
                %error,
                "the files SteamVR keeps for this driver can't be copied, so it starts without them; to try again, delete {}",
                folder.display()
            );
            if unfinished.exists() {
                fs::remove_dir_all(&unfinished)?;
            }
            fs::create_dir(&folder)?;
        }
    }
    Ok(folder)
}

fn copy(from: &Path, to: &Path, copied: &mut Copied) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        // Links aren't followed: one could lead anywhere, even back here.
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy(&entry.path(), &target, copied)?;
        } else if kind.is_file() {
            copied.files += 1;
            copied.bytes += entry.metadata()?.len();
            if copied.files > MOST_FILES || copied.bytes > MOST_BYTES {
                return Err(io::Error::other(format!("there is too much in {}", from.display())));
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn steamvrs_files_are_copied_once() {
        let temp = TempFolder::new("config-copy");
        let (theirs, ours) = (temp.path().join("config"), temp.path().join("ours"));
        write(&theirs.join("lighthouse/db.json"), "1");
        write(&theirs.join("lighthouse/lhr-1/config.json"), "2");
        let folder = prepare(&ours, "lighthouse", Some(&theirs)).unwrap();
        assert_eq!(folder, ours.join("lighthouse"));
        assert_eq!(fs::read_to_string(folder.join("lhr-1/config.json")).unwrap(), "2");

        // From now on they are two different things.
        write(&folder.join("db.json"), "changed here");
        write(&theirs.join("lighthouse/lhr-1/config.json"), "changed there");
        assert_eq!(prepare(&ours, "lighthouse", Some(&theirs)).unwrap(), folder);
        assert_eq!(fs::read_to_string(theirs.join("lighthouse/db.json")).unwrap(), "1");
        assert_eq!(fs::read_to_string(folder.join("lhr-1/config.json")).unwrap(), "2");
    }

    #[test]
    fn a_driver_steamvr_keeps_nothing_for_gets_an_empty_folder() {
        let temp = TempFolder::new("config-empty");
        let folder = prepare(&temp.path().join("ours"), "Beacon Thing", Some(temp.path())).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        assert!(prepare(&temp.path().join("ours"), "other", None).unwrap().is_dir());
    }

    #[test]
    fn half_a_copy_is_done_again() {
        let temp = TempFolder::new("config-half");
        let (theirs, ours) = (temp.path().join("config"), temp.path().join("ours"));
        write(&theirs.join("mine/a"), "a");
        write(&ours.join("mine.unfinished/stray"), "x");
        let folder = prepare(&ours, "mine", Some(&theirs)).unwrap();
        assert!(folder.join("a").is_file() && !folder.join("stray").exists());
        assert!(!ours.join("mine.unfinished").exists());
    }

    #[test]
    fn too_much_is_left_out_entirely() {
        let temp = TempFolder::new("config-large");
        let theirs = temp.path().join("config");
        write(&theirs.join("mine/small"), "a");
        let large = fs::File::create(theirs.join("mine/large")).unwrap();
        large.set_len(MOST_BYTES + 1).unwrap();
        let folder = prepare(&temp.path().join("ours"), "mine", Some(&theirs)).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    }
}
