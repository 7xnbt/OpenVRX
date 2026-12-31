//! Writes down where the runtime crashed.
//!
//! Drivers are other people's code in this process, and a mistake in one ends
//! everything.  The log just stops then.  So the system is asked to call
//! a function of this module first, which writes a [`CrashReport`]: the library
//! it happened in and who had called that.
//!
//! Some crashes never get there.  Windows ends a process at once when its heap
//! is broken or a program gives up by itself (`abort`), and a driver's thread
//! that has used up its stack has none left for this.  That last one is the
//! same on Linux, where a program that gives up does leave a report.  macOS
//! writes reports itself, so there is none of this kind.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use openvrx_core::crash_report::CrashReport;
use openvrx_core::logging;

#[cfg(target_os = "linux")]
pub use linux::stay;
#[cfg(target_os = "macos")]
pub use macos::stay;
#[cfg(windows)]
pub use windows::stay;

/// More callers than this are of no interest.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const MOST_CALLERS: usize = 40;

/// The report's file, opened before anything went wrong, and its first lines.
static REPORT: OnceLock<(File, String)> = OnceLock::new();
/// The runtime is ending.
static ENDING: AtomicBool = AtomicBool::new(false);

/// Get ready for a crash, which will be written to `file`.  The report of an
/// earlier one is kept beside it, and mentioned in the log.
pub fn install(file: &Path) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if std::fs::metadata(file).is_ok_and(|about| about.len() > 0) {
        if let Some(last) = CrashReport::read(file) {
            let (process, code) = (last.process, format_args!("{:#x}", last.code));
            tracing::warn!(process, %code, place = last.place, driver = last.driver(), "an earlier run of the runtime crashed");
        }
        std::fs::rename(file, CrashReport::previous(file))?;
    }
    let opened = File::create(file)?;
    let start = format!("OpenVRX {} crashed\nprocess {}\n", logging::build_id(), std::process::id());
    if REPORT.set((opened, start)).is_ok() {
        stay();
    }
    Ok(())
}

/// From now on the runtime ends, so a crash doesn't matter as much.
pub fn note_ending() {
    ENDING.store(true, Ordering::Release);
}

/// One line at a time in memory of its own, so that nothing is allocated.
#[cfg_attr(target_os = "macos", allow(dead_code))]
struct Line<'a> {
    file: &'a File,
    text: [u8; 600],
    length: usize,
}

impl<'a> Line<'a> {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    fn new(file: &'a File) -> Self {
        Self { file, text: [0; 600], length: 0 }
    }
}

impl std::fmt::Write for Line<'_> {
    /// Text that is too long is cut off.
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for byte in text.bytes() {
            if self.length < self.text.len() - 1 || byte == b'\n' {
                self.text[self.length] = byte;
                self.length += 1;
            }
            if byte == b'\n' {
                let line = &self.text[..std::mem::take(&mut self.length)];
                self.file.write_all(line).map_err(|_| std::fmt::Error)?;
            }
        }
        Ok(())
    }
}
