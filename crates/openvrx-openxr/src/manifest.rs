//! The file that tells the OpenXR loader about this runtime.
//!
//! The loader finds it through the registry value `ActiveRuntime` or, for a
//! single program, the environment variable `XR_RUNTIME_JSON`.

use crate::sys::{version_major, version_minor, version_patch};
use crate::{API_VERSION, RUNTIME_NAME};

/// What the file is called.
pub const FILE_NAME: &str = "openvrx_openxr.json";

/// What the library next to it is called.
pub const LIBRARY_NAME: &str = "openvrx_openxr.dll";

/// The contents of the file for a library that lies in the same folder.
pub fn beside_library() -> String {
    // The loader takes a path as relative to the manifest only if there is a
    // separator in it; a bare name is looked for in Windows' folders.
    text(&format!(".\\{LIBRARY_NAME}"))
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
        assert_eq!(manifest["runtime"]["library_path"], ".\\openvrx_openxr.dll");
        assert_eq!(manifest["runtime"]["name"], "OpenVRX");
        assert!(manifest.as_object().unwrap().len() == 2, "extensions are listed by the library itself");
        let whole: serde_json::Value = serde_json::from_str(&text(r"C:\Program Files\OpenVRX\openvrx_openxr.dll")).unwrap();
        assert_eq!(whole["runtime"]["library_path"], r"C:\Program Files\OpenVRX\openvrx_openxr.dll");
    }
}
