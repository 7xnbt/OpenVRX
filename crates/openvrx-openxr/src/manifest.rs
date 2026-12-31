//! The file that tells the OpenXR loader about this runtime.
//!
//! The loader finds it through the registry value `ActiveRuntime` (on Linux the
//! file `~/.config/openxr/1/active_runtime.json`, a link to this one) or, for a
//! single program, the environment variable `XR_RUNTIME_JSON`.

use std::path::Path;

use crate::sys::{version_major, version_minor, version_patch};
use crate::{API_VERSION, RUNTIME_NAME};

/// What the file is called.
pub const FILE_NAME: &str = "openvrx_openxr.json";

/// What the library next to it is called.
pub const LIBRARY_NAME: &str = if cfg!(windows) { "openvrx_openxr.dll" } else { "libopenvrx_openxr.so" };

/// The contents of the file for a library that lies in the same folder.
pub fn beside_library() -> String {
    // The loader takes a path as relative to the manifest only if there is a
    // separator in it; a bare name is looked for in Windows' folders.
    text(&format!("{}{LIBRARY_NAME}", if cfg!(windows) { ".\\" } else { "./" }))
}

/// The contents of the file for a library in `folder`, a whole path.  This is
/// the one for Linux: the loader comes to the file through a link in another
/// folder, from which a relative path may lead nowhere.
pub fn for_library_in(folder: &Path) -> String {
    text(&folder.join(LIBRARY_NAME).to_string_lossy())
}

/// The contents of the file for a library at `path`, which is either whole
/// or relative to the folder of the manifest and has a separator in it.
pub fn text(path: &str) -> String {
    let version = format!("{}.{}.{}", version_major(API_VERSION), version_minor(API_VERSION), version_patch(API_VERSION));
    let manifest = serde_json::json!({
        "file_format_version": "1.0.0",
        "runtime": {
            "api_version": version,
            "name": RUNTIME_NAME,
            "library_path": path,
        },
    });
    format!("{manifest:#}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_has_what_the_loader_looks_for() {
        let manifest: serde_json::Value = serde_json::from_str(&beside_library()).unwrap();
        assert_eq!(manifest["file_format_version"], "1.0.0");
        assert_eq!(manifest["runtime"]["library_path"], if cfg!(windows) { ".\\openvrx_openxr.dll" } else { "./libopenvrx_openxr.so" });
        assert_eq!(manifest["runtime"]["name"], "OpenVRX");
        assert!(manifest.as_object().unwrap().len() == 2, "extensions are listed by the library itself");
        let whole: serde_json::Value = serde_json::from_str(&text(r"C:\Program Files\OpenVRX\openvrx_openxr.dll")).unwrap();
        assert_eq!(whole["runtime"]["library_path"], r"C:\Program Files\OpenVRX\openvrx_openxr.dll");
        let folder = Path::new(if cfg!(windows) { r"C:\OpenVRX" } else { "/home/me/.local/state/openvrx/client" });
        let beside: serde_json::Value = serde_json::from_str(&for_library_in(folder)).unwrap();
        assert_eq!(beside["runtime"]["library_path"].as_str().map(Path::new), Some(folder.join(LIBRARY_NAME).as_path()));
    }
}
