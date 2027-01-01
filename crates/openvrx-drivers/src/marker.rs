//! Remembering which driver took OpenVRX down.
//!
//! Drivers run inside OpenVRX's own process, and a mistake in one ends both.
//! So before a driver's code runs for the first time its name is written to
//! a file, which is removed once the driver has run for a few seconds.  Such
//! a file that is there at the next start says that OpenVRX ended meanwhile.
//!
//! That alone doesn't make it the driver's fault.  OpenVRX does more in these
//! seconds than start drivers, and a process also ends because somebody ends
//! it.  So the file is compared with what the process wrote down when it
//! crashed ([`CrashReport`]), and only counts against the driver when that
//! names it or a library that came with it, or when there is nothing to go
//! by.  The numbers stay in the file until the driver has started well, and
//! one that fails again and again is left out ([`Failures::left_out`]).
//!
//! Drivers start one right after the other, so there can be several files.
//! They say whether a driver was still starting or had started already.
//! When nobody knows more, the one that was starting is the likely culprit.
//!
//! A file is also written while a driver is being stopped.  What goes wrong
//! then doesn't keep OpenVRX from starting, so it's only mentioned in the
//! log.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::UNIX_EPOCH;

use openvrx_core::crash_report::CrashReport;
use openvrx_core::logging;
use serde::{Deserialize, Serialize};

use crate::system;

/// A driver that crashed in this many starts in a row is left out.
const MOST_CRASHES: u32 = 2;
/// The same when nobody knows why OpenVRX ended.
const MOST_UNCLEAR: u32 = 3;

/// What was being done with a driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    /// It was being loaded and initialized.
    Start,
    /// It had only just started.
    Trial,
    /// It was being stopped.
    Stop,
}

/// How often in a row a driver's start went wrong.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Failures {
    /// It crashed: the crash report names it.
    pub crashes: u32,
    /// OpenVRX ended meanwhile, and nobody knows why.
    pub unclear: u32,
}

/// Why a driver is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeftOut {
    /// It crashed too often.
    Crashed,
    /// OpenVRX ended too often while it was starting.
    Unclear,
}

impl Failures {
    /// Whether that is too much.
    pub fn left_out(self) -> Option<LeftOut> {
        if self.crashes >= MOST_CRASHES {
            Some(LeftOut::Crashed)
        } else if self.unclear >= MOST_UNCLEAR {
            Some(LeftOut::Unclear)
        } else {
            None
        }
    }
}

/// A driver's library as it was, to notice that it is another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct LibraryFile {
    size: u64,
    /// Nanoseconds since 1970.
    modified: u64,
}

impl LibraryFile {
    fn of(path: &Path) -> Option<Self> {
        let about = fs::metadata(path).ok()?;
        let modified = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        Some(Self { size: about.len(), modified: u64::try_from(modified).ok()? })
    }
}

/// What a file says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    driver: String,
    pub stage: Stage,
    /// The process the driver runs in.  As long as it lives nothing has
    /// happened.
    process: u32,
    process_start: u64,
    /// The OpenVRX that wrote it.  Those up to 0.1.3 didn't say.
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    library: Option<LibraryFile>,
    /// Somebody wanted OpenVRX to end while the driver was starting.
    #[serde(default)]
    asked_to_end: bool,
    /// How this start went is among the failures already.
    #[serde(default)]
    pub judged: bool,
    /// Those of the starts before this one, until it is judged.
    #[serde(default)]
    pub failures: Failures,
}

/// What a start that a process left behind says about the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// It crashed.
    Crashed,
    /// Nobody knows why OpenVRX ended.
    Unclear,
    /// Nothing, because something else crashed.
    SomethingElse,
    /// Nothing, because OpenVRX was to end.
    WasToEnd,
    /// Nothing, because another driver was starting.
    OtherStarted,
    /// It had worked and was being stopped.
    Stopping,
}

impl Note {
    /// Whether the driver and OpenVRX are still the ones it was written for.
    /// If one of them has changed, what went wrong may be repaired.
    pub fn is_about(&self, library: &Path) -> bool {
        self.version.as_deref() == Some(&*logging::build_id()) && self.library == LibraryFile::of(library)
    }

