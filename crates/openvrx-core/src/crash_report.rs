//! The few lines the runtime writes down when it crashes.
//!
//! Its log just stops then, and an exit code doesn't say much.  So the
//! runtime notes which library it was in, and who had called that one:
//!
//! ```text
//! OpenVRX 0.1.0-dev crashed
//! process 4242
//! ending no
//! code 0xc0000005
//! in driver_example.dll+0x1f2a
//! reading 0x8
//! called by ntdll.dll+0x5a10
//! ```
//!
//! The process that crashes writes one line after the other, so the last ones
//! may be missing.  The desktop app reads the file to tell the user.

use std::path::{Path, PathBuf};

/// What names the library of a SteamVR driver starts with.
const DRIVER: &str = "driver_";

/// What is known about a crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    /// The process that crashed.
    pub process: u32,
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

    /// Read a report.  `None` when there is none, or not enough of it.
    pub fn read(file: &Path) -> Option<Self> {
        Self::parse(&String::from_utf8_lossy(&std::fs::read(file).ok()?))
    }

    fn parse(text: &str) -> Option<Self> {
        let value = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' '));
        Some(Self {
            process: value("process")?.parse().ok()?,
            code: u32::from_str_radix(value("code")?.strip_prefix("0x")?, 16).ok()?,
            ending: value("ending") == Some("yes"),
            place: value("in").map(str::to_owned),
            callers: text.lines().filter_map(|line| line.strip_prefix("called by ")).map(str::to_owned).collect(),
        })
    }

    /// The library it crashed in.
    pub fn library(&self) -> Option<&str> {
        library(self.place.as_deref()?)
    }

    /// The library of the driver whose code was running: the one it crashed
    /// in, or the nearest one that had called that.
    pub fn driver(&self) -> Option<&str> {
        let is_driver = |name: &&str| name.get(..DRIVER.len()).is_some_and(|start| start.eq_ignore_ascii_case(DRIVER));
        self.place.iter().chain(&self.callers).filter_map(|place| library(place)).find(is_driver)
    }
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
    fn a_place_outside_of_every_library_has_no_library() {
        let report = CrashReport::parse("process 1\ncode 0xc0000005\nin 0x8\n").unwrap();
        assert_eq!((report.place.as_deref(), report.library()), (Some("0x8"), None));
    }
}
