//! OpenVRX's own copy of SteamVR's drivers, so that it doesn't need SteamVR.
//!
//! SteamVR's drivers (`lighthouse`, `oculus`, `gamepad`, `vrlink`, …) and the
//! files of SteamVR they use are kept in the folder `steamvr` of OpenVRX's
//! folder, laid out as SteamVR lays them out:
//!
//! - `drivers`, every driver that came with SteamVR;
//! - `resources`, the settings drivers start from, icons, models of
//!   devices, input profiles; not the web pages of SteamVR's own windows;
//! - `bin\win64\*.dll`, libraries that drivers load from there, such as
//!   `SDL2.dll` for `gamepad`;
//! - `tools\lighthouse`, the firmware files and SteamVR's updater, which
//!   OpenVRX's "Update device" runs as SteamVR does ([`crate::firmware`]).
//!
//! Once the copy is whole, OpenVRX takes all of that from it and SteamVR's
//! folder isn't used: SteamVR can be updated, moved or uninstalled.  While
//! SteamVR is there, the copy is brought up to date from it each time
//! OpenVRX starts, before any driver is loaded.
//!
//! Nothing of this is part of OpenVRX or goes anywhere else: it is what the
//! user installed with SteamVR, on the same PC.  Files are hard links where
//! the disk allows, which take no room; else they are copied.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::json;

/// The copy's folder in OpenVRX's folder.
pub const FOLDER: &str = "steamvr";
/// Written last: without it the copy isn't used.
const WHOLE: &str = "openvrx-copy.json";
/// Folders of `resources` that only SteamVR's own windows use.
const NOT_NEEDED: [&str; 1] = ["webinterface"];
/// Endings of files that are looked at themselves at every start: what drivers
/// run and are set up with.  They are few; the thousands of others are
/// pictures, models and the like.
const LOOKED_AT: [&str; 5] = ["dll", "exe", "ax", "vrsettings", "vrdrivermanifest"];

/// OpenVRX's folder, as `openvrx_core::logging::runtime_dir` finds it (this
/// crate doesn't depend on core).
fn openvrx_folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OPENVRX_HOME") {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join("OpenVRX"))
}

/// Where the copy is, or would be.
pub fn folder() -> Option<PathBuf> {
    openvrx_folder().map(|dir| dir.join(FOLDER))
}

/// The copy, once it is whole.
pub fn usable() -> Option<PathBuf> {
    folder().filter(|copy| is_whole(copy))
}

fn is_whole(copy: &Path) -> bool {
    copy.join(WHOLE).is_file() && copy.join("drivers").is_dir()
}

/// What bringing the copy up to date did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Mirrored {
    /// Files made as hard links.
    pub linked: usize,
    /// Files copied.
    pub copied: usize,
    /// Files that were up to date.
    pub unchanged: usize,
    /// Files that couldn't be made, and why.
    pub failed: Vec<String>,
}

impl Mirrored {
    pub fn changed(&self) -> usize {
        self.linked + self.copied
    }
}

/// Bring the copy in `to` up to date with SteamVR in `from`, and mark it
/// whole when nothing failed.  Files that SteamVR no longer has stay.
pub fn mirror(from: &Path, to: &Path) -> Mirrored {
    let mut done = Mirrored::default();
    let lighthouse_tools = Path::new("tools").join("lighthouse");
    let folders = [(Path::new("drivers"), &[] as &[&str]), (Path::new("resources"), &NOT_NEEDED), (&lighthouse_tools, &[])];
    let list = |place: &Path| {
        let mut files = Vec::new();
        folders.iter().for_each(|(folder, skip)| collect(&place.join(folder), folder, skip, &mut files));
        files
    };
    let mut files = list(from);
    // This runs before anything else at every start, and nearly always finds
    // thousands of files as they were.  Listing the folders says so at once;
    // opening each file on both sides took seconds.  A listing can be old,
    // though: a hard link to a file that was changed under its other name, and
    // then replaced there by what it was before, looks unchanged.
    let there: HashMap<PathBuf, Option<Stamp>> = list(to).into_iter().collect();
    let programs = Path::new("bin").join("win64");
    if let Ok(entries) = fs::read_dir(from.join(&programs)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_library = Path::new(&name).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("dll"));
            if is_library && entry.path().is_file() {
                files.push((programs.join(name), None));
            }
        }
    }
    files.push((Path::new("bin").join("version.txt"), None));
    for (relative, stamp) in files {
        let looked_at = relative.extension().is_some_and(|ending| LOOKED_AT.iter().any(|known| ending.eq_ignore_ascii_case(known)));
        if !looked_at && stamp.is_some() && there.get(&relative) == Some(&stamp) {
            done.unchanged += 1;
            continue;
        }
        let (source, target) = (from.join(&relative), to.join(&relative));
        if !source.is_file() {
            continue;
        }
        match bring(&source, &target) {
            Ok(Brought::Unchanged) => done.unchanged += 1,
            Ok(Brought::Linked) => done.linked += 1,
            Ok(Brought::Copied) => done.copied += 1,
            Err(error) => done.failed.push(format!("{}: {error}", relative.display())),
        }
    }
    if done.failed.is_empty() {
        let version = fs::read_to_string(from.join("bin").join("version.txt")).unwrap_or_default();
        let mark = json!({ "from": from.to_string_lossy(), "steamvr_version": version.trim(), "files": done.linked + done.copied + done.unchanged });
        if let Err(error) = fs::write(to.join(WHOLE), serde_json::to_string_pretty(&mark).unwrap_or_default()) {
            done.failed.push(format!("{WHOLE}: {error}"));
        }
    }
    done
}

