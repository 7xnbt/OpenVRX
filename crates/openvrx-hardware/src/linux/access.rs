//! Whether this user may talk to a device.
//!
//! The drivers of headsets read and write through `/dev/hidraw*`. Such a node
//! belongs to the administrator at first. udev opens it to the user who sits
//! at the PC when a rule says so, and the rules for headsets come with Steam
//! or in a package of their own. Without them a driver finds the headset and
//! can't use it, which looks like broken hardware.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::{text, Tree};
use crate::scan::Problem;

/// Whether this user may read and write a file, without opening it. Goes by
/// the lists of single users that udev's rules work with, too.
pub(super) fn read_and_write(file: &Path) -> io::Result<()> {
    let file = CString::new(file.as_os_str().as_bytes())?;
    // SAFETY: the text ends with a zero and lives until the call is over.
    let result = unsafe { libc::access(file.as_ptr(), libc::R_OK | libc::W_OK) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// What keeps this user from an input device. `folder` is the kernel's for the
/// input device, the one with `hidraw` in it.
pub(super) fn problem(tree: &Tree, folder: &Path) -> Option<Problem> {
    let nodes = fs::read_dir(folder.join("hidraw")).ok()?;
    let mut nodes: Vec<String> = nodes.flatten().filter_map(|node| node.file_name().into_string().ok()).collect();
    nodes.sort();
    nodes.into_iter().find_map(|name| {
        let node = tree.dev.join(name);
        let error = (tree.access)(&node).err()?;
        let node = node.display().to_string();
        match error.kind() {
            io::ErrorKind::NotFound => Some(Problem::NoNode(node)),
            io::ErrorKind::PermissionDenied => Some(Problem::Closed(node)),
            _ => {
                tracing::debug!(%error, node, "it can't be told whether this user may use a device");
                None
            }
        }
    })
}

/// What keeps this user from a USB device. `folder` is the kernel's for the
/// device, and `name` the kernel's name for it.
pub(super) fn usb_problem(tree: &Tree, folder: &Path, name: &str) -> Option<Problem> {
    // Programs such as USBGuard lock new devices out until somebody allows them.
    if text(&folder.join("authorized")).as_deref() == Some("0") {
        return Some(Problem::NotAllowed);
    }
    let inside = |folder: &Path, start: &str| -> Vec<std::path::PathBuf> {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let wanted = entries.filter(|entry| entry.file_name().to_string_lossy().starts_with(start));
        let mut found: Vec<_> = wanted.map(|entry| entry.path()).collect();
        found.sort();
        found
    };
    // `1-6.1` has functions such as `1-6.1:1.0`, and those that are input
    // devices have `0003:28DE:2000.0001` in them, where 3 stands for USB.
    let functions = inside(folder, &format!("{name}:"));
    functions.iter().flat_map(|function| inside(function, "0003:")).find_map(|input| problem(tree, &input))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_are_asked_without_opening_them() {
        assert!(read_and_write(Path::new("/dev/null")).is_ok());
        let missing = read_and_write(Path::new("/dev/there is no such device")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let file = std::env::temp_dir().join(format!("openvrx-hardware-{}-closed", std::process::id()));
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let closed = read_and_write(&file);
        fs::remove_file(&file).unwrap();
        // SAFETY: only asks who runs this.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("skipped: the administrator may use everything");
        } else {
            assert_eq!(closed.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
    }
}
