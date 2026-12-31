//! Logging and runtime directory helpers.
//!
//! OpenVRX keeps its logs where the platform expects them so users can find
//! them without a manual:
//!
//! * Windows: `%LOCALAPPDATA%\OpenVRX\`
//! * Linux: `$XDG_STATE_HOME/openvrx` or `~/.local/state/openvrx`
//! * macOS: `~/Library/Application Support/OpenVRX`
//!
//! Configuration lives next to the logs; the `openvrxctl` tool exposes both.

#[cfg(not(any(windows, target_os = "macos")))]
mod linux;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Most logs of programs that are kept.
const MOST_APP_LOGS: usize = 40;
/// Most bytes that all of them may have together.
const MOST_APP_LOG_BYTES: u64 = 32 * 1024 * 1024;
/// Logs of programs that weren't written to for longer than this go.
const OLDEST_APP_LOG: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Those written to within this time stay, however many there are.
const RECENT_APP_LOG: Duration = Duration::from_secs(24 * 60 * 60);

/// Directory OpenVRX keeps state, logs and config in for the current user.
pub fn runtime_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENVRX_HOME").filter(|dir| cfg!(windows) || !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("OpenVRX");
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME").filter(|home| Path::new(home).is_absolute()) {
        return PathBuf::from(home).join("Library/Application Support/OpenVRX");
    }
    // Any other than a full path has to be ignored: it would mean another
    // folder for every program.
    if let Some(state) = std::env::var_os("XDG_STATE_HOME").filter(|state| cfg!(windows) || Path::new(state).is_absolute()) {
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

/// Sub-directory for the logs of the programs that use VR.
pub fn app_log_dir() -> PathBuf {
    log_dir().join("apps")
}

/// Remove logs of programs that nobody needs any more from `folder`, which is
/// [`app_log_dir`]: old ones, and the oldest ones when there are too many.
/// Returns how many are gone.
///
/// Only ordinary files `*.log` directly in the folder are touched.  Links,
/// folders and whatever was written to in the last 24 hours stay, and so does
/// everything about which something can't be found out.
pub fn tidy_app_logs(folder: &Path, now: SystemTime) -> usize {
    // A link in its place would lead to files that aren't OpenVRX's.
    if !std::fs::symlink_metadata(folder).is_ok_and(|about| about.is_dir()) {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    let about = |path: PathBuf| {
        if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("log")) {
            return None;
        }
        // Asked for each file: Windows' listing of a folder is behind for
        // files that are being written.
        let about = std::fs::symlink_metadata(&path).ok().filter(|about| about.is_file())?;
        Some((about.modified().ok()?, about.len(), path))
    };
    let mut logs: Vec<_> = entries.flatten().filter_map(|entry| about(entry.path())).collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    let (mut bytes, mut removed) = (0, 0);
    for (newer, (written, length, path)) in logs.into_iter().enumerate() {
        bytes += length;
        // One from the future is there because the clock was changed.
        let Ok(age) = now.duration_since(written) else { continue };
        let surplus = age > OLDEST_APP_LOG || newer >= MOST_APP_LOGS || bytes > MOST_APP_LOG_BYTES;
        if surplus && age > RECENT_APP_LOG && !in_use(&path) && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Whether a program has the file open: one that has been running for days
/// may not have written anything for as long.
#[cfg(windows)]
pub fn in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    // Fails if anybody else has it open.
    options.read(true).share_mode(0);
    options.open(path).is_err()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub use linux::in_use;

/// Always false: macOS isn't asked.  Renaming or removing a file takes it from
/// nobody who has it open there, and no VR programs start a runtime.
#[cfg(target_os = "macos")]
pub fn in_use(_path: &Path) -> bool {
    false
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
    create_folders([runtime_dir(), log_dir(), driver_dir(), openvr_shim_dir(), openxr_runtime_dir()])
}

fn create_folders(folders: impl IntoIterator<Item = PathBuf>) -> std::io::Result<()> {
    folders.into_iter().try_for_each(std::fs::create_dir_all)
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
pub fn init_tracing_with_file(default_filter: &str, path: &Path) -> std::io::Result<()> {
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
        #[cfg(any(windows, target_os = "macos"))]
        assert!(dir.ends_with("OpenVRX"), "{}", dir.display());
        #[cfg(not(any(windows, target_os = "macos")))]
        assert!(dir.ends_with("openvrx"));
    }

    #[test]
    fn build_id_is_non_empty() {
        assert!(!build_id().is_empty());
        assert!(!host_description().is_empty());
    }

    /// A folder of its own for a test, which goes with it.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("openvrx-logging-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        /// A file that was last written to so many hours before `now`.
        fn file(&self, name: &str, now: SystemTime, hours: u64, bytes: u64) -> PathBuf {
            let path = self.0.join(name);
            let file = std::fs::File::create(&path).unwrap();
            file.set_len(bytes).unwrap();
            file.set_modified(now - Duration::from_secs(hours * 60 * 60)).unwrap();
            path
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const DAY: u64 = 24;

    #[test]
    fn missing_folders_are_created() {
        // Not the real ones: those are the user's.
        let temp = Temp::new("folders");
        let folders = ["a", "a/b", "c"].map(|name| temp.0.join(name));
        create_folders(folders.clone()).unwrap();
        create_folders(folders.clone()).expect("it doesn't matter that they are there");
        assert!(folders.iter().all(|folder| folder.is_dir()));
    }

    #[test]
    fn only_logs_that_are_old_are_removed() {
        let temp = Temp::new("old");
        let now = SystemTime::now();
        temp.file("a month.log", now, 31 * DAY, 10);
        temp.file("LOUD.LOG", now, 31 * DAY, 10);
        temp.file("weeks.log", now, 29 * DAY, 10);
        temp.file("notes.txt", now, 400 * DAY, 10);
        temp.file("log", now, 400 * DAY, 10);
        std::fs::create_dir(temp.0.join("folder.log")).unwrap();
        temp.file("folder.log/inside.log", now, 400 * DAY, 10);
        assert_eq!(tidy_app_logs(&temp.0, now), 2);
        assert_eq!(temp.names(), ["folder.log", "log", "notes.txt", "weeks.log"]);
        assert!(temp.0.join("folder.log/inside.log").is_file());
        assert_eq!(tidy_app_logs(&temp.0, now), 0);
        assert_eq!(tidy_app_logs(&temp.0.join("nothing"), now), 0);
    }

    #[test]
    fn the_oldest_logs_go_when_there_are_too_many() {
        let temp = Temp::new("many");
        let now = SystemTime::now();
        for n in 0..45 {
            temp.file(&format!("{n:02}.log"), now, 2 * DAY + n, 10);
        }
        assert_eq!(tidy_app_logs(&temp.0, now), 5);
        let names = temp.names();
        assert_eq!((names.len(), names.last().unwrap().as_str()), (40, "39.log"));
    }

    #[test]
    fn the_oldest_logs_go_when_they_are_too_large() {
        let temp = Temp::new("large");
        let now = SystemTime::now();
        for n in 1..=4 {
            temp.file(&format!("{n}.log"), now, n * 2 * DAY, 15 * 1024 * 1024);
        }
        assert_eq!(tidy_app_logs(&temp.0, now), 2);
        assert_eq!(temp.names(), ["1.log", "2.log"]);
    }

    #[test]
    fn a_log_of_the_last_day_stays_beyond_every_limit() {
        let temp = Temp::new("recent");
        let now = SystemTime::now();
        for n in 0..45 {
            temp.file(&format!("{n:02}.log"), now, 23, 1024 * 1024);
        }
        temp.file("yesterday.log", now, 25, 10);
        let future = temp.file("future.log", now, 0, 10);
        std::fs::File::options().write(true).open(future).unwrap().set_modified(now + Duration::from_secs(60 * 60)).unwrap();
        assert_eq!(tidy_app_logs(&temp.0, now), 1);
        assert_eq!(temp.names().len(), 46);
        assert!(!temp.0.join("yesterday.log").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_log_that_a_program_has_open_stays() {
        let temp = Temp::new("open");
        let now = SystemTime::now();
        let path = temp.file("running.log", now, 40 * DAY, 10);
        // As the libraries in programs open theirs.
        let open = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        assert_eq!(tidy_app_logs(&temp.0, now), 0);
        drop(open);
        assert_eq!(tidy_app_logs(&temp.0, now), 1);
    }

    #[cfg(windows)]
    #[test]
    fn links_are_neither_followed_nor_removed() {
        let (temp, elsewhere) = (Temp::new("links"), Temp::new("elsewhere"));
        let now = SystemTime::now();
        let target = elsewhere.file("target.log", now, 400 * DAY, 10);
        // Every user may create a link to a folder, unlike one to a file.
        let link = temp.0.join("linked.log");
        let made = std::process::Command::new("cmd.exe").args(["/c", "mklink", "/J"]).args([&link, &elsewhere.0]).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        let to_file = std::os::windows::fs::symlink_file(&target, temp.0.join("file.log")).is_ok();
        assert_eq!(tidy_app_logs(&temp.0, now), 0);
        assert_eq!(temp.names().len(), 1 + usize::from(to_file));
        assert_eq!(tidy_app_logs(&link, now), 0, "the folder itself is a link");
        assert!(target.is_file());
        std::fs::remove_dir(&link).unwrap();
    }
}
