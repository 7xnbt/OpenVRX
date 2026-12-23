//! Remembering which driver took OpenVRX down.
//!
//! Drivers run inside OpenVRX's own process, and a mistake in one ends both.
//! So before a driver's code runs for the first time its name is written to
//! a file, which is removed once the driver has run for a few seconds.  Such
//! a file that is there at the next start names a driver that must not be
//! loaded again without the user's consent.
//!
//! Drivers start one right after the other, so there can be several files.
//! They say whether a driver was still starting or had started already.  The
//! one that was starting is the most likely culprit then.
//!
//! A file is also written while a driver is being stopped.  What goes wrong
//! then doesn't keep OpenVRX from starting, so it's only mentioned in the
//! log.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::system;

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

/// What a file says.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Note {
    driver: String,
    pub stage: Stage,
    /// The process the driver runs in.  As long as it lives nothing has
    /// happened.
    process: u32,
    process_start: u64,
}

impl Note {
    /// For a file that can't be read.
    fn lost(driver: &str) -> Self {
        Self { driver: driver.to_owned(), stage: Stage::Start, process: 0, process_start: 0 }
    }

    /// Whether the same process can have left both.
    pub fn may_go_with(&self, other: &Self) -> bool {
        let process = |note: &Self| (note.process, note.process_start);
        process(self) == process(other) || self.process == 0 || other.process == 0
    }
}

/// The folder with the files.
#[derive(Debug)]
pub(crate) struct Markers {
    folder: PathBuf,
    /// Held while a file is read or written.  Drivers start on a thread of
    /// their own, and a note that is read while it is being written looks
    /// like one that a crash cut short.
    busy: Mutex<()>,
}

impl Markers {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.to_path_buf(), busy: Mutex::new(()) }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Note what is about to be done with a driver.
    pub fn set(&self, driver: &str, stage: Stage) -> io::Result<()> {
        let process = std::process::id();
        let note = Note { driver: driver.to_owned(), stage, process, process_start: system::process_start(process).unwrap_or(0) };
        let _busy = self.lock();
        fs::create_dir_all(&self.folder)?;
        let mut file = fs::File::create(self.file(driver))?;
        file.write_all(&serde_json::to_vec_pretty(&note)?)?;
        // It has to be there even if the whole PC goes down.
        file.sync_all()
    }

    /// Nothing bad happened, or the user wants to try it again.
    pub fn clear(&self, driver: &str) -> io::Result<()> {
        let _busy = self.lock();
        match fs::remove_file(self.file(driver)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// What is written about this driver by a process that ended without a
    /// proper end.  `None` when all was well.
    pub fn left(&self, driver: &str) -> Option<Note> {
        let read = {
            let _busy = self.lock();
            fs::read(self.file(driver))
        };
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(driver, %error, "a note about a driver's last start can't be read; it counts as a failed start");
                return Some(Note::lost(driver));
            }
        };
        // The PC may have gone down before all of it reached the disk.
        let Ok(note) = serde_json::from_slice::<Note>(&bytes) else {
            return Some(Note::lost(driver));
        };
        let running = note.process_start != 0 && system::process_start(note.process) == Some(note.process_start);
        (!running).then_some(note)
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

    /// Write a note as if a process had left it that is gone.
    fn left_behind(markers: &Markers, driver: &str, stage: Stage) {
        markers.set(driver, stage).unwrap();
        let file = markers.file(driver);
        let mut note: Note = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        note.process_start -= 1;
        fs::write(&file, serde_json::to_vec(&note).unwrap()).unwrap();
    }

    fn stage(markers: &Markers, driver: &str) -> Option<Stage> {
        markers.left(driver).map(|note| note.stage)
    }

    #[test]
    fn a_driver_that_ended_the_process_is_known_at_the_next_start() {
        let temp = TempFolder::new("markers");
        let markers = Markers::new(&temp.path().join("running"));
        assert_eq!(stage(&markers, "Beacon Thing"), None);
        left_behind(&markers, "Beacon Thing", Stage::Start);
        left_behind(&markers, "other", Stage::Stop);
        assert_eq!(stage(&markers, "Beacon Thing"), Some(Stage::Start));
        assert_eq!(stage(&markers, "other"), Some(Stage::Stop));
        markers.clear("Beacon Thing").unwrap();
        assert_eq!(stage(&markers, "Beacon Thing"), None);
        markers.clear("Beacon Thing").unwrap();
    }

    #[test]
    fn a_driver_in_a_process_that_still_runs_has_done_nothing_wrong() {
        let temp = TempFolder::new("markers-alive");
        let markers = Markers::new(temp.path());
        markers.set("mine", Stage::Start).unwrap();
        assert_eq!(stage(&markers, "mine"), None);
    }

    #[test]
    fn a_note_that_is_being_written_is_not_half_a_note() {
        let temp = TempFolder::new("markers-busy");
        let markers = Markers::new(temp.path());
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for n in 0..150 {
                    markers.set("mine", if n % 2 == 0 { Stage::Start } else { Stage::Trial }).unwrap();
                }
            });
            while !writer.is_finished() {
                assert_eq!(stage(&markers, "mine"), None, "this process runs");
            }
        });
    }

    #[test]
    fn half_a_note_counts_as_a_failed_start() {
        let temp = TempFolder::new("markers-half");
        let markers = Markers::new(temp.path());
        fs::write(markers.file("mine"), "{ \"driver\": \"mi").unwrap();
        assert_eq!(stage(&markers, "mine"), Some(Stage::Start));
        fs::write(markers.file("mine"), "").unwrap();
        assert_eq!(stage(&markers, "mine"), Some(Stage::Start));
    }

    #[test]
    fn notes_of_one_process_go_together() {
        let note = |process, process_start| Note { process, process_start, ..Note::lost("mine") };
        assert!(note(1, 5).may_go_with(&note(1, 5)));
        assert!(!note(1, 5).may_go_with(&note(1, 6)), "the number was used again");
        assert!(!note(1, 5).may_go_with(&note(2, 5)));
        assert!(note(1, 5).may_go_with(&Note::lost("other")), "nobody knows");
    }

    #[test]
    fn any_name_makes_a_file() {
        let temp = TempFolder::new("markers-names");
        let markers = Markers::new(temp.path());
        for name in ["a|b?", "..", "Beacon Bridge", "Größe", "x.y"] {
            markers.set(name, Stage::Start).unwrap();
            assert_eq!(markers.file(name).parent(), Some(temp.path()));
            assert!(markers.file(name).is_file(), "{name}");
        }
    }
}
