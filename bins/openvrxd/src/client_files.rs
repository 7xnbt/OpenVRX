//! The libraries that VR programs load.
//!
//! Programs load a runtime's library from a file, so the libraries that are
//! part of OpenVRX's one program are written to disk whenever the runtime
//! starts.  The folder never changes, because the system's settings name it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use openvrx_core::logging;

/// Both libraries, and the tool that drivers' installers run.
#[derive(Debug, Clone, Copy)]
pub struct ClientLibraries {
    /// OpenVR's, which programs know as `vrclient_x64.dll`.
    pub openvr: &'static [u8],
    /// The OpenXR runtime.
    pub openxr: &'static [u8],
    /// `bin\win64\vrpathreg.exe` (`bins/vrpathreg`): installers of SteamVR
    /// drivers run it from the runtime's folder to register their driver.
    pub vrpathreg: &'static [u8],
}

const OPENXR_LIBRARY: &str = "openvrx_openxr.dll";
const OPENXR_MANIFEST: &str = "openvrx_openxr.json";
/// What replaced files are called until nobody uses them any more.
const REPLACED: &str = ".replaced-";

/// Folder of the OpenVR runtime; it has `bin\vrclient_x64.dll`.
pub fn openvr_folder() -> PathBuf {
    logging::runtime_dir().join("client")
}

/// The OpenXR runtime's manifest.
pub fn openxr_manifest() -> PathBuf {
    openvr_folder().join(OPENXR_MANIFEST)
}

impl ClientLibraries {
    /// Write what isn't there yet or comes from another version.
    pub fn write(&self) -> io::Result<()> {
        self.write_to(&openvr_folder())
    }

    fn write_to(&self, folder: &Path) -> io::Result<()> {
        let bin = folder.join("bin");
        fs::create_dir_all(&bin)?;
        sweep(folder);
        sweep(&bin);
        let manifest = format!(
            "{{\n  \"file_format_version\": \"1.0.0\",\n  \"runtime\": {{\n    \"name\": \"OpenVRX\",\n    \"library_path\": \".\\\\{OPENXR_LIBRARY}\"\n  }}\n}}\n"
        );
        replace(&bin.join("vrclient_x64.dll"), self.openvr)?;
        // Steam takes a runtime without this file for a broken one.
        replace(&bin.join("version.txt"), env!("CARGO_PKG_VERSION").as_bytes())?;
        replace(&folder.join(OPENXR_LIBRARY), self.openxr)?;
        let tools = bin.join("win64");
        fs::create_dir_all(&tools)?;
        sweep(&tools);
        replace(&tools.join("vrpathreg.exe"), self.vrpathreg)?;
        // Drivers' installers that copy their driver into the runtime's own
        // `drivers` folder find it here; OpenVRX loads drivers from it.
        fs::create_dir_all(folder.join("drivers"))?;
        replace(&folder.join(OPENXR_MANIFEST), manifest.as_bytes())
    }
}

/// Give a file this content.  A library that is in use can't be written to,
/// but it can be renamed, and the programs that use it keep it.
fn replace(file: &Path, content: &[u8]) -> io::Result<()> {
    if fs::read(file).is_ok_and(|old| old == content) {
        return Ok(());
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let new = file.with_file_name(format!("{name}.new"));
    fs::write(&new, content)?;
    if fs::rename(&new, file).is_ok() {
        return Ok(());
    }
    let aside = (0..1000).map(|n| file.with_file_name(format!("{name}{REPLACED}{n}"))).find(|path| !path.exists());
    fs::rename(file, aside.ok_or_else(|| io::Error::other(format!("{} can't be replaced", file.display())))?)?;
    fs::rename(&new, file)
}

/// Remove replaced files that nobody uses any more.
fn sweep(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().contains(REPLACED) {
            // Still in use: next time.
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("openvrxd-client-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn the_files_are_where_programs_look() {
        let folder = folder("layout");
        ClientLibraries { openvr: b"one", openxr: b"two", vrpathreg: b"three" }.write_to(&folder).unwrap();
        assert_eq!(fs::read(folder.join("bin/vrclient_x64.dll")).unwrap(), b"one");
        assert_eq!(fs::read(folder.join("bin/win64/vrpathreg.exe")).unwrap(), b"three");
        assert!(folder.join("drivers").is_dir());
        assert!(folder.join("bin/version.txt").is_file());
        let manifest: String = fs::read_to_string(folder.join(OPENXR_MANIFEST)).unwrap();
        let library = manifest.split('"').find(|part| part.ends_with(".dll")).unwrap().replace("\\\\", "\\");
        assert_eq!(fs::read(folder.join(library)).unwrap(), b"two");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_library_in_use_is_moved_aside() {
        let folder = folder("in-use");
        ClientLibraries { openvr: b"old", openxr: b"old", vrpathreg: b"old" }.write_to(&folder).unwrap();
        let file = folder.join("bin/vrclient_x64.dll");
        // Windows opens a loaded library like this: it may be read and
        // renamed, but not written to.
        const READ_AND_DELETE: u32 = 1 | 4;
        let used = fs::OpenOptions::new().read(true).share_mode(READ_AND_DELETE).open(&file).unwrap();
        ClientLibraries { openvr: b"new", openxr: b"new", vrpathreg: b"new" }.write_to(&folder).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        drop(used);
        ClientLibraries { openvr: b"new", openxr: b"new", vrpathreg: b"new" }.write_to(&folder).unwrap();
        let left: Vec<_> = fs::read_dir(folder.join("bin")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 3, "{left:?}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