    /// Whether the process that wrote it still runs.
    fn is_under_way(&self) -> bool {
        self.process_start != 0 && system::process_start(self.process) == Some(self.process_start)
    }

    fn is_from_this_process(&self) -> bool {
        self.process == std::process::id() && self.is_under_way()
    }

    /// Whether the same process has left both.
    fn goes_with(&self, other: &Self) -> bool {
        (self.process, self.process_start) == (other.process, other.process_start)
    }

    /// What its process wrote down when it crashed.  Numbers of processes are
    /// used again, so that isn't enough to know it by.  A report that was cut
    /// off before it says where, says nothing.
    fn crash<'a>(&self, reports: &'a [CrashReport]) -> Option<&'a CrashReport> {
        let process = (self.process, Some(self.process_start).filter(|start| *start != 0)?);
        reports.iter().find(|report| report.place.is_some() && report.started.map(|start| (report.process, start)) == Some(process))
    }

    /// What it says about the driver with this library, given all notes that
    /// were left and the reports of earlier runs.
    pub fn verdict<'a>(&self, library: &Path, mut left: impl Iterator<Item = &'a Note>, reports: &[CrashReport]) -> Verdict {
        if self.stage == Stage::Stop {
            return Verdict::Stopping;
        }
        if let Some(crash) = self.crash(reports) {
            let file = library.file_name().unwrap_or_default().to_string_lossy();
            // Drivers bring libraries of their own, which may crash on threads
            // that the driver's own code never appears in.
            let came_with_it = |name: &str| library.with_file_name(name).is_file();
            match crash.driver() {
                Some(name) if name.eq_ignore_ascii_case(&file) => return Verdict::Crashed,
                Some(_) => return Verdict::SomethingElse,
                None if crash.libraries().any(came_with_it) => return Verdict::Crashed,
                None if crash.names_a_culprit() => return Verdict::SomethingElse,
                // As without a report.
                None => {}
            }
        }
        if self.asked_to_end {
            Verdict::WasToEnd
        } else if self.stage == Stage::Trial && left.any(|other| other.stage == Stage::Start && other.goes_with(self)) {
            Verdict::OtherStarted
        } else {
            Verdict::Unclear
        }
    }
}

/// When this process was started, as notes and crash reports have it.
/// Together with its number that tells it from every other one.
pub fn this_process_start() -> Option<u64> {
    system::process_start(std::process::id())
}

/// The folder with the files.
#[derive(Debug)]
pub(crate) struct Markers {
    folder: PathBuf,
    /// Held while a file is read or written.  Drivers start on a thread of
    /// their own.
    busy: Mutex<()>,
    /// OpenVRX was asked to end.
    ending: AtomicBool,
}

