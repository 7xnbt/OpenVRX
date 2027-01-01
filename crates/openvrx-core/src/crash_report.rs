//! The few lines the runtime writes down when it crashes.
//!
//! Its log just stops then, and an exit code doesn't say much.  So the
//! runtime notes which library it was in, and who had called that one:
//!
//! ```text
//! OpenVRX 0.1.0-dev crashed
//! process 4242
//! started 133801234567890123
//! at 2026-01-31 18:29:30 UTC
//! ending no
//! code 0xc0000005
//! in driver_example.dll+0x1f2a
//! reading 0x8
//! called by ntdll.dll+0x5a10
//! ```
//!
//! The process that crashes writes one line after the other, so the last ones
//! may be missing.  The desktop app reads the file to tell the user.
//!
//! Some ends leave no time for that.  The desktop app then sees the exit code
//! of the process and writes a report itself ([`CrashReport::add`]), which has
//! no line that starts with `in`: it crashed, and nobody knows where.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// What names the library of a SteamVR driver starts with.
const DRIVER: &str = "driver_";
/// Windows' code for a heap that is broken (`STATUS_HEAP_CORRUPTION`).
const BROKEN_HEAP: u32 = 0xC000_0374;
/// This many reports are kept besides the one of the last run.
pub const KEPT: usize = 5;

/// What [`watch_again`] calls.
static WATCH: OnceLock<fn()> = OnceLock::new();

/// Have `watch` called whenever a driver's code may have changed who is told
/// of a crash.  Only the first one counts.
pub fn watch_with(watch: fn()) {
    // Another one that is there already does the same.
    let _ = WATCH.set(watch);
}

/// To be called when a driver was loaded or initialized: it may have asked to
/// be told of crashes instead of the runtime.
pub fn watch_again() {
    if let Some(watch) = WATCH.get() {
        watch();
    }
}

/// A time, written as `2026-01-31 18:29:30 UTC`.  Nothing is allocated for
/// that, so it can be used in a crash.
pub struct Utc(pub SystemTime);

impl std::fmt::Display for Utc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let seconds = self.0.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let (days, time) = (seconds / 86_400, seconds % 86_400);
        // Counted in years that begin in March, so that a leap day is the last
        // one, from the year 0.  400 years always have the same days.
        let days = days + 719_468;
        let (era, day) = (days / 146_097, days % 146_097);
        let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let day = day - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        let year = era * 400 + year + u64::from(month <= 2);
        write!(f, "{year}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC", time / 3600, time / 60 % 60, time % 60)
    }
}

/// What is known about a crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    /// The process that crashed.
    pub process: u32,
    /// When it was started, in the system's own count.  Numbers of processes
    /// are used again; together with this one is unique.
    pub started: Option<u64>,
    /// The system's number for what happened: an exception's on Windows, a
    /// signal's on Linux.
    pub code: u32,
    /// It was ending anyway.
    pub ending: bool,
    /// Where it happened: `library+offset`, or only an address outside of
    /// every library.
    pub place: Option<String>,
    /// Who had called that, the last one first.
    pub callers: Vec<String>,
}

impl CrashReport {
    /// The file for the runtime's crash.  It is empty until there is one.
    pub fn path() -> PathBuf {
        Self::path_in(&crate::logging::log_dir())
    }

    /// The same in another folder for logs.
    pub fn path_in(logs: &Path) -> PathBuf {
        logs.join("openvrxd.crash.txt")
    }

    /// Where the next runtime puts the report in `file` when it starts.
    pub fn previous(file: &Path) -> PathBuf {
        file.with_extension("previous.txt")
    }

    /// Where the reports of earlier crashes are, the last one first.
    pub fn earlier(file: &Path) -> [PathBuf; KEPT] {
        std::array::from_fn(|index| match index {
            0 => Self::previous(file),
            index => file.with_extension(format!("previous-{}.txt", index + 1)),
        })
    }

    /// Make room for one more report of an earlier crash, and say where it
    /// goes.  The oldest one goes when there are [`KEPT`].
    fn make_room(file: &Path) -> PathBuf {
        let places = Self::earlier(file);
        let free = places.iter().position(|place| !place.exists()).unwrap_or(KEPT - 1);
        for index in (1..=free).rev() {
            if let Err(error) = std::fs::rename(&places[index - 1], &places[index]) {
                // The new one is worth more.
                tracing::warn!(%error, file = %places[index - 1].display(), "the report of an earlier crash can't be kept");
            }
        }
        let [first, ..] = places;
        first
    }

    /// Put the report in `file` aside, to those of earlier crashes.
    pub fn put_aside(file: &Path) -> io::Result<()> {
        std::fs::rename(file, Self::make_room(file))
    }

