//! Logging and runtime directory helpers.
//!
//! OpenVRX keeps its logs where the platform expects them so users can find
//! them without a manual:
//!
//! * Windows: `%LOCALAPPDATA%\OpenVRX\`
//! * Linux: `$XDG_STATE_HOME/openvrx` or `~/.local/state/openvrx`
//!
//! Configuration lives next to the logs; the `openvrxctl` tool exposes both.

use std::path::PathBuf;

/// Directory OpenVRX keeps state, logs and config in for the current user.
pub fn runtime_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENVRX_HOME") {
        return PathBuf::from(dir);
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("OpenVRX");
        }
    }
    if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(state).join("openvrx");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local/state/openvrx");
    }
    PathBuf::from(".")
}

/// Sub-directory for logs.
pub fn log_dir() -> PathBuf {
    runtime_dir().join("logs")
}

/// The support report; each new one replaces the last.
pub fn report_path() -> PathBuf {
    runtime_dir().join("reports").join("openvrx-report.json")
}

/// Sub-directory for driver loading (both native and manifests).
pub fn driver_dir() -> PathBuf {
    runtime_dir().join("drivers")
}

/// The `drivers` folder of OpenVRX's runtime folder (the one in
/// `openvrpaths.vrpath` while OpenVRX acts as SteamVR).  Installers of
/// SteamVR drivers that copy their driver into the runtime's `drivers` folder
/// put it here; OpenVRX loads it from here as one of its own.
pub fn client_driver_dir() -> PathBuf {
    runtime_dir().join(CLIENT_FOLDER).join("drivers")
}

/// Name of the folder in [`runtime_dir`] with the libraries that VR programs
/// load.  The runtime puts them there, and uninstalling removes them.
pub const CLIENT_FOLDER: &str = "client";

/// Directory where the OpenVR compatibility shim installs `openvr_api`.
pub fn openvr_shim_dir() -> PathBuf {
    runtime_dir().join("openvr")
}

/// Directory where the OpenXR runtime manifest is installed.
pub fn openxr_runtime_dir() -> PathBuf {
    runtime_dir().join("openxr")
}

/// Make sure the standard directories exist.
pub fn ensure_runtime_dirs() -> std::io::Result<()> {
    std::fs::create_dir_all(runtime_dir())?;
    std::fs::create_dir_all(log_dir())?;
    std::fs::create_dir_all(driver_dir())?;
    std::fs::create_dir_all(openvr_shim_dir())?;
    std::fs::create_dir_all(openxr_runtime_dir())?;
    Ok(())
}

/// File name of the rolling log for the daemon.
pub fn daemon_log_path() -> PathBuf {
    log_dir().join("openvrxd.log")
}

/// Initialize global `tracing` with the format the support docs assume.
///
/// `RUST_LOG` wins when set; otherwise the daemon defaults to `info` with the
/// most chatty subsystems (wetl, ash, wgpu) pinned to warnings.
pub fn init_tracing(default_filter: &str) {
    let filter = std::env::var("RUST_LOG")
        .unwrap_or_else(|_| default_filter.to_string());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_ansi(atty_stdout())
        .try_init();
}

/// Initialize `tracing` for a long-running process: events go to stdout (for
/// a terminal) and to `path` (for the control panel's log viewer and support
/// bundles).  The previous session's log is kept beside it as
/// `<name>.previous.log`, so a crash log survives the restart that follows.
pub fn init_tracing_with_file(default_filter: &str, path: &std::path::Path) -> std::io::Result<()> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if path.exists() {
        let previous = path.with_extension("previous.log");
        let _ = std::fs::remove_file(&previous);
        let _ = std::fs::rename(path, &previous);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| default_filter.to_string());
    let stdout_layer = tracing_subscriber::fmt::layer()
        .with_target(true)
        .with_ansi(atty_stdout());
    let file_layer = tracing_subscriber::fmt::layer()
        .with_target(true)
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(file));
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(filter))
        .with(stdout_layer)
        .with(file_layer)
        .try_init()
        .map_err(|e| std::io::Error::other(e.to_string()))
}

fn atty_stdout() -> bool {
    // tracing-subscriber 0.3 exposes Console; check std by attempting a probe.
    // Without a TTY we want plain output so the log file stays parseable.
    #[cfg(windows)]
    {
        std::env::var("OPENVRX_FORCE_COLOR").is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Return a stable build identifier for diagnostics bundles.
pub fn build_id() -> String {
    format!(
        "{}-{}",
        env!("CARGO_PKG_VERSION"),
        option_env!("OPENVRX_BUILD_ID").unwrap_or("dev")
    )
}

/// Best-effort host description used in diagnostics reports.
pub fn host_description() -> String {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".into());
    format!("{hostname} ({os}/{arch})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_dir_has_expected_suffix() {
        let dir = runtime_dir();
        // OPENVRX_HOME, which tests set, may be any folder.
        if std::env::var_os("OPENVRX_HOME").is_some() {
            return;
        }
        #[cfg(windows)]
        assert!(dir.ends_with("OpenVRX"), "{}", dir.display());
        #[cfg(not(windows))]
        assert!(dir.ends_with("openvrx"));
    }

    #[test]
    fn build_id_is_non_empty() {
        assert!(!build_id().is_empty());
        assert!(!host_description().is_empty());
    }

    #[test]
    fn ensure_dirs_creates_paths() {
        ensure_runtime_dirs().unwrap();
        assert!(log_dir().exists());
    }
}