//! Driver manifests: how drivers describe themselves to the runtime.
//!
//! SteamVR drivers ship a manifest (`driver.vrdrivermanifest`) advertising the
//! library name, the OS filter and the devices they provide.  The format is
//! JSON; we parse the fields we act on and keep the rest for the UI.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Errors manifest handling reports.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    /// The file could not be read.
    #[error("cannot read driver manifest {0}: {1}")]
    Read(String, String),
    /// The manifest is not valid JSON.
    #[error("driver manifest {0} is not valid JSON: {1}")]
    Parse(String, String),
    /// The manifest is missing a required field.
    #[error("driver manifest {0} is missing `{1}`")]
    MissingField(String, String),
    /// The manifest targets an OS we do not run on.
    #[error("driver manifest {0} targets an unsupported OS: {1}")]
    UnsupportedOs(String, String),
}

/// One driver manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriverManifest {
    /// Manifest schema version.
    #[serde(default)]
    pub version: u32,
    /// Which OS this driver runs on (`windows`, `linux`).
    pub os: String,
    /// Library file name (without the directory).
    pub binary: String,
    /// Optional override of the exported factory name.
    #[serde(default)]
    pub factory: Option<String>,
    /// Optional display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Device types the driver provides (for the UI and auto-enable).
    #[serde(default)]
    pub devices: Vec<ManifestDevice>,
    /// Should the runtime load this driver at every start?
    #[serde(default)]
    pub enable: bool,
}

/// One device class a driver provides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDevice {
    /// Device class name (matches the runtime's device model).
    pub class: String,
    /// Human readable description shown in the UI.
    #[serde(default)]
    pub description: String,
}

impl DriverManifest {
    /// Parse a manifest file.
    pub fn load(path: &Path) -> Result<Self, ManifestError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ManifestError::Read(path.display().to_string(), e.to_string()))?;
        Self::parse(&text).map_err(|e| match e {
            ManifestError::Parse(_, reason) => {
                ManifestError::Parse(path.display().to_string(), reason)
            }
            other => other,
        })
    }

    /// Parse manifest text.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|e| ManifestError::Parse(String::new(), e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validate the manifest against this platform.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.binary.trim().is_empty() {
            return Err(ManifestError::MissingField(
                "binary".into(),
                "manifest".into(),
            ));
        }
        // `windows`, `linux` or `macos`.
        let supported = std::env::consts::OS;
        if !self.os.eq_ignore_ascii_case(supported) {
            return Err(ManifestError::UnsupportedOs(
                "manifest".into(),
                format!("{} (this build runs {supported})", self.os),
            ));
        }
        Ok(())
    }

    /// The library file this manifest points at, inside `directory`.
    pub fn library_path(&self, directory: &Path) -> PathBuf {
        directory.join(&self.binary)
    }

    /// The factory symbol name, with the documented default.
    pub fn factory_name(&self) -> &str {
        self.factory.as_deref().unwrap_or("HmdDriverFactory")
    }
}

/// Scan a directory for driver manifests, returning `(manifest, directory)`.
///
/// Malformed manifests are skipped *with a log entry* — a broken third-party
/// driver must not stop the runtime from loading the good ones.
pub fn scan_driver_directories(root: &Path) -> Vec<(DriverManifest, PathBuf)> {
    let mut found = Vec::new();
    let _ = root;
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) => {
            tracing::debug!(
                directory = %root.display(),
                error = %err,
                "driver directory not present"
            );
            return found;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("driver.vrdrivermanifest");
        if manifest_path.exists() {
            match DriverManifest::load(&manifest_path) {
                Ok(manifest) => found.push((manifest, path.clone())),
                Err(err) => {
                    tracing::warn!(
                        path = %manifest_path.display(),
                        error = %err,
                        "skipping an unloadable driver manifest"
                    );
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_json(os: &str) -> String {
        format!(
            r#"{{
                "version": 1,
                "os": "{os}",
                "binary": "driver.dll",
                "name": "Test Driver",
                "devices": [{{ "class": "controller", "description": "Test Controller" }}],
                "enable": false
            }}"#
        )
    }

    #[test]
    fn manifests_parse_and_validate() {
        let os = if cfg!(windows) { "windows" } else { "linux" };
        let manifest = DriverManifest::parse(&manifest_json(os)).unwrap();
        assert_eq!(manifest.binary, "driver.dll");
        assert_eq!(manifest.factory_name(), "HmdDriverFactory");
        assert_eq!(manifest.devices.len(), 1);
        assert!(!manifest.enable);
    }

    #[test]
    fn windows_manifests_are_refused_on_linux_builds() {
        let os = if cfg!(windows) { "linux" } else { "windows" };
        let err = DriverManifest::parse(&manifest_json(os)).unwrap_err();
        assert!(matches!(err, ManifestError::UnsupportedOs(_, _)));
    }

    #[test]
    fn missing_binary_is_refused() {
        let text = r#"{"version":1,"os":"any","binary":""}"#;
        assert!(matches!(
            DriverManifest::parse(text),
            Err(ManifestError::MissingField(_, _))
        ));
    }

    #[test]
    fn broken_json_is_reported() {
        assert!(matches!(
            DriverManifest::parse("{ not json"),
            Err(ManifestError::Parse(_, _))
        ));
    }

    #[test]
    fn scanning_skips_missing_and_broken_directories() {
        let dir = std::env::temp_dir().join("openvrx-driver-scan-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good");
        std::fs::create_dir_all(&good).unwrap();
        let os = if cfg!(windows) { "windows" } else { "linux" };
        std::fs::write(good.join("driver.vrdrivermanifest"), manifest_json(os)).unwrap();
        let broken = dir.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("driver.vrdrivermanifest"), "{ broken").unwrap();
        let found = scan_driver_directories(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, good);
        let _ = std::fs::remove_dir_all(&dir);
    }
}