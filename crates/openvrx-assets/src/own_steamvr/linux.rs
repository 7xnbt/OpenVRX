//! What is different about SteamVR's files on Linux: libraries have versions
//! in their names, programs have no ending, and some files are links.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path, PathBuf};

use super::{bring, Brought, Mark, Mirrored, PROGRAMS};

/// `libSDL2.so`, and also `libSDL2-2.0.so.0`.
pub fn is_library(name: &Path) -> bool {
    let name = name.file_name().unwrap_or_default().to_string_lossy();
    name.ends_with(".so") || name.contains(".so.")
}

/// Whether it is likely one of the few files that run: a library, or something
/// without an ending in a folder for programs.
pub fn is_library_or_program(file: &Path) -> bool {
    is_library(file) || file.extension().is_none() && file.components().any(|part| part.as_os_str() == "bin")
}

/// Make the copy's symbolic links what SteamVR's are.
pub fn bring_links(from: &Path, to: &Path, folders: &[(&Path, &[&str])], mark: &mut Mark, done: &mut Mirrored) {
    let mut links = Vec::new();
    folders.iter().for_each(|(folder, skip)| collect(from, folder, skip, true, &mut links));
    // Only libraries come from this one.
    let mut programs = Vec::new();
    collect(from, &Path::new("bin").join(PROGRAMS), &[], false, &mut programs);
    links.extend(programs.into_iter().filter(|link| is_library(link)));
    let links: BTreeSet<PathBuf> = links.into_iter().collect();
    for link in &links {
        let inside = leads_inside(from, to, link, &links);
        match bring_link(&from.join(link), &to.join(link), inside, mark) {
            Ok(Brought::Unchanged) => done.unchanged += 1,
            Ok(Brought::Linked) => done.linked += 1,
            Ok(Brought::Copied) => done.copied += 1,
            Err(error) => done.failed.push(format!("{}: {error}", link.display())),
        }
    }
}

/// Whether the same link in the copy leads to something there, maybe over
/// others of the `links`.  An absolute one leads into SteamVR's own folder.
fn leads_inside(from: &Path, to: &Path, link: &Path, links: &BTreeSet<PathBuf>) -> bool {
    let mut at = link.to_owned();
    // As many as Linux follows.
    for _ in 0..40 {
        let Ok(leads_to) = fs::read_link(from.join(&at)) else { return false };
        let Some(next) = below_root(at.parent().unwrap_or(Path::new("")), &leads_to) else { return false };
        if !links.contains(&next) {
            return to.join(next).exists();
        }
        at = next;
    }
    false
}

/// The path that `leads_to` means in `folder`, both below the same root;
/// `None` if it leaves that.
fn below_root(folder: &Path, leads_to: &Path) -> Option<PathBuf> {
    let mut path = folder.to_owned();
    for part in leads_to.components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => return None,
        }
    }
    Some(path)
}

/// The links below `folder`, a path below `root`, leaving out those in `skip`
/// at the top.
fn collect(root: &Path, folder: &Path, skip: &[&str], deeper: bool, links: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root.join(folder)) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(kind) = entry.file_type() else { continue };
        if skip.iter().any(|skipped| name.eq_ignore_ascii_case(skipped)) {
            continue;
        }
        if kind.is_symlink() {
            links.push(folder.join(name));
        } else if kind.is_dir() && deeper {
            collect(root, &folder.join(name), &[], true, links);
        }
    }
}

