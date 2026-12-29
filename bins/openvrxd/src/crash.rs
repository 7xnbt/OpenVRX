//! Writes down where the runtime crashed.
//!
//! Drivers are other people's code in this process, and a mistake in one ends
//! everything.  The log just stops then.  So Windows is asked to call
//! [`on_crash`] first, which writes a [`CrashReport`]: the library it
//! happened in and who had called that.
//!
//! Some crashes never get there: Windows ends a process at once when its heap
//! is broken or a program gives up by itself (`abort`), and a driver's thread
//! that has used up its stack has none left for this.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::ptr::{null_mut, with_exposed_provenance};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::OnceLock;

use openvrx_core::crash_report::CrashReport;
use openvrx_core::logging;
use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR};
use windows_sys::Win32::System::Diagnostics::Debug::{
    RtlLookupFunctionEntry, RtlVirtualUnwind, SetUnhandledExceptionFilter, CONTEXT, EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER,
    UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_IMAGE};
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, GetCurrentThreadStackLimits, Sleep};

/// More callers than this are of no interest.
const MOST_CALLERS: usize = 40;
/// How long a second thread that crashes waits for the report of the first.
const REPORT_TIME_MS: u32 = 2000;
/// `EXCEPTION_CONTINUE_SEARCH`: Windows goes on as without this.
const GO_ON: i32 = 0;

/// The report's file, opened before anything went wrong, and its first lines.
static REPORT: OnceLock<(File, String)> = OnceLock::new();
/// The runtime is ending.
static ENDING: AtomicBool = AtomicBool::new(false);
/// The thread that writes the report, or 0.
static REPORTING: AtomicU32 = AtomicU32::new(0);
/// Whoever was to be called before: a function, or null.
static BEFORE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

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

/// Drivers may ask to be called instead.  Called now and then, this puts
/// [`on_crash`] first again; theirs is called after it.
pub fn stay() {
    if REPORT.get().is_none() {
        return;
    }
    // SAFETY: the function has the right signature and stays.
    let before = unsafe { SetUnhandledExceptionFilter(Some(on_crash)) };
    let before = before.map_or(null_mut(), |function| function as *mut c_void);
    if before != on_crash as *mut c_void {
        BEFORE.store(before, Ordering::Release);
    }
}

/// From now on the runtime ends, so a crash doesn't matter as much.
pub fn note_ending() {
    ENDING.store(true, Ordering::Release);
}

/// Called by Windows in the thread that crashed.  Other threads may hold any
/// lock, so nothing here may log or allocate.
unsafe extern "system" fn on_crash(exception: *const EXCEPTION_POINTERS) -> i32 {
    let me = GetCurrentThreadId();
    match REPORTING.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {}
        // Writing the report crashed: what is written has to do.
        Err(thread) if thread == me => return GO_ON,
        Err(_) => {
            Sleep(REPORT_TIME_MS);
            return GO_ON;
        }
    }
    if let Some((file, start)) = REPORT.get() {
        write(file, start, &*exception);
    }
    let before = BEFORE.load(Ordering::Acquire);
    // The library it is in may be gone.
    if before.is_null() || !is_in_library(before as u64) {
        return GO_ON;
    }
    // SAFETY: Windows gave it to `stay` as such a function.
    let before = std::mem::transmute::<*mut c_void, LPTOP_LEVEL_EXCEPTION_FILTER>(before);
    before.map_or(GO_ON, |function| function(exception))
}