    /// Write down that this process crashed, which left no report itself: only
    /// the code it ended with is known.  It goes to those of earlier crashes,
    /// as the next runtime may use the file in `logs` already.
    pub fn add(logs: &Path, process: u32, started: Option<u64>, code: u32) -> io::Result<()> {
        std::fs::create_dir_all(logs)?;
        let started = started.map_or_else(String::new, |started| format!("started {started}\n"));
        let build = crate::logging::build_id();
        let text = format!(
            "OpenVRX {build} crashed\nprocess {process}\n{started}at {}\ncode {code:#x}\n\
             noted by the desktop app: it left no report itself\n",
            Utc(SystemTime::now())
        );
        std::fs::write(Self::make_room(&Self::path_in(logs)), text)
    }

    /// The reports there are, the oldest first: those of earlier crashes, and
    /// that of the last run if it crashed and hasn't been put aside yet.
    pub fn kept() -> Vec<Self> {
        Self::kept_in(&crate::logging::log_dir())
    }

    /// The same in another folder for logs.
    pub fn kept_in(logs: &Path) -> Vec<Self> {
        let file = Self::path_in(logs);
        let earlier = Self::earlier(&file);
        earlier.iter().rev().chain([&file]).filter_map(|file| Self::read(file)).collect()
    }

    /// Read a report.  `None` when there is none, or not enough of it.
    pub fn read(file: &Path) -> Option<Self> {
        Self::parse(&String::from_utf8_lossy(&std::fs::read(file).ok()?))
    }

    fn parse(text: &str) -> Option<Self> {
        let value = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' '));
        Some(Self {
            process: value("process")?.parse().ok()?,
            started: value("started").and_then(|number| number.parse().ok()),
            code: u32::from_str_radix(value("code")?.strip_prefix("0x")?, 16).ok()?,
            ending: value("ending") == Some("yes"),
            place: value("in").map(str::to_owned),
            callers: text.lines().filter_map(|line| line.strip_prefix("called by ")).map(str::to_owned).collect(),
        })
    }

    /// Whether this is about the process with this number.  Numbers are used
    /// again, so the times at which it was started must be the same as far as
    /// both are known.
    pub fn is_about(&self, process: u32, started: Option<u64>) -> bool {
        self.process == process && self.started.zip(started).is_none_or(|(own, its)| own == its)
    }

    /// The library it crashed in.
    pub fn library(&self) -> Option<&str> {
        library(self.place.as_deref()?)
    }

    /// The libraries whose code was running: the one it crashed in, and those
    /// that had called it, the last one first.
    pub fn libraries(&self) -> impl Iterator<Item = &str> {
        self.place.iter().chain(&self.callers).filter_map(|place| library(place))
    }

    /// Whether the libraries tell whose fault it was.  Those that everybody
    /// uses don't, and neither does a broken heap: it shows wherever the heap
    /// is used next.
    pub fn names_a_culprit(&self) -> bool {
        self.code != BROKEN_HEAP && self.library().is_some() && self.libraries().any(|name| !is_everybodys(name))
    }

    /// The library of the driver whose code was running: the one it crashed
    /// in, or the nearest one that had called that.
    pub fn driver(&self) -> Option<&str> {
        let is_driver = |name: &&str| name.get(..DRIVER.len()).is_some_and(|start| start.eq_ignore_ascii_case(DRIVER));
        self.libraries().find(is_driver)
    }
}

/// Whether a library belongs to the system or to the language C.  A mistake
/// that shows in one was made by whoever had called it.
fn is_everybodys(library: &str) -> bool {
    const NAMES: [&str; 13] = [
        "ntdll.", "kernel32.", "kernelbase.", "ucrtbase.", "msvcrt.", "vcruntime", "msvcp",
        "libc.so", "libm.so", "libpthread.so", "libstdc++.so", "libgcc_s.so", "ld-linux",
    ];
    let library = library.to_ascii_lowercase();
    NAMES.iter().any(|name| library.starts_with(name))
}

