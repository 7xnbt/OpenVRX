//! OpenVRX's own copy of SteamVR's drivers, so that it doesn't need SteamVR.
//!
//! SteamVR's drivers (`lighthouse`, `oculus`, `gamepad`, `vrlink`, …) and the
//! files of SteamVR they use are kept in the folder `steamvr` of OpenVRX's
//! folder, laid out as SteamVR lays them out:
//!
//! - `drivers`, every driver that came with SteamVR;
//! - `resources`, the settings drivers start from, icons, models of
//!   devices, input profiles; not the web pages of SteamVR's own windows;
//! - `bin\win64\*.dll` (`bin/linux64/*.so*` on Linux), libraries that drivers
//!   load from there, such as `SDL2.dll` for `gamepad`;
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
//! the disk allows, which take no room; else they are copied.  Symbolic links
//! on Linux, by which libraries have several names, stay links.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::json;

#[cfg(target_os = "linux")]
mod linux;

/// The copy's folder in OpenVRX's folder.
pub const FOLDER: &str = "steamvr";
/// Written last, and taken away before anything is changed: without it the
/// copy isn't used, as it may be a mixture of two versions of SteamVR.
const WHOLE: &str = "openvrx-copy.json";
/// Folders of `resources` that only SteamVR's own windows use.
const NOT_NEEDED: [&str; 1] = ["webinterface"];
/// Endings of files that are looked at themselves at every start: what drivers
/// run and are set up with.  They are few; the thousands of others are
/// pictures, models and the like.
const LOOKED_AT: [&str; 5] = ["dll", "exe", "ax", "vrsettings", "vrdrivermanifest"];
/// The folder in `bin` with SteamVR's programs and libraries for this system.
const PROGRAMS: &str = if cfg!(windows) { "win64" } else { "linux64" };

fn is_looked_at(file: &Path) -> bool {
    let known = file.extension().is_some_and(|ending| LOOKED_AT.iter().any(|known| ending.eq_ignore_ascii_case(known)));
    #[cfg(target_os = "linux")]
    let known = known || linux::is_library_or_program(file);
    known
}

fn is_library(name: &Path) -> bool {
    #[cfg(target_os = "linux")]
    return linux::is_library(name);
    #[cfg(not(target_os = "linux"))]
    name.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
}

/// OpenVRX's folder, as `openvrx_core::logging::runtime_dir` finds it (this
/// crate doesn't depend on core).  On Linux it is the one for data, as this is
/// far more than state: `$XDG_DATA_HOME/openvrx`.
fn openvrx_folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OPENVRX_HOME") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(target_os = "linux")]
    return crate::steamvr::xdg_folder("XDG_DATA_HOME", ".local/share").map(|data| data.join("openvrx"));
    #[cfg(not(target_os = "linux"))]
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

/// The mark that the copy is whole.
struct Mark {
    file: PathBuf,
    gone: bool,
}

impl Mark {
    /// To be called before each change of the copy.  When this fails nothing
    /// may be changed: OpenVRX could end at any moment, and the next one would
    /// use what is there.
    fn take_away(&mut self) -> std::io::Result<()> {
        if self.gone {
            return Ok(());
        }
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(std::io::Error::new(error.kind(), format!("{WHOLE} can't be removed first: {error}")))
            }
            _ => {
                self.gone = true;
                Ok(())
            }
        }
    }
}

