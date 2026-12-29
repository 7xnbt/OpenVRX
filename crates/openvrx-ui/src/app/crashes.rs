//! What the app does about crashes of the runtime.
//!
//! Drivers run inside the runtime, so a mistake in one takes everything down.
//! Whoever wears the headset then sees nothing and would have to take it off
//! to press Start.  So the app starts the runtime again, but not forever: not
//! more than [`MOST_RESTARTS`] times in [`SHORT_TIME`], and not a second time
//! with a driver that has just done it again.

use std::path::PathBuf;

use openvrx_core::crash_report::CrashReport;

/// The runtime isn't started again by itself more often than this ...
const MOST_RESTARTS: usize = 2;
/// ... in this many seconds.
const SHORT_TIME: f64 = 600.0;

/// The crashes of the runtime that this app started.
pub(super) struct Crashes {
    /// The folder with the runtime's logs.
    pub logs: PathBuf,
    /// Those of the last [`SHORT_TIME`]: when, and in which driver.
    recent: Vec<(f64, Option<String>)>,
}

impl Crashes {
    pub fn new(logs: PathBuf) -> Self {
        Self { logs, recent: Vec::new() }
    }

    /// Note a crash.  Returns whether the runtime may be started again.
    pub fn note(&mut self, driver: Option<&str>, now: f64) -> bool {
        self.recent.retain(|(at, _)| now - at < SHORT_TIME);
        let same_driver = driver.is_some_and(|driver| self.recent.iter().any(|(_, other)| other.as_deref() == Some(driver)));
        let again = self.recent.len() < MOST_RESTARTS && !same_driver;
        self.recent.push((now, driver.map(str::to_owned)));
        again
    }

    /// What the process wrote down when it crashed.  A program may have started
    /// the next runtime already, which has put it aside then.
    pub fn report(&self, process: u32) -> Option<CrashReport> {
        let file = CrashReport::path_in(&self.logs);
        let reports = [CrashReport::previous(&file), file].map(|file| CrashReport::read(&file));
        reports.into_iter().flatten().rfind(|report| report.process == process)
    }

    /// The runtime's log.
    pub fn log(&self) -> PathBuf {
        self.logs.join("openvrxd.log")
    }

    /// Put the log aside: the next runtimes only keep the one before theirs.
    /// Returns where it is once the next one runs.
    pub fn keep_log(&self) -> PathBuf {
        let (kept, previous) = (self.logs.join("openvrxd.crashed.log"), self.logs.join("openvrxd.previous.log"));
        // A program was faster, and this is the log of the runtime it started.
        if self.log().exists() && openvrx_core::logging::in_use(&self.log()) {
            return previous;
        }
        match std::fs::rename(self.log(), &kept) {
            Ok(()) => kept,
            Err(error) => {
                tracing::warn!(%error, "the log of the crash can't be put aside");
                previous
            }
        }
    }
}

/// Where the runtime crashed, in words for the user.  It names where it
/// showed, which isn't always who caused it.
pub(super) fn describe(report: Option<&CrashReport>, why: &str) -> String {
    let Some(report) = report else { return format!("{why}.") };
    let advice = "This is a driver. Settings → Drivers can turn it off.";
    match (report.library(), report.driver()) {
        (Some(library), Some(driver)) if library == driver => format!("It crashed in {driver}. {advice}"),
        (Some(library), Some(driver)) => format!("It crashed in {library}, which {driver} had called. {advice}"),
        (Some(library), None) => format!("It crashed in {library} ({why})."),
        (None, Some(driver)) => format!("It crashed in code of {driver}. {advice}"),
        (None, None) => format!("{why}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runtime_is_started_again_twice_in_a_short_time() {
        let mut crashes = Crashes::new(PathBuf::new());
        let again: Vec<_> = [0.0, 10.0, 20.0, 599.0].map(|now| crashes.note(None, now)).into();
        assert_eq!(again, [true, true, false, false]);
        assert!(crashes.note(None, 1300.0), "long ago");
    }

    #[test]
    fn a_driver_that_crashes_again_isnt_tried_a_third_time() {
        let mut crashes = Crashes::new(PathBuf::new());
        assert!(crashes.note(Some("driver_a.dll"), 0.0));
        assert!(crashes.note(Some("driver_b.dll"), 1.0), "another one");
        let mut crashes = Crashes::new(PathBuf::new());
        assert!(crashes.note(Some("driver_a.dll"), 0.0));
        assert!(!crashes.note(Some("driver_a.dll"), 1.0));
        assert!(crashes.note(Some("driver_a.dll"), 700.0), "it worked for long enough");
    }

    #[cfg(windows)]
    #[test]
    fn a_runtime_that_a_program_has_started_meanwhile_keeps_its_log() {
        let logs = std::env::temp_dir().join(format!("openvrx-ui-test-faster-{}", std::process::id()));
        std::fs::create_dir_all(&logs).unwrap();
        let crashes = Crashes::new(logs.clone());
        // What it does when it starts.
        let file = CrashReport::path_in(&logs);
        std::fs::write(CrashReport::previous(&file), "process 7\ncode 0xc0000005\n").unwrap();
        std::fs::write(&file, "").unwrap();
        let open = std::fs::File::create(crashes.log()).unwrap();
        assert_eq!(crashes.report(7).map(|report| report.code), Some(0xC000_0005));
        assert_eq!(crashes.report(8), None);
        assert_eq!(crashes.keep_log(), logs.join("openvrxd.previous.log"));
        assert!(crashes.log().is_file());
        drop(open);
        assert_eq!(crashes.keep_log(), logs.join("openvrxd.crashed.log"));
        let _ = std::fs::remove_dir_all(&logs);
    }

    #[test]
    fn the_user_learns_which_library_it_was() {
        let report = |place: &str, callers: &[&str]| CrashReport {
            process: 1,
            code: 0xC000_0005,
            ending: false,
            place: Some(place.into()),
            callers: callers.iter().map(|caller| (*caller).to_owned()).collect(),
        };
        let say = |report: &CrashReport| describe(Some(report), "exit code 0xC0000005");
        assert_eq!(say(&report("driver_a.dll+0x1", &[])), "It crashed in driver_a.dll. This is a driver. Settings → Drivers can turn it off.");
        assert_eq!(
            say(&report("ntdll.dll+0x1", &["driver_a.dll+0x2"])),
            "It crashed in ntdll.dll, which driver_a.dll had called. This is a driver. Settings → Drivers can turn it off."
        );
        assert_eq!(say(&report("graphics.dll+0x1", &["openvrx.exe+0x2"])), "It crashed in graphics.dll (exit code 0xC0000005).");
        assert_eq!(say(&report("0x8", &[])), "exit code 0xC0000005.");
        assert_eq!(describe(None, "exit code 0xC0000005"), "exit code 0xC0000005.");
    }
}
