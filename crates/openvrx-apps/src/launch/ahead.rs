//! Opens a game's program files ahead of the game.
//!
//! A virus scanner checks a file when it is opened for the first time in a
//! while, and whoever opens it waits.  A game loads its libraries one after
//! the other, so it waits for one check after the other: Microsoft Defender
//! held one up for 10 to 14 seconds at every start with about 130 libraries.
//! The scanner can check several at once, though.  So while the game is still
//! starting, OpenVRX opens the same files on a few threads.  Every file is
//! checked as before, only earlier: what the scanner has seen just now it
//! lets through at once.  On a PC of 2026 the first opening of 130 libraries
//! took 3.8 to 5 seconds one by one, and 0.7 to 1.1 seconds eight at a time.
//!
//! Nothing waits for this, and nothing depends on it.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::application::is_inside;
use crate::win::Process;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

/// How many files are opened at once, at most.
const AT_ONCE: usize = 8;
/// How many files are opened for one game, at most.  Those next to its
/// program come first.
const FILES: usize = 1200;
/// How many entries of folders are looked at for one game, at most: somebody
/// may have added a program that lies among everything they ever downloaded.
const ENTRIES: usize = 20_000;
/// How long the files of a folder count as checked.
const FRESH: Duration = Duration::from_secs(5 * 60);

/// What is only in the cloud, as OneDrive has it, or on a slow archive.
/// Opening it would download it.
const ELSEWHERE: u32 = FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// The folders whose files were opened, and when.
static OPENED: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());

/// Open the program files of a game in the background.  `folder` is the
/// game's own.  Doing it again within a few minutes does nothing.
pub fn open_ahead(folder: &Path) {
    // A tool of Windows has thousands of files next to it that it never needs.
    let of_windows = std::env::var_os("SystemRoot").is_some_and(|windows| is_inside(folder, Path::new(&windows)));
    // The root of a drive is nobody's own folder.
    if folder.parent().is_none() || of_windows || !is_first(folder) {
        return;
    }
    let folder = folder.to_owned();
    let work = move || {
        let began = Instant::now();
        let files = program_files(&folder, FILES, ENTRIES);
        let (opened, failed) = open_all(&files, AT_ONCE.min(thread::available_parallelism().map_or(2, usize::from)));
        let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        tracing::info!(folder = %folder.display(), opened, failed, ms, "opened the game's program files ahead of it");
    };
    if let Err(error) = thread::Builder::new().name("open ahead".into()).spawn(work) {
        tracing::warn!(%error, "a game's files aren't opened ahead of it");
    }
}

/// The same for a program that runs already, such as a game that Steam has
/// started: it connects to OpenVRX before it loads most of its libraries.
pub fn open_ahead_of(pid: u32) {
    let Some(program) = Process::open(pid).and_then(|process| process.program()) else {
        tracing::debug!(pid, "a program's files aren't opened ahead of it: where it is can't be told");
        return;
    };
    if let Some(folder) = program.parent() {
        open_ahead(folder);
    }
}

/// Whether the folder's turn has come, and remember that it had it.  It had
/// it with the folder that it is in, too.
fn is_first(folder: &Path) -> bool {
    let mut opened = OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    opened.retain(|(_, at)| at.elapsed() < FRESH);
    if opened.iter().any(|(known, _)| known == folder || is_inside(folder, known)) {
        return false;
    }
    opened.push((folder.to_owned(), Instant::now()));
    true
}

/// Whether this is a file that a scanner checks before it may run.
fn is_program(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("dll") || ending.eq_ignore_ascii_case("exe"))
}

/// The programs and libraries in a folder and the folders in it, the nearest
/// first.  Links to other places aren't followed.
fn program_files(folder: &Path, files: usize, mut entries: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = VecDeque::from([folder.to_owned()]);
    while let Some(folder) = folders.pop_front() {
        let list = match std::fs::read_dir(&folder) {
            Ok(list) => list,
            Err(error) => {
                tracing::debug!(%error, folder = %folder.display(), "a folder of the game can't be read");
                continue;
            }
        };
        for entry in list.flatten() {
            if entries == 0 || found.len() == files {
                return found;
            }
            entries -= 1;
            if entry.metadata().is_ok_and(|about| about.file_attributes() & ELSEWHERE != 0) {
                continue;
            }
            // Of a link this is neither.
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                folders.push_back(path);
            } else if kind.is_file() && is_program(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// Open each file once, several at a time.  Returns how many could be opened
/// and how many couldn't.
fn open_all(files: &[PathBuf], at_once: usize) -> (usize, usize) {
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    thread::scope(|scope| {
        for _ in 0..at_once.min(files.len()) {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(error) = open(path) {
                        failed.fetch_add(1, Ordering::Relaxed);
                        tracing::debug!(%error, path = %path.display(), "a file of the game can't be opened ahead");
                    }
                }
            });
        }
    });
    let failed = failed.into_inner();
    (files.len() - failed, failed)
}

/// Open a file and read its first byte.  Nobody is kept from writing,
/// renaming or deleting it meanwhile.
fn open(path: &Path) -> io::Result<()> {
    let mut file: File = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).open(path)?;
    file.read(&mut [0; 1]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;

    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn programs_and_libraries_are_found_and_the_nearest_come_first() {
        let folder = TempFolder::new("ahead");
        for name in ["game.exe", "Engine.DLL", "readme.txt", r"Data\Managed\code.dll", r"Data\picture.png", r"Data\near.dll"] {
            folder.write(name, "x");
        }
        let names = |files: usize, entries: usize| -> Vec<String> {
            let found = program_files(folder.path(), files, entries);
            found.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect()
        };
        let mut all = names(100, 100);
        assert_eq!(all[2..], ["near.dll", "code.dll"]);
        all.sort();
        assert_eq!(all, ["Engine.DLL", "code.dll", "game.exe", "near.dll"]);
        assert_eq!(names(2, 100).len(), 2, "no more than allowed");
        assert_eq!(names(100, 0).len(), 0);
    }

    #[test]
    fn what_is_not_on_this_pc_is_left_there() {
        let folder = TempFolder::new("ahead-cloud");
        folder.write("here.dll", "x");
        let away = folder.write("away.dll", "x");
        let wide: Vec<u16> = away.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path ends with a zero.
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_OFFLINE) }, 0);
        assert_eq!(program_files(folder.path(), 9, 9), [folder.path().join("here.dll")]);
    }

    #[test]
    fn every_file_is_opened_and_one_that_is_gone_stops_nothing() {
        let folder = TempFolder::new("ahead-open");
        let mut files: Vec<PathBuf> = (0..40).map(|n| folder.write(&format!("{n}.dll"), "x")).collect();
        files.push(folder.write("empty.dll", ""));
        files.insert(3, folder.path().join("gone.dll"));
        assert_eq!(open_all(&files, 8), (41, 1));
        assert_eq!(open_all(&[], 8), (0, 0));
    }

    #[test]
    fn a_folder_has_its_turn_once_in_a_while() {
        let folder = TempFolder::new("ahead-once");
        assert!(is_first(folder.path()));
        assert!(!is_first(folder.path()));
        assert!(!is_first(&folder.path().join("inside")), "it was opened with the folder");
        assert!(is_first(TempFolder::new("ahead-other").path()));
    }
}