/// Make the same link if it leads somewhere `inside` the copy as well, else
/// put the file there that it leads to.
fn bring_link(source: &Path, target: &Path, inside: bool, mark: &mut Mark) -> Result<Brought> {
    let leads_to = fs::read_link(source)?;
    let behind = match fs::canonicalize(source) {
        Ok(behind) => behind,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            tracing::debug!(link = %source.display(), "a link in SteamVR leads nowhere");
            return Ok(Brought::Unchanged);
        }
        Err(error) => return Err(error),
    };
    let there = fs::symlink_metadata(target).ok();
    let is_link = there.as_ref().is_some_and(fs::Metadata::is_symlink);
    if inside {
        if is_link && fs::read_link(target)? == leads_to {
            return Ok(Brought::Unchanged);
        }
        mark.take_away()?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if there.is_some() {
            fs::remove_file(target)?;
        }
        std::os::unix::fs::symlink(&leads_to, target)?;
        return Ok(Brought::Linked);
    }
    if !behind.is_file() {
        return Err(Error::other(format!("it is a link to {}, a folder that isn't part of the copy", leads_to.display())));
    }
    if is_link {
        mark.take_away()?;
        fs::remove_file(target)?;
    }
    bring(&behind, target, mark)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::super::mirror;
    use super::*;

    #[test]
    fn the_copy_keeps_links_and_what_may_run() {
        let dir = std::env::temp_dir().join(format!("openvrx-own-steamvr-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (steamvr, copy) = (dir.join("SteamVR"), dir.join("copy"));
        let put = |path: &str, mode: u32| {
            let path = steamvr.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, path.file_name().unwrap().to_str().unwrap()).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        };
        put("drivers/null/bin/linux64/driver_null.so", 0o755);
        put("drivers/null/bin/linux64/helper", 0o755);
        put("drivers/null/driver.vrdrivermanifest", 0o444);
        put("bin/linux64/libSDL2-2.0.so.0", 0o755);
        put("bin/linux64/vrserver", 0o755);
        put("tools/other/libother.so", 0o644);
        let link = |to: &str, name: &str| symlink(to, steamvr.join(name)).unwrap();
        link("libSDL2-2.0.so.0", "bin/linux64/libSDL2.so");
        link("libz.so.1", "drivers/null/bin/linux64/libz.so");
        link("driver_null.so", "drivers/null/bin/linux64/libz.so.1");
        link("vrserver", "bin/linux64/vrserver-link");
        link("../../../../bin/linux64/libSDL2.so", "drivers/null/bin/linux64/libSDL2.so");
        link("../../../../tools/other/libother.so", "drivers/null/bin/linux64/libother.so");
        link(steamvr.join("drivers/null/bin/linux64/helper").to_str().unwrap(), "drivers/null/bin/linux64/whole");
        link("gone.so", "drivers/null/bin/linux64/libgone.so");

        let first = mirror(&steamvr, &copy);
        assert_eq!(first.failed, [""; 0]);
        let programs = copy.join("drivers/null/bin/linux64");
        assert_eq!(fs::read_link(copy.join("bin/linux64/libSDL2.so")).unwrap(), Path::new("libSDL2-2.0.so.0"));
        assert_eq!(fs::read_to_string(programs.join("libSDL2.so")).unwrap(), "libSDL2-2.0.so.0");
        assert!(["libSDL2.so", "libz.so", "libz.so.1"].iter().all(|name| fs::symlink_metadata(programs.join(name)).unwrap().is_symlink()));
        assert!(!copy.join("bin/linux64/vrserver").exists() && fs::symlink_metadata(copy.join("bin/linux64/vrserver-link")).is_err());
        for (name, text) in [("libother.so", "libother.so"), ("whole", "helper")] {
            assert!(fs::symlink_metadata(programs.join(name)).unwrap().is_file(), "{name} would lead out of the copy");
            assert_eq!(fs::read_to_string(programs.join(name)).unwrap(), text);
        }
        assert_eq!(fs::metadata(programs.join("helper")).unwrap().permissions().mode() & 0o777, 0o755);

        let again = mirror(&steamvr, &copy);
        assert_eq!((again.changed(), again.failed.len()), (0, 0), "{again:?}");

        // SteamVR is gone: what is in the copy still works.
        fs::remove_dir_all(&steamvr).unwrap();
        assert!(["libSDL2.so", "libother.so", "whole", "libz.so"].iter().all(|name| programs.join(name).is_file()));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_read_only_file_is_copied_with_its_time_where_links_are_not_possible() {
        // `/dev/shm` is another file system than the folder for temporary
        // files on most PCs, so that no hard link can be made.
        let name = format!("openvrx-own-steamvr-copied-{}", std::process::id());
        let (source, folder) = (Path::new("/dev/shm").join(&name), std::env::temp_dir().join(&name));
        fs::write(&source, "text").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o555)).unwrap();
        let target = folder.join("copied");
        let mut mark = Mark { file: folder.join("mark"), gone: false };
        bring(&source, &target, &mut mark).unwrap();
        let about = [&source, &target].map(|file| fs::metadata(file).unwrap());
        assert_eq!(about[0].modified().unwrap(), about[1].modified().unwrap());
        assert_eq!(about[1].permissions().mode() & 0o777, 0o555);
        assert!(matches!(bring(&source, &target, &mut mark).unwrap(), Brought::Unchanged));
        fs::remove_file(&source).unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }
}
