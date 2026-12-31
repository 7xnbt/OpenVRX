//! Reading and writing files, and paths made of two parts.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) use crate::system::below;

/// Read a text file.  Bytes that are no UTF-8 are replaced: they can only
/// cost the one name that has them.
pub(crate) fn read_text(path: &Path) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

/// Write a file so that nobody ever sees half of it, with its folder if that
/// isn't there yet.
pub(crate) fn replace_file(path: &Path, content: &[u8]) -> io::Result<()> {
    // Who keeps their settings in another folder has a link here, which stays.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let path = &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    replace_entry(path, content)
}

/// The same, but a link is replaced itself and not the file that it leads to.
pub(crate) fn replace_entry(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut new = path.as_os_str().to_owned();
    new.push(format!(".{}.new", std::process::id()));
    let new = PathBuf::from(new);
    let write = || {
        let mut file = File::create(&new)?;
        // What only the user may read stays that way.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(old) = std::fs::symlink_metadata(path).ok().filter(|about| about.is_file()) {
            file.set_permissions(old.permissions())?;
        }
        file.write_all(content)?;
        // Otherwise a power cut could leave the new name on an empty file.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&new, path)
    };
    write().inspect_err(|_| {
        // The error that matters is returned; this is only tidying up.
        let _ = std::fs::remove_file(&new);
    })
}

/// Make `path` a link to `target` in one step, whatever file or link was
/// there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn replace_by_link(path: &Path, target: &Path) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut new = path.as_os_str().to_owned();
    new.push(format!(".{}.new", std::process::id()));
    // One that an earlier process with this number left behind.
    let _ = std::fs::remove_file(&new);
    std::os::unix::fs::symlink(target, &new)?;
    std::fs::rename(&new, path).inspect_err(|_| {
        // The error that matters is returned; this is only tidying up.
        let _ = std::fs::remove_file(&new);
    })
}

/// A path that somebody wrote into a file in `folder`: from a drive's root,
/// or relative to that folder.
pub(crate) fn relative_to(folder: &Path, path: &str) -> PathBuf {
    if Path::new(path).is_absolute() {
        Path::new(path).components().collect()
    } else {
        below(folder, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn a_file_is_replaced_completely_and_nothing_else_is_left() {
        let folder = TempFolder::new("files");
        let path = folder.path().join("new folder").join("list.json");
        replace_file(&path, b"a long first version").unwrap();
        replace_file(&path, b"short").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"short");
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        // A folder in its place can't be replaced, and stays.
        let taken = folder.path().join("taken");
        std::fs::create_dir_all(taken.join("inner")).unwrap();
        assert!(replace_file(&taken, b"x").is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_link_to_a_file_stays_and_so_do_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let folder = TempFolder::new("files-link");
        let file = folder.write("mine/list.json", "old");
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
        let link = folder.path().join("list.json");
        std::os::unix::fs::symlink("mine/list.json", &link).unwrap();
        replace_file(&link, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("mine/list.json"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        replace_entry(&link, b"newer").unwrap();
        assert!(link.symlink_metadata().unwrap().is_file());
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
    }

    #[cfg(windows)]
    #[test]
    fn a_path_in_a_file_never_leaves_its_folder_by_looking_absolute() {
        let folder = Path::new(r"C:\Steam\common\Game");
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        assert_eq!(text(below(folder, "bin/win64\\game.exe")), r"C:\Steam\common\Game\bin\win64\game.exe");
        assert_eq!(text(below(folder, "/game.exe")), r"C:\Steam\common\Game\game.exe");
        assert_eq!(text(below(folder, r"D:\game.exe")), r"C:\Steam\common\Game\D:\game.exe");
        assert_eq!(text(below(folder, r".\..\Other\game.exe")), r"C:\Steam\common\Game\..\Other\game.exe");
        assert_eq!(text(below(folder, ".")), r"C:\Steam\common\Game");
        assert_eq!(text(relative_to(folder, "D:/Tools/tool.exe")), r"D:\Tools\tool.exe");
        assert_eq!(text(relative_to(folder, "tool.exe")), r"C:\Steam\common\Game\tool.exe");
    }
}