/// Write the report, the most important lines first.
unsafe fn write(file: &File, start: &str, exception: &EXCEPTION_POINTERS) {
    let record = &*exception.ExceptionRecord;
    let mut line = Line::new(file);
    // Nothing can be done about an error here.
    let _ = line.file.write_all(start.as_bytes());
    let _ = writeln!(line, "ending {}", if ENDING.load(Ordering::Acquire) { "yes" } else { "no" });
    let _ = writeln!(line, "code {:#x}", record.ExceptionCode as u32);
    let _ = writeln!(line, "in {}", Place(record.ExceptionAddress as u64));
    if matches!(record.ExceptionCode, EXCEPTION_ACCESS_VIOLATION | EXCEPTION_IN_PAGE_ERROR) {
        let what = match record.ExceptionInformation[0] {
            0 => "reading",
            1 => "writing",
            _ => "running",
        };
        let _ = writeln!(line, "{what} {:#x}", record.ExceptionInformation[1]);
    }
    let (mut low, mut high) = (0, 0);
    GetCurrentThreadStackLimits(&mut low, &mut high);
    let mut context: CONTEXT = *exception.ContextRecord;
    for _ in 0..MOST_CALLERS {
        // A broken stack leads anywhere.
        if !(low..high - 8).contains(&(context.Rsp as usize)) || context.Rsp % 8 != 0 {
            break;
        }
        let mut base = 0;
        let function = RtlLookupFunctionEntry(context.Rip, &mut base, null_mut());
        if function.is_null() {
            // A function without an entry doesn't touch the stack, so the
            // caller's address is on top.  A jump to nowhere looks the same.
            context.Rip = with_exposed_provenance::<u64>(context.Rsp as usize).read();
            context.Rsp += 8;
        } else {
            let (mut data, mut frame): (*mut c_void, u64) = (null_mut(), 0);
            RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, context.Rip, function, &mut context, &mut data, &mut frame, null_mut());
        }
        if context.Rip == 0 {
            break;
        }
        let _ = writeln!(line, "called by {}", Place(context.Rip));
    }
}

/// One line at a time in memory of its own, so that nothing is allocated.
struct Line<'a> {
    file: &'a File,
    text: [u8; 600],
    length: usize,
}