/// Bring the copy in `to` up to date with SteamVR in `from`, and mark it
/// whole when nothing failed.  Files that SteamVR no longer has stay.
///
/// Files that are the same one under two names need no thought here: Steam
/// puts new files in place of those it changes, and one that is changed where
/// it is has changed in both folders.
pub fn mirror(from: &Path, to: &Path) -> Mirrored {
    let mut done = Mirrored::default();
    let mut mark = Mark { file: to.join(WHOLE), gone: false };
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
    let programs = Path::new("bin").join(PROGRAMS);
    if let Ok(entries) = fs::read_dir(from.join(&programs)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            // Links are brought afterwards.
            let is_link = cfg!(target_os = "linux") && entry.file_type().is_ok_and(|kind| kind.is_symlink());
            if is_library(Path::new(&name)) && !is_link && entry.path().is_file() {
                files.push((programs.join(name), None));
            }
        }
    }
    files.push((Path::new("bin").join("version.txt"), None));
    for (relative, stamp) in files {
        if !is_looked_at(&relative) && stamp.is_some() && there.get(&relative) == Some(&stamp) {
            done.unchanged += 1;
            continue;
        }
        let (source, target) = (from.join(&relative), to.join(&relative));
        if !source.is_file() {
            continue;
        }
        match bring(&source, &target, &mut mark) {
            Ok(Brought::Unchanged) => done.unchanged += 1,
            Ok(Brought::Linked) => done.linked += 1,
            Ok(Brought::Copied) => done.copied += 1,
            Err(error) => done.failed.push(format!("{}: {error}", relative.display())),
        }
    }
    #[cfg(target_os = "linux")]
    linux::bring_links(from, to, &folders, &mut mark, &mut done);
    if done.failed.is_empty() {
        let version = fs::read_to_string(from.join("bin").join("version.txt")).unwrap_or_default();
        let text = json!({ "from": from.to_string_lossy(), "steamvr_version": version.trim(), "files": done.linked + done.copied + done.unchanged });
        if let Err(error) = fs::write(&mark.file, serde_json::to_string_pretty(&text).unwrap_or_default()) {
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
fn bring(source: &Path, target: &Path, mark: &mut Mark) -> std::io::Result<Brought> {
    let wanted = stamp(source).ok_or_else(|| std::io::Error::other("it can't be read"))?;
    if stamp(target) == Some(wanted) {
        return Ok(Brought::Unchanged);
    }
    mark.take_away()?;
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
    // The copy may be read-only, as the file is; Linux changes its times also
    // through a file that is open for reading.
    #[cfg(target_os = "linux")]
    let opened = fs::File::open(&part)?;
    #[cfg(not(target_os = "linux"))]
    let opened = fs::File::options().write(true).open(&part)?;
    opened.set_modified(wanted.1)?;
    drop(opened);
    fs::rename(&part, target)?;
    Ok(Brought::Copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRIVER: &str = if cfg!(windows) { "drivers/null/bin/win64/driver_null.dll" } else { "drivers/null/bin/linux64/driver_null.so" };
    const LIBRARY: &str = if cfg!(windows) { "bin/win64/SDL2.dll" } else { "bin/linux64/libSDL2-2.0.so.0" };
    const SERVER: &str = if cfg!(windows) { "bin/win64/vrserver.exe" } else { "bin/linux64/vrserver" };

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
        put(&steamvr.join(DRIVER), "null");
        put(&steamvr.join("drivers/null/driver.vrdrivermanifest"), "{}");
        put(&steamvr.join("resources/settings/default.vrsettings"), "{}");
        put(&steamvr.join("resources/webinterface/index.html"), "web");
        put(&steamvr.join(LIBRARY), "sdl");
        put(&steamvr.join(SERVER), "server");
        put(&steamvr.join("bin/version.txt"), "123\n");
        put(&steamvr.join("tools/lighthouse/bin/win32/lighthouse_watchman_update.exe"), "updater");
        put(&steamvr.join("tools/other/tool.exe"), "other");
        assert!(!is_whole(&copy));

        let first = mirror(&steamvr, &copy);
        assert_eq!((first.changed(), first.unchanged, first.failed.len()), (6, 0, 0), "{first:?}");
        assert!(is_whole(&copy));
        assert_eq!(fs::read_to_string(copy.join(DRIVER)).unwrap(), "null");
        assert!(copy.join(LIBRARY).is_file());
        assert!(!copy.join(SERVER).exists(), "SteamVR's programs aren't needed");
        assert!(!copy.join("resources/webinterface").exists());
        assert!(copy.join("tools/lighthouse/bin/win32/lighthouse_watchman_update.exe").is_file(), "the firmware updater is");
        assert!(!copy.join("tools/other").exists(), "other tools aren't");

        let again = mirror(&steamvr, &copy);
        assert_eq!((again.changed(), again.unchanged), (0, 6), "nothing changed in SteamVR");

        // SteamVR is updated: a new file in place of the old.
        fs::remove_file(steamvr.join(DRIVER)).unwrap();
        put(&steamvr.join(DRIVER), "newer null");
        let updated = mirror(&steamvr, &copy);
        assert_eq!(updated.changed(), 1);
        assert_eq!(fs::read_to_string(copy.join(DRIVER)).unwrap(), "newer null");

        // Somebody changes a driver where it is, and later puts the file back
        // that they had set aside.  The copy was a link to the changed one.
        let (driver, aside) = (steamvr.join(DRIVER), dir.join("aside.dll"));
        let before = fs::metadata(&driver).unwrap().modified().unwrap();
        fs::copy(&driver, &aside).unwrap();
        fs::File::options().write(true).open(&aside).unwrap().set_modified(before).unwrap();
        fs::write(&driver, "changed in place").unwrap();
        fs::remove_file(&driver).unwrap();
        fs::rename(&aside, &driver).unwrap();
        mirror(&steamvr, &copy);
        assert_eq!(fs::read_to_string(copy.join(DRIVER)).unwrap(), "newer null");

        // SteamVR is gone: the copy stays whole.
        fs::remove_dir_all(&steamvr).unwrap();
        assert!(is_whole(&copy));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_that_was_only_changed_in_part_isnt_used() {
        let dir = temp("part");
        let (steamvr, copy) = (dir.join("SteamVR"), dir.join("copy"));
        let (settings, version) = ("resources/settings/default.vrsettings", "bin/version.txt");
        for (file, text) in [(DRIVER, "null"), (settings, "{}"), (version, "1")] {
            put(&steamvr.join(file), text);
        }
        assert_eq!(mirror(&steamvr, &copy).failed, [""; 0]);
        assert!(is_whole(&copy));
        let update = |file: &str, text: &str| {
            fs::remove_file(steamvr.join(file)).unwrap();
            put(&steamvr.join(file), text);
        };

        // An update of which one file can't be brought: a folder is there.
        update(DRIVER, "newer null");
        update(settings, "{ }");
        fs::remove_file(copy.join(settings)).unwrap();
        put(&copy.join(settings).join("file"), "in the way");
        let part = mirror(&steamvr, &copy);
        assert_eq!((part.changed(), part.failed.len()), (1, 1), "{part:?}");
        assert!(!is_whole(&copy), "it has a new driver and old settings");
        fs::remove_dir_all(copy.join(settings)).unwrap();
        assert_eq!(mirror(&steamvr, &copy).failed, [""; 0]);
        assert!(is_whole(&copy));

        // Nothing is changed when the mark can't be taken away.
        fs::remove_file(copy.join(WHOLE)).unwrap();
        put(&copy.join(WHOLE).join("file"), "in the way");
        update(DRIVER, "newest null");
        let nothing = mirror(&steamvr, &copy);
        assert_eq!((nothing.changed(), nothing.failed.len()), (0, 1), "{nothing:?}");
        assert_eq!(fs::read_to_string(copy.join(DRIVER)).unwrap(), "newer null");
        fs::remove_dir_all(&dir).unwrap();
    }
}