/// The library in `library+offset`.
fn library(place: &str) -> Option<&str> {
    place.rsplit_once('+').map(|(name, _)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = "OpenVRX 0.1.0-dev crashed\nprocess 4242\nending no\ncode 0xc0000005\nin ntdll.dll+0x1f2a\nreading 0x8\n\
                         called by helper+more.dll+0x10\ncalled by 0x7ff012340000\ncalled by Driver_example.dll+0x5a10\ncalled by openvrx.exe+0x1\n";

    #[test]
    fn a_report_names_the_library_and_the_driver_that_had_called_it() {
        let report = CrashReport::parse(WHOLE).unwrap();
        assert_eq!((report.process, report.code, report.ending), (4242, 0xC000_0005, false));
        assert_eq!((report.library(), report.driver()), (Some("ntdll.dll"), Some("Driver_example.dll")));
        assert_eq!(library(&report.callers[0]), Some("helper+more.dll"));
        assert!(CrashReport::parse(&WHOLE.replace("ending no", "ending yes")).unwrap().ending);
        assert_eq!(report.started, None, "as OpenVRX wrote it up to 0.1.3");
        assert_eq!(CrashReport::parse(&WHOLE.replace("ending no", "started 77\nending no")).unwrap().started, Some(77));
    }

    #[test]
    fn a_process_that_has_the_same_number_later_is_another_one() {
        let report = CrashReport::parse(&WHOLE.replace("ending no", "started 77")).unwrap();
        assert!(report.is_about(4242, Some(77)) && report.is_about(4242, None));
        assert!(!report.is_about(4242, Some(78)) && !report.is_about(4243, Some(77)));
        assert!(CrashReport::parse(WHOLE).unwrap().is_about(4242, Some(77)), "it may not say");
    }

    #[test]
    fn libraries_that_everybody_uses_are_nobodys_fault() {
        let names_one = |text: &str| CrashReport::parse(&format!("process 1\ncode 0xc0000005\n{text}")).unwrap().names_a_culprit();
        assert!(!names_one("in ntdll.dll+0x1\n") && !names_one("in VCRUNTIME140_1.dll+0x1\ncalled by KERNELBASE.dll+0x1\n"));
        assert!(!names_one("in libc.so.6+0x1\ncalled by libstdc++.so.6+0x1\n"));
        assert!(names_one("in ntdll.dll+0x1\ncalled by openvrx.exe+0x1\n") && names_one("in graphics.dll+0x1\ncalled by ntdll.dll+0x1\n"));
        assert!(!names_one("in 0x8\ncalled by openvrx.exe+0x1\n"), "whose object it had called isn't known");
        assert!(!names_one(""), "nobody knows where");
    }

    #[test]
    fn a_report_that_was_cut_short_says_what_it_can() {
        let until = |end: &str| CrashReport::parse(&WHOLE[..WHOLE.find(end).unwrap()]);
        let report = until("in ntdll").unwrap();
        assert_eq!((report.code, report.library(), report.driver()), (0xC000_0005, None, None));
        assert_eq!(until("code"), None);
        assert_eq!(CrashReport::parse(""), None);
        assert_eq!(CrashReport::read(Path::new("no/such/file")), None);
    }

    #[test]
    fn the_last_reports_are_kept_and_the_oldest_goes() {
        let logs = std::env::temp_dir().join(format!("openvrx-crash-reports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&logs);
        let file = CrashReport::path_in(&logs);
        let processes = || CrashReport::kept_in(&logs).iter().map(|report| report.process).collect::<Vec<_>>();
        assert_eq!(processes(), [0; 0]);
        std::fs::create_dir_all(&logs).unwrap();
        for process in 1..=7 {
            std::fs::write(&file, format!("process {process}\ncode 0xc0000005\n")).unwrap();
            assert_eq!(processes().last(), Some(&process), "it isn't put aside yet");
            CrashReport::put_aside(&file).unwrap();
            assert!(!file.exists());
        }
        assert_eq!(processes(), [3, 4, 5, 6, 7]);
        assert_eq!(CrashReport::read(&CrashReport::previous(&file)).map(|report| report.process), Some(7));

        // One that was removed by hand makes room, and no other has to go.
        std::fs::remove_file(&CrashReport::earlier(&file)[1]).unwrap();
        CrashReport::add(&logs, 8, Some(77), 0xC000_0409).unwrap();
        assert_eq!(processes(), [3, 4, 5, 7, 8]);
        let added = CrashReport::kept_in(&logs).pop().unwrap();
        assert_eq!((added.started, added.code, added.ending), (Some(77), 0xC000_0409, false));
        assert_eq!((added.place.as_deref(), added.library(), added.driver()), (None, None, None), "nobody knows where");
        std::fs::remove_dir_all(&logs).unwrap();
    }

    #[test]
    fn times_are_written_as_people_read_them() {
        let text = |seconds| Utc(UNIX_EPOCH + std::time::Duration::from_secs(seconds)).to_string();
        assert_eq!(text(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(text(951_782_399), "2000-02-28 23:59:59 UTC");
        assert_eq!(text(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(text(951_868_800), "2000-03-01 00:00:00 UTC");
        assert_eq!(text(1_735_689_599), "2024-12-31 23:59:59 UTC");
        assert_eq!(text(1_798_741_770), "2026-12-31 18:29:30 UTC");
        assert_eq!(text(4_107_542_400), "2100-03-01 00:00:00 UTC");
    }

    #[test]
    fn a_place_outside_of_every_library_has_no_library() {
        let report = CrashReport::parse("process 1\ncode 0xc0000005\nin 0x8\n").unwrap();
        assert_eq!((report.place.as_deref(), report.library()), (Some("0x8"), None));
    }
}