impl<'a> Line<'a> {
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

/// What is mapped around an address.
fn around(address: u64) -> MEMORY_BASIC_INFORMATION {
    // SAFETY: plain numbers, for which zero is fine; the address is only
    // looked up.
    unsafe {
        let mut about: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        VirtualQuery(with_exposed_provenance(address as usize), &mut about, size_of::<MEMORY_BASIC_INFORMATION>());
        about
    }
}

fn is_in_library(address: u64) -> bool {
    around(address).Type == MEM_IMAGE
}

/// An address, written as a library's name and a place in it.  The usual
/// functions for that wait for the list of libraries, which another thread
/// may be changing; these two only ask the system.
struct Place(u64);

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let about = around(self.0);
        let mut path = [0u16; 512];
        let length = if about.Type == MEM_IMAGE {
            // SAFETY: the buffer is as long as said.
            unsafe { K32GetMappedFileNameW(GetCurrentProcess(), about.AllocationBase, path.as_mut_ptr(), path.len() as u32) }
        } else {
            0
        };
        let path = &path[..(length as usize).min(path.len())];
        // Without the folders, which may have the user's name in them.
        let name = path.rsplit(|c| *c == u16::from(b'\\')).next().unwrap_or_default();
        if name.is_empty() {
            return write!(f, "{:#x}", self.0);
        }
        for c in char::decode_utf16(name.iter().copied()) {
            f.write_char(c.unwrap_or(char::REPLACEMENT_CHARACTER))?;
        }
        write!(f, "+{:#x}", self.0 - about.AllocationBase as u64)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX};

    use super::*;

    /// The file for the report of a test program that is to crash.
    const REPORT_TO: &str = "OPENVRX_TEST_CRASH_REPORT";
    /// An address nobody may read or write.
    const NOWHERE: usize = 8;

    /// Runs the test `name` once more in a process of its own, in which this
    /// returns the file for its report.  Here it returns the process's exit
    /// code and what it wrote.
    fn crash(name: &str) -> Result<PathBuf, (u32, String)> {
        if let Some(file) = std::env::var_os(REPORT_TO) {
            // SAFETY: plain call.  Windows shows no window about the crash.
            unsafe { SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS) };
            return Ok(file.into());
        }
        let folder = std::env::temp_dir().join(format!("openvrx-crash-{name}-{}", std::process::id()));
        let file = CrashReport::path_in(&folder);
        let test = format!("crash::tests::{name}");
        let ended = Command::new(std::env::current_exe().unwrap()).args(["--exact", &test, "--nocapture"]).env(REPORT_TO, &file).output().unwrap();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&folder);
        Err((ended.status.code().unwrap() as u32, text))
    }

    /// The name of this program's file.
    fn this_program() -> String {
        std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned()
    }

    fn report(text: &str) -> CrashReport {
        let file = std::env::temp_dir().join(format!("openvrx-crash-text-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::write(&file, text).unwrap();
        let report = CrashReport::read(&file);
        let _ = std::fs::remove_file(&file);
        report.unwrap_or_else(|| panic!("not a report: {text:?}"))
    }

    #[test]
    fn a_crash_leaves_the_place_behind() {
        let (code, text) = match crash("a_crash_leaves_the_place_behind") {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: it isn't, on purpose.
                let read = unsafe { std::ptr::with_exposed_provenance::<u64>(NOWHERE).read_volatile() };
                panic!("it read {read}");
            }
            Err(ended) => ended,
        };
        assert_eq!(code, 0xC000_0005, "Windows still sees the crash");
        let report = report(&text);
        assert_eq!((report.code, report.ending), (code, false));
        assert_eq!(report.library(), Some(this_program().as_str()));
        assert!(text.contains("\nreading 0x8\n") && report.callers.len() > 3, "{text}");
        assert!(!text.contains('\\'), "no folders: {text}");
    }

    #[test]
    fn a_crash_in_a_library_names_it_and_its_caller() {
        let (code, text) = match crash("a_crash_in_a_library_names_it_and_its_caller") {
            Ok(file) => {
                install(&file).unwrap();
                note_ending();
                // SAFETY: the library is always there and the function has
                // this type.  What it is told to write to isn't there.
                unsafe {
                    let library = libloading::Library::new("ntdll.dll").unwrap();
                    let write: libloading::Symbol<unsafe extern "system" fn(*mut c_void, *const u16)> = library.get(b"RtlInitUnicodeString\0").unwrap();
                    write(std::ptr::with_exposed_provenance_mut(NOWHERE), std::ptr::null());
                }
                panic!("it wrote to nowhere");
            }
            Err(ended) => ended,
        };
        let report = report(&text);
        assert_eq!((code, report.ending), (0xC000_0005, true));
        assert_eq!(report.library().map(str::to_lowercase).as_deref(), Some("ntdll.dll"));
        assert!(report.callers[0].starts_with(&this_program()), "{text}");
    }

    /// Exit code of [`a_drivers_own`].
    const DRIVERS_CODE: u32 = 77;

    /// What a driver might put in place for its own crashes.
    unsafe extern "system" fn a_drivers_own(_: *const EXCEPTION_POINTERS) -> i32 {
        std::process::exit(DRIVERS_CODE as i32);
    }

    #[test]
    fn a_driver_that_waits_for_crashes_too_gets_its_turn_afterwards() {
        let (code, text) = match crash("a_driver_that_waits_for_crashes_too_gets_its_turn_afterwards") {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: the function has the right signature and stays.
                unsafe { SetUnhandledExceptionFilter(Some(a_drivers_own)) };
                stay();
                stay();
                // SAFETY: it isn't, on purpose.
                let read = unsafe { std::ptr::with_exposed_provenance::<u64>(NOWHERE).read_volatile() };
                panic!("it read {read}");
            }
            Err(ended) => ended,
        };
        assert_eq!(code, DRIVERS_CODE);
        assert_eq!(report(&text).code, 0xC000_0005);
    }

    #[test]
    fn the_report_of_an_earlier_crash_is_kept() {
        let (code, text) = match crash("the_report_of_an_earlier_crash_is_kept") {
            Ok(file) => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, "process 1\ncode 0xc0000005\n").unwrap();
                install(&file).unwrap();
                assert_eq!(std::fs::metadata(&file).unwrap().len(), 0, "this run hasn't crashed");
                let kept = std::fs::read(file.with_extension("previous.txt")).unwrap();
                std::fs::write(&file, kept).unwrap();
                return;
            }
            Err(ended) => ended,
        };
        assert_eq!((code, report(&text).process), (0, 1));
    }
}
