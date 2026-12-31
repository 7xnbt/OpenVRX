//! The files as programs for Linux look for them.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::{ClientLibraries, OPENXR_MANIFEST};

const OPENXR_LIBRARY: &str = "libopenvrx_openxr.so";
/// What installers of drivers run with SteamVR for Linux.
const VRPATHREG_SCRIPT: &str = "#!/bin/sh\nexec \"$(dirname \"$0\")/linux64/vrpathreg\" \"$@\"\n";
const LIBRARY: u32 = 0o644;
const PROGRAM: u32 = 0o755;

/// Write all of them into `folder`.
pub(super) fn write(libraries: &ClientLibraries, folder: &Path) -> io::Result<()> {
    // The manifest has the whole path: `active_runtime.json` is a link to it,
    // and a loader may look for the library beside the link.
    let folder = &std::path::absolute(folder)?;
    let bin = folder.join("bin");
    let programs = bin.join("linux64");
    fs::create_dir_all(&programs)?;
    replace(&programs.join("vrclient.so"), libraries.openvr, LIBRARY)?;
    // Steam takes a runtime without this file for a broken one.
    replace(&bin.join("version.txt"), env!("CARGO_PKG_VERSION").as_bytes(), LIBRARY)?;
    let library = folder.join(OPENXR_LIBRARY);
    replace(&library, libraries.openxr, LIBRARY)?;
    replace(&programs.join("vrpathreg"), libraries.vrpathreg, PROGRAM)?;
    replace(&bin.join("vrpathreg.sh"), VRPATHREG_SCRIPT.as_bytes(), PROGRAM)?;
    // Drivers' installers that copy their driver into the runtime's own
    // `drivers` folder find it here; OpenVRX loads drivers from it.
    fs::create_dir_all(folder.join("drivers"))?;
    let library = library.to_str().ok_or_else(|| io::Error::other(format!("{} has letters that no manifest can have", folder.display())))?;
    let manifest = serde_json::json!({ "file_format_version": "1.0.0", "runtime": { "name": "OpenVRX", "library_path": library } });
    replace(&folder.join(OPENXR_MANIFEST), format!("{manifest:#}\n").as_bytes(), LIBRARY)
}

/// Give a file this content and these rights, in one step.  Programs that use
/// the old one keep it.
fn replace(file: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    let is_right = fs::metadata(file).is_ok_and(|about| about.permissions().mode() & 0o777 == mode);
    if is_right && fs::read(file).is_ok_and(|old| old == content) {
        return Ok(());
    }
    // The app writes them too, maybe right now.
    let new = file.with_file_name(format!("{}.new-{}", file.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    let written = fs::write(&new, content).and_then(|()| fs::set_permissions(&new, PermissionsExt::from_mode(mode))).and_then(|()| fs::rename(&new, file));
    written.map_err(|error| {
        let _ = fs::remove_file(&new);
        io::Error::new(error.kind(), format!("{} can't be written: {error}", file.display()))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("openvrxd-client-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn the_files_are_where_programs_look() {
        let folder = folder("lay \"out\"");
        let tool = b"#!/bin/sh\necho \"$@\"\n";
        ClientLibraries { openvr: b"one", openxr: b"two", vrpathreg: tool }.write_to(&folder).unwrap();
        assert_eq!(fs::read(folder.join("bin/linux64/vrclient.so")).unwrap(), b"one");
        assert!(folder.join("drivers").is_dir());
        assert!(folder.join("bin/version.txt").is_file());
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(folder.join(OPENXR_MANIFEST)).unwrap()).unwrap();
        let library = Path::new(manifest["runtime"]["library_path"].as_str().unwrap());
        assert!(library.is_absolute());
        assert_eq!(fs::read(library).unwrap(), b"two");
        let registered = Command::new(folder.join("bin/vrpathreg.sh")).args(["adddriver", "/a b"]).output().unwrap();
        assert_eq!(registered.stdout, b"adddriver /a b\n");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_library_in_use_stays_whole_for_those_who_have_it() {
        use std::io::Read;
        let folder = folder("in-use");
        ClientLibraries { openvr: b"old", openxr: b"old", vrpathreg: b"old" }.write_to(&folder).unwrap();
        let file = folder.join("bin/linux64/vrclient.so");
        let mut used = fs::File::open(&file).unwrap();
        ClientLibraries { openvr: b"new", openxr: b"new", vrpathreg: b"new" }.write_to(&folder).unwrap();
        let mut old = String::new();
        used.read_to_string(&mut old).unwrap();
        assert_eq!((old.as_str(), fs::read(&file).unwrap().as_slice()), ("old", b"new".as_slice()));
        assert_eq!(fs::read_dir(folder.join("bin/linux64")).unwrap().count(), 2, "nothing is left behind");
        fs::remove_dir_all(&folder).unwrap();
    }
}