impl Markers {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.to_path_buf(), busy: Mutex::new(()), ending: AtomicBool::new(false) }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Note what is about to be done with a driver.  How often it failed
    /// before stays in the note.
    pub fn set(&self, driver: &str, library: &Path, stage: Stage) -> io::Result<()> {
        let _busy = self.lock();
        let failures = self.read(driver).filter(|note| note.is_about(library)).map(|note| note.failures);
        self.write(&Note {
            driver: driver.to_owned(),
            stage,
            process: std::process::id(),
            process_start: this_process_start().unwrap_or(0),
            version: Some(logging::build_id()),
            library: LibraryFile::of(library),
            asked_to_end: self.ending.load(Ordering::SeqCst),
            judged: false,
            failures: failures.unwrap_or_default(),
        })
    }

    /// The driver has started well or was stopped, so it begins anew.
    pub fn clear(&self, driver: &str) -> io::Result<()> {
        let _busy = self.lock();
        self.remove(driver)
    }

    /// Forget how often it failed: the user wants to try it again.  A start
    /// that is under way stays noted.
    pub fn forgive(&self, driver: &str) -> io::Result<()> {
        let _busy = self.lock();
        match self.read(driver) {
            Some(note) if !note.judged && note.is_from_this_process() => self.write(&Note { failures: Failures::default(), ..note }),
            _ => self.remove(driver),
        }
    }

    /// Keep what came of a start that a process left behind.
    pub fn judge(&self, note: &Note, failures: Failures) -> io::Result<()> {
        let _busy = self.lock();
        if failures == Failures::default() {
            return self.remove(&note.driver);
        }
        self.write(&Note { judged: true, failures, ..note.clone() })
    }

    /// Somebody wants OpenVRX to end.  When it does before these drivers have
    /// started, that says nothing about them, except for the one that hangs.
    pub fn note_ending<'a>(&self, drivers: impl Iterator<Item = &'a str>, hanging: Option<&str>) -> io::Result<()> {
        self.ending.store(true, Ordering::SeqCst);
        // One that can't be written is no reason to leave out the others.
        drivers.filter(|driver| Some(*driver) != hanging).fold(Ok(()), |done, driver| done.and(self.set_asked_to_end(driver, true)))
    }

    /// OpenVRX couldn't end because of this driver.
    pub fn note_hanging(&self, driver: &str) -> io::Result<()> {
        self.set_asked_to_end(driver, false)
    }

    fn set_asked_to_end(&self, driver: &str, asked_to_end: bool) -> io::Result<()> {
        let _busy = self.lock();
        match self.read(driver) {
            Some(note) if !note.judged && note.is_from_this_process() => self.write(&Note { asked_to_end, ..note }),
            _ => Ok(()),
        }
    }

    /// The note about this driver, unless its process still runs.
    pub fn left(&self, driver: &str) -> Option<Note> {
        let _busy = self.lock();
        self.read(driver).filter(|note| !note.is_under_way())
    }

    /// Why the driver with this library isn't started any more, if so.
    pub fn left_out(&self, driver: &str, library: &Path) -> Option<LeftOut> {
        let _busy = self.lock();
        let note = self.read(driver)?;
        note.failures.left_out().filter(|_| note.is_about(library))
    }

    /// One that can't be read counts as none: OpenVRX replaces the files as a
    /// whole, so it is from before it did, or the disk is damaged.
    fn read(&self, driver: &str) -> Option<Note> {
        let bytes = match fs::read(self.file(driver)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(driver, %error, "the note about a driver's last start can't be read; it counts as none");
                return None;
            }
        };
        let note = serde_json::from_slice(&bytes);
        note.inspect_err(|error| tracing::warn!(driver, %error, "the note about a driver's last start is damaged; it counts as none")).ok()
    }

    /// Replace the file in one step, so that the PC may go down at any time:
    /// then either the old note is there or the new one.
    fn write(&self, note: &Note) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let file = self.file(&note.driver);
        let unfinished = file.with_extension("tmp");
        let mut new = fs::File::create(&unfinished)?;
        new.write_all(&serde_json::to_vec_pretty(note)?)?;
        // It has to be there even if the whole PC goes down.
        new.sync_all()?;
        drop(new);
        fs::rename(&unfinished, &file)?;
        // On Linux the names in a folder are saved on their own.
        #[cfg(target_os = "linux")]
        fs::File::open(&self.folder)?.sync_all()?;
        Ok(())
    }

    fn remove(&self, driver: &str) -> io::Result<()> {
        match fs::remove_file(self.file(driver)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn file(&self, driver: &str) -> PathBuf {
        self.folder.join(format!("{}.json", file_name(driver)))
    }
}

/// A driver's name as part of a path.  Names are nearly free text; whatever
/// Windows doesn't allow in a file's name is replaced.
pub(crate) fn file_name(driver: &str) -> String {
    let safe = |c: char| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') { c } else { '_' };
    driver.trim().chars().map(safe).collect::<String>().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    const NOWHERE: &str = "driver_mine.dll";

    fn set(markers: &Markers, driver: &str, stage: Stage) {
        markers.set(driver, Path::new(NOWHERE), stage).unwrap();
    }

    /// A note as if a process had left it that is gone.
    fn left_behind(markers: &Markers, driver: &str, stage: Stage) -> Note {
        set(markers, driver, stage);
        let mut note = markers.read(driver).unwrap();
        note.process_start -= 1;
        markers.write(&note).unwrap();
        markers.left(driver).unwrap()
    }

    /// What the process of a note wrote down when it crashed.
    fn crash(note: &Note, place: &str, callers: &[&str]) -> CrashReport {
        CrashReport {
            process: note.process,
            started: Some(note.process_start),
            code: 0xC000_0005,
            ending: false,
            place: Some(place.into()),
            callers: callers.iter().map(|caller| (*caller).to_owned()).collect(),
        }
    }

    #[test]
    fn a_start_that_was_cut_off_is_known_at_the_next_one() {
        let temp = TempFolder::new("markers");
        let markers = Markers::new(&temp.path().join("running"));
        assert_eq!(markers.left("Beacon Thing"), None);
        assert_eq!(left_behind(&markers, "Beacon Thing", Stage::Start).stage, Stage::Start);
        assert_eq!(left_behind(&markers, "other", Stage::Stop).stage, Stage::Stop);
        markers.clear("Beacon Thing").unwrap();
        assert_eq!(markers.left("Beacon Thing"), None);
        markers.clear("Beacon Thing").unwrap();
    }

    #[test]
    fn a_driver_in_a_process_that_still_runs_has_done_nothing_wrong() {
        let temp = TempFolder::new("markers-alive");
        let markers = Markers::new(temp.path());
        set(&markers, "mine", Stage::Start);
        assert_eq!(markers.left("mine"), None);
    }

    #[test]
    fn a_note_that_is_being_written_is_not_half_a_note() {
        let temp = TempFolder::new("markers-busy");
        let markers = Markers::new(temp.path());
        set(&markers, "mine", Stage::Start);
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| (0..150).for_each(|n| set(&markers, "mine", if n % 2 == 0 { Stage::Start } else { Stage::Trial })));
            while !writer.is_finished() {
                // As another process would read it, which knows no lock.
                let bytes = fs::read(markers.file("mine"));
                assert!(bytes.is_err() || serde_json::from_slice::<Note>(&bytes.unwrap()).is_ok());
                assert_eq!(markers.left("mine"), None, "this process runs");
            }
        });
    }

    #[test]
    fn half_a_note_says_nothing_about_the_driver() {
        let temp = TempFolder::new("markers-half");
        let markers = Markers::new(temp.path());
        for text in ["{ \"driver\": \"mi", ""] {
            fs::write(markers.file("mine"), text).unwrap();
            assert_eq!((markers.left("mine"), markers.left_out("mine", Path::new(NOWHERE))), (None, None));
            set(&markers, "mine", Stage::Start);
            assert!(markers.read("mine").is_some(), "and is replaced");
        }
    }

    #[test]
    fn the_crash_report_says_whose_fault_it_was() {
        let temp = TempFolder::new("markers-crash");
        let markers = Markers::new(temp.path());
        for stage in [Stage::Start, Stage::Trial] {
            let note = left_behind(&markers, "mine", stage);
            let verdict = |report: CrashReport| note.verdict(Path::new(NOWHERE), std::iter::empty(), &[report]);
            assert_eq!(verdict(crash(&note, "Driver_Mine.dll+0x1", &[])), Verdict::Crashed);
            assert_eq!(verdict(crash(&note, "ntdll.dll+0x1", &["driver_mine.dll+0x1", "driver_other.dll+0x1"])), Verdict::Crashed);
            assert_eq!(verdict(crash(&note, "ntdll.dll+0x1", &["driver_other.dll+0x1"])), Verdict::SomethingElse);
            assert_eq!(verdict(crash(&note, "graphics.dll+0x1", &["openvrx.exe+0x1"])), Verdict::SomethingElse);
            // One of another run says nothing, nor does the beginning of one.
            let of_its_own = crash(&note, "driver_mine.dll+0x1", &[]);
            for other in [
                CrashReport { process: note.process + 4, ..of_its_own.clone() },
                CrashReport { started: Some(note.process_start - 1), ..of_its_own.clone() },
                CrashReport { started: None, ..of_its_own.clone() },
                CrashReport { place: None, ..of_its_own.clone() },
            ] {
                assert_eq!(verdict(other), Verdict::Unclear);
            }
            // Crashing is wrong also while OpenVRX ends.
            let ending = Note { asked_to_end: true, ..note.clone() };
            assert_eq!(ending.verdict(Path::new(NOWHERE), std::iter::empty(), &[of_its_own]), Verdict::Crashed);
            assert_eq!(ending.verdict(Path::new(NOWHERE), std::iter::empty(), &[]), Verdict::WasToEnd);
        }
        let stopping = left_behind(&markers, "mine", Stage::Stop);
        let report = crash(&stopping, "driver_mine.dll+0x1", &[]);
        assert_eq!(stopping.verdict(Path::new(NOWHERE), std::iter::empty(), &[report]), Verdict::Stopping);
    }

    #[test]
    fn a_library_that_came_with_the_driver_is_the_drivers() {
        let temp = TempFolder::new("markers-helper");
        let markers = Markers::new(&temp.path().join("running"));
        let library = temp.path().join("driver_mine.dll");
        fs::write(temp.path().join("tracking.dll"), "").unwrap();
        let note = left_behind(&markers, "mine", Stage::Start);
        let verdict = |place: &str, callers: &[&str]| note.verdict(&library, std::iter::empty(), &[crash(&note, place, callers)]);
        assert_eq!(verdict("tracking.dll+0x1", &["kernel32.dll+0x1"]), Verdict::Crashed);
        assert_eq!(verdict("ntdll.dll+0x1", &["tracking.dll+0x1", "kernel32.dll+0x1"]), Verdict::Crashed);
        assert_eq!(verdict("graphics.dll+0x1", &["kernel32.dll+0x1"]), Verdict::SomethingElse);
        // Another driver may have brought the same one.
        assert_eq!(verdict("tracking.dll+0x1", &["driver_other.dll+0x1"]), Verdict::SomethingElse);
    }

    #[test]
    fn a_report_that_names_nobody_clears_nobody() {
        let temp = TempFolder::new("markers-nobody");
        let markers = Markers::new(temp.path());
        let note = left_behind(&markers, "mine", Stage::Start);
        let verdict = |report: CrashReport| note.verdict(Path::new(NOWHERE), std::iter::empty(), &[report]);
        // Code of no library, such as that of one that was unloaded.
        assert_eq!(verdict(crash(&note, "0x8", &[])), Verdict::Unclear);
        // A thread of whoever it may be, in what everybody uses.
        assert_eq!(verdict(crash(&note, "ntdll.dll+0x1", &["KERNEL32.DLL+0x1", "ntdll.dll+0x1"])), Verdict::Unclear);
        assert_eq!(verdict(crash(&note, "ucrtbase.dll+0x1", &["openvrx.exe+0x1"])), Verdict::SomethingElse);
        // A broken heap is noticed by whoever uses it next.
        let broken_heap = |callers: &[&str]| CrashReport { code: 0xC000_0374, ..crash(&note, "ntdll.dll+0x1", callers) };
        assert_eq!(verdict(broken_heap(&["ucrtbase.dll+0x1", "openvrx.exe+0x1"])), Verdict::Unclear);
        assert_eq!(verdict(broken_heap(&["ucrtbase.dll+0x1", "driver_mine.dll+0x1"])), Verdict::Crashed);
    }

    #[test]
    fn without_a_report_whoever_was_starting_is_the_likely_culprit() {
        let temp = TempFolder::new("markers-likely");
        let markers = Markers::new(temp.path());
        let started = left_behind(&markers, "started", Stage::Trial);
        let starting = left_behind(&markers, "starting", Stage::Start);
        let verdict = |note: &Note, other: &Note| note.verdict(Path::new(NOWHERE), [note, other].into_iter(), &[]);
        assert_eq!((verdict(&started, &starting), verdict(&starting, &started)), (Verdict::OtherStarted, Verdict::Unclear));
        let of_another_run = Note { process_start: starting.process_start - 1, ..starting };
        assert_eq!(verdict(&started, &of_another_run), Verdict::Unclear);
    }

    #[test]
    fn failures_are_counted_until_the_driver_starts_or_is_another_one() {
        let temp = TempFolder::new("markers-count");
        let markers = Markers::new(&temp.path().join("running"));
        let library = temp.path().join("driver_mine.dll");
        fs::write(&library, "one").unwrap();
        let fail = |failures: Failures| {
            markers.set("mine", &library, Stage::Start).unwrap();
            markers.judge(&markers.read("mine").unwrap(), failures).unwrap();
            markers.left_out("mine", &library)
        };
        for (crashes, unclear, left_out) in [
            (1, 0, None),
            (1, 2, None),
            (2, 0, Some(LeftOut::Crashed)),
            (0, 3, Some(LeftOut::Unclear)),
        ] {
            assert_eq!(fail(Failures { crashes, unclear }), left_out, "{crashes} and {unclear}");
        }
        // The next start doesn't forget them, and one that goes well does.
        markers.set("mine", &library, Stage::Trial).unwrap();
        assert_eq!(markers.read("mine").unwrap().failures, Failures { crashes: 0, unclear: 3 });
        markers.clear("mine").unwrap();
        assert_eq!(fail(Failures { crashes: 2, unclear: 0 }), Some(LeftOut::Crashed));
        // Another library, or another OpenVRX.
        fs::write(&library, "another").unwrap();
        assert_eq!(markers.left_out("mine", &library), None);
        markers.set("mine", &library, Stage::Start).unwrap();
        assert_eq!(markers.read("mine").unwrap().failures, Failures::default());
        assert_eq!(fail(Failures { crashes: 2, unclear: 0 }), Some(LeftOut::Crashed));
        markers.write(&Note { version: Some("0.0.1".into()), ..markers.read("mine").unwrap() }).unwrap();
        assert_eq!(markers.left_out("mine", &library), None);
        // Nothing to count leaves no file.
        assert_eq!(fail(Failures::default()), None);
        assert!(!markers.file("mine").exists());
    }

    #[test]
    fn a_note_of_an_older_openvrx_can_be_read_and_is_about_another_one() {
        let temp = TempFolder::new("markers-old");
        let markers = Markers::new(temp.path());
        let old = r#"{ "driver": "mine", "stage": "trial", "process": 1, "process_start": 1 }"#;
        fs::write(markers.file("mine"), old).unwrap();
        let note = markers.left("mine").unwrap();
        assert_eq!((note.stage, note.judged, note.failures), (Stage::Trial, false, Failures::default()));
        assert!(!note.is_about(Path::new(NOWHERE)));
    }

    #[test]
    fn an_end_that_somebody_wanted_is_noted_but_not_for_one_that_hangs() {
        let temp = TempFolder::new("markers-ending");
        let markers = Markers::new(temp.path());
        let all = ["quick", "hangs", "idle"];
        let asked = |driver: &str| markers.read(driver).unwrap().asked_to_end;
        set(&markers, "quick", Stage::Start);
        set(&markers, "hangs", Stage::Start);
        markers.note_ending(all.into_iter(), Some("hangs")).unwrap();
        assert_eq!((asked("quick"), asked("hangs")), (true, false));
        assert_eq!(markers.read("idle"), None);
        // Its start goes on, and doesn't come to an end.
        set(&markers, "quick", Stage::Trial);
        assert!(asked("quick"));
        markers.note_hanging("quick").unwrap();
        assert!(!asked("quick"));
    }

    #[test]
    fn a_note_that_cant_be_written_leaves_the_others() {
        let temp = TempFolder::new("markers-ending-held");
        let markers = Markers::new(temp.path());
        for driver in ["held", "other"] {
            set(&markers, driver, Stage::Start);
        }
        // Nothing can be written there.
        fs::create_dir(markers.file("held").with_extension("tmp")).unwrap();
        assert!(markers.note_ending(["held", "other"].into_iter(), None).is_err());
        assert!(markers.read("other").unwrap().asked_to_end);
    }

    #[test]
    fn another_try_doesnt_forget_a_start_that_is_under_way() {
        let temp = TempFolder::new("markers-forgive");
        let markers = Markers::new(temp.path());
        set(&markers, "mine", Stage::Start);
        let failed = Note { failures: Failures { crashes: 1, unclear: 1 }, ..markers.read("mine").unwrap() };
        markers.write(&failed).unwrap();
        markers.forgive("mine").unwrap();
        assert_eq!(markers.read("mine"), Some(Note { failures: Failures::default(), ..failed.clone() }));
        markers.write(&Note { judged: true, ..failed }).unwrap();
        markers.forgive("mine").unwrap();
        assert_eq!(markers.read("mine"), None);
    }

    #[test]
    fn any_name_makes_a_file() {
        let temp = TempFolder::new("markers-names");
        let markers = Markers::new(temp.path());
        for name in ["a|b?", "..", "Beacon Bridge", "Größe", "x.y"] {
            set(&markers, name, Stage::Start);
            assert_eq!(markers.file(name).parent(), Some(temp.path()));
            assert!(markers.file(name).is_file(), "{name}");
        }
    }
}