/// Every file below `folder`, as paths below `relative`, leaving out the
/// folders in `skip` at the top, with what the listing says about each.  That
/// can be old for a file with several names, so only two that agree count.
fn collect(folder: &Path, relative: &Path, skip: &[&str], files: &mut Vec<(PathBuf, Option<Stamp>)>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if skip.iter().any(|skipped| name.eq_ignore_ascii_case(skipped)) {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            collect(&entry.path(), &relative.join(&name), &[], files);
        } else if kind.is_file() {
            files.push((relative.join(name), entry.metadata().ok().and_then(|meta| stamp_of(&meta))));
        }
    }
}

enum Brought {
    Unchanged,
    Linked,
    Copied,
}

/// Size and time of change of a file.
type Stamp = (u64, SystemTime);

fn stamp(path: &Path) -> Option<Stamp> {
    stamp_of(&fs::metadata(path).ok()?)
}

fn stamp_of(meta: &fs::Metadata) -> Option<Stamp> {
    Some((meta.len(), meta.modified().ok()?))
}

/// Make `target` what `source` is.
fn bring(source: &Path, target: &Path) -> std::io::Result<Brought> {
    let wanted = stamp(source).ok_or_else(|| std::io::Error::other("it can't be read"))?;
    if stamp(target) == Some(wanted) {
        return Ok(Brought::Unchanged);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    // A file in use, such as a library a program has loaded, can't be
    // replaced: the old one stays, and it's tried again next time.
    if target.exists() {
        fs::remove_file(target)?;
    }
    if fs::hard_link(source, target).is_ok() {
        return Ok(Brought::Linked);
    }
    let part = target.with_extension("openvrx-part");
    fs::copy(source, &part)?;
    fs::File::options().write(true).open(&part)?.set_modified(wanted.1)?;
    fs::rename(&part, target)?;
    Ok(Brought::Copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("openvrx-own-steamvr-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_copy_has_the_drivers_their_files_and_libraries_and_nothing_else() {
        let dir = temp("whole");
        let (steamvr, copy) = (dir.join("SteamVR"), dir.join("copy"));
        put(&steamvr.join("drivers/null/bin/win64/driver_null.dll"), "null");
        put(&steamvr.join("drivers/null/driver.vrdrivermanifest"), "{}");
        put(&steamvr.join("resources/settings/default.vrsettings"), "{}");
        put(&steamvr.join("resources/webinterface/index.html"), "web");
        put(&steamvr.join("bin/win64/SDL2.dll"), "sdl");
        put(&steamvr.join("bin/win64/vrserver.exe"), "server");
        put(&steamvr.join("bin/version.txt"), "123\n");
        put(&steamvr.join("tools/lighthouse/bin/win32/lighthouse_watchman_update.exe"), "updater");
        put(&steamvr.join("tools/other/tool.exe"), "other");
        assert!(!is_whole(&copy));

        let first = mirror(&steamvr, &copy);
        assert_eq!((first.changed(), first.unchanged, first.failed.len()), (6, 0, 0), "{first:?}");
        assert!(is_whole(&copy));
        assert_eq!(fs::read_to_string(copy.join("drivers/null/bin/win64/driver_null.dll")).unwrap(), "null");
        assert!(copy.join("bin/win64/SDL2.dll").is_file());
        assert!(!copy.join("bin/win64/vrserver.exe").exists(), "SteamVR's programs aren't needed");
        assert!(!copy.join("resources/webinterface").exists());
        assert!(copy.join("tools/lighthouse/bin/win32/lighthouse_watchman_update.exe").is_file(), "the firmware updater is");
        assert!(!copy.join("tools/other").exists(), "other tools aren't");

        let again = mirror(&steamvr, &copy);
        assert_eq!((again.changed(), again.unchanged), (0, 6), "nothing changed in SteamVR");

        // SteamVR is updated: a new file in place of the old.
        fs::remove_file(steamvr.join("drivers/null/bin/win64/driver_null.dll")).unwrap();
        put(&steamvr.join("drivers/null/bin/win64/driver_null.dll"), "newer null");
        let updated = mirror(&steamvr, &copy);
        assert_eq!(updated.changed(), 1);
        assert_eq!(fs::read_to_string(copy.join("drivers/null/bin/win64/driver_null.dll")).unwrap(), "newer null");

        // Somebody changes a driver where it is, and later puts the file back
        // that they had set aside.  The copy was a link to the changed one.
        let (driver, aside) = (steamvr.join("drivers/null/bin/win64/driver_null.dll"), dir.join("aside.dll"));
        let before = fs::metadata(&driver).unwrap().modified().unwrap();
        fs::copy(&driver, &aside).unwrap();
        fs::File::options().write(true).open(&aside).unwrap().set_modified(before).unwrap();
        fs::write(&driver, "changed in place").unwrap();
        fs::remove_file(&driver).unwrap();
        fs::rename(&aside, &driver).unwrap();
        mirror(&steamvr, &copy);
        assert_eq!(fs::read_to_string(copy.join("drivers/null/bin/win64/driver_null.dll")).unwrap(), "newer null");

        // SteamVR is gone: the copy stays whole.
        fs::remove_dir_all(&steamvr).unwrap();
        assert!(is_whole(&copy));
        let _ = fs::remove_dir_all(&dir);
    }
}
