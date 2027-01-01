//! Windows calls [`on_crash`] in a crash, before it ends the process.
//!
//! That isn't so for every crash:
//!
//! - A broken heap ends the process without asking [`on_crash`], but the
//!   exception for it can be seen on its way ([`on_exception`]).
//! - A program that gives up (`abort`), or tells the C library nonsense, ends
//!   at once.  Drivers share the system's C library, which OpenVRX itself
//!   doesn't use, and that one can be asked to say so first ([`SharedC`]).
//! - A thread that has used up its stack has little left for a report, so
//!   another one writes it ([`write_elsewhere`]).
//!
//! What remains is code that finds its own stack broken or asks Windows itself
//! to end the process.  Nobody is told of that but the desktop app, by the
//! exit code.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::io::Write as _;
use std::ops::Range;
use std::ptr::{null_mut, with_exposed_provenance};
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::thread::Thread;
use std::time::SystemTime;

use openvrx_core::crash_report::Utc;
use windows_sys::core::{s, w};
use windows_sys::Win32::Foundation::{
    EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR, EXCEPTION_STACK_OVERFLOW, STATUS_HEAP_CORRUPTION, STATUS_STACK_BUFFER_OVERRUN,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, RtlCaptureContext, RtlLookupFunctionEntry, RtlVirtualUnwind, SetUnhandledExceptionFilter, CONTEXT,
    EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_IMAGE};
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, GetCurrentThreadStackLimits, Sleep};

use super::{Line, ENDING, MOST_CALLERS, REPORT};

/// How long a thread that crashes waits for a report another one writes.
const REPORT_TIME_MS: u32 = 2000;
/// `EXCEPTION_CONTINUE_SEARCH`: Windows goes on as without this.
const GO_ON: i32 = 0;

/// The thread that writes the report, or 0.
static REPORTING: AtomicU32 = AtomicU32::new(0);
/// Whoever was to be called before: a function, or null.
static BEFORE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// Drivers may ask to be called instead.  Called now and then, this puts
/// [`on_crash`] first again; theirs is called after it.
pub fn stay() {
    /// What has to be asked for only once.
    static ONCE: OnceLock<()> = OnceLock::new();
    if REPORT.get().is_none() {
        return;
    }
    ONCE.get_or_init(|| {
        // SAFETY: the function has the right signature and stays.
        if unsafe { AddVectoredExceptionHandler(0, Some(on_exception)) }.is_null() {
            tracing::warn!("a crash by a broken heap won't be written down");
        }
        start_helper();
    });
    // SAFETY: the function has the right signature and stays.
    let before = unsafe { SetUnhandledExceptionFilter(Some(on_crash)) };
    let before = before.map_or(null_mut(), |function| function as *mut c_void);
    if before != on_crash as *mut c_void {
        BEFORE.store(before, Ordering::Release);
    }
    if let Some(shared) = SharedC::get() {
        shared.stay();
    }
}

/// Whether this thread is to write the report: it is the first that crashes.
fn is_first() -> bool {
    // SAFETY: plain call.
    let me = unsafe { GetCurrentThreadId() };
    match REPORTING.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => true,
        // It is written, or writing it crashed: what is there has to do.
        Err(thread) if thread == me => false,
        Err(_) => {
            // The process ends when this goes on.
            // SAFETY: plain call.
            unsafe { Sleep(REPORT_TIME_MS) };
            false
        }
    }
}

/// Called by Windows in the thread that crashed.  Other threads may hold any
/// lock, so nothing here may log or allocate.
unsafe extern "system" fn on_crash(exception: *const EXCEPTION_POINTERS) -> i32 {
    if !is_first() {
        return GO_ON;
    }
    report(&*exception);
    let before = BEFORE.load(Ordering::Acquire);
    // The library it is in may be gone.
    if before.is_null() || !is_in_library(before as u64) {
        return GO_ON;
    }
    // SAFETY: Windows gave it to `stay` as such a function.
    let before = std::mem::transmute::<*mut c_void, LPTOP_LEVEL_EXCEPTION_FILTER>(before);
    before.map_or(GO_ON, |function| function(exception))
}

/// Called by Windows for every exception, also those that somebody expects and
/// takes care of.  Nobody can do that about a broken heap.
unsafe extern "system" fn on_exception(exception: *mut EXCEPTION_POINTERS) -> i32 {
    if (*(*exception).ExceptionRecord).ExceptionCode == STATUS_HEAP_CORRUPTION && is_first() {
        report(&*exception);
    }
    GO_ON
}

/// Write the report about an exception in this thread.
unsafe fn report(exception: &EXCEPTION_POINTERS) {
    let stack = this_stack();
    if (*exception.ExceptionRecord).ExceptionCode == EXCEPTION_STACK_OVERFLOW && write_elsewhere(exception, &stack) {
        return;
    }
    write_exception(exception, &stack);
}

/// The addresses of this thread's stack.
fn this_stack() -> Range<usize> {
    let mut stack = 0..0;
    // SAFETY: both are places for the answer.
    unsafe { GetCurrentThreadStackLimits(&mut stack.start, &mut stack.end) };
    stack
}

/// What a thread without a stack gives to the one that helps it.
struct Handed {
    exception: *const EXCEPTION_POINTERS,
    stack: Range<usize>,
}

/// The thread that helps.
static HELPER: OnceLock<Thread> = OnceLock::new();
/// What it is to write about, until it has.
static HANDED: AtomicPtr<Handed> = AtomicPtr::new(null_mut());

fn start_helper() {
    let help = || loop {
        std::thread::park();
        let handed = HANDED.load(Ordering::Acquire);
        if !handed.is_null() {
            // SAFETY: whoever put it there waits until it is taken away.
            unsafe { write_exception(&*(*handed).exception, &(*handed).stack) };
            HANDED.store(null_mut(), Ordering::Release);
        }
    };
    match std::thread::Builder::new().name("openvrx-crash".into()).spawn(help) {
        Ok(helper) => {
            // `stay` calls this once.
            let _ = HELPER.set(helper.thread().clone());
        }
        Err(error) => tracing::warn!(%error, "a crash by a stack that is used up may not be written down"),
    }
}

/// Have the helper write the report.  Returns whether somebody was there to.
unsafe fn write_elsewhere(exception: &EXCEPTION_POINTERS, stack: &Range<usize>) -> bool {
    let Some(helper) = HELPER.get() else { return false };
    let mut handed = Handed { exception, stack: stack.clone() };
    HANDED.store(&mut handed, Ordering::Release);
    helper.unpark();
    // The process ends after this, so it doesn't matter if it takes longer.
    const STEP_MS: u32 = 5;
    for _ in 0..REPORT_TIME_MS / STEP_MS {
        if HANDED.load(Ordering::Acquire).is_null() {
            break;
        }
        Sleep(STEP_MS);
    }
    true
}

/// Windows keeps parts of it with instructions that need this.
#[repr(align(16))]
struct Aligned(CONTEXT);

unsafe fn write_exception(exception: &EXCEPTION_POINTERS, stack: &Range<usize>) {
    let record = &*exception.ExceptionRecord;
    let is_access = matches!(record.ExceptionCode, EXCEPTION_ACCESS_VIOLATION | EXCEPTION_IN_PAGE_ERROR);
    let more = |line: &mut Line| {
        let what = match record.ExceptionInformation[0] {
            _ if !is_access => return Ok(()),
            0 => "reading",
            1 => "writing",
            _ => "running",
        };
        writeln!(line, "{what} {:#x}", record.ExceptionInformation[1])
    };
    let mut context = Aligned(*exception.ContextRecord);
    write(record.ExceptionCode as u32, record.ExceptionAddress as u64, more, &mut context.0, stack);
}

/// Write the report, the most important lines first.  `context` is where the
/// thread was, and is used up.
unsafe fn write(code: u32, address: u64, more: impl FnOnce(&mut Line) -> std::fmt::Result, context: &mut CONTEXT, stack: &Range<usize>) {
    let Some((file, start)) = REPORT.get() else { return };
    let mut line = Line::new(file);
    // Nothing can be done about an error here.
    let _ = line.file.write_all(start.as_bytes());
    let _ = writeln!(line, "at {}", Utc(SystemTime::now()));
    let _ = writeln!(line, "ending {}", if ENDING.load(Ordering::Acquire) { "yes" } else { "no" });
    let _ = writeln!(line, "code {code:#x}");
    let _ = writeln!(line, "in {}", Place(address));
    let _ = more(&mut line);
    for _ in 0..MOST_CALLERS {
        if !to_caller(context, stack) {
            break;
        }
        let _ = writeln!(line, "called by {}", Place(context.Rip));
    }
}

/// Go from a function to the one that called it.  Returns `false` at the end.
unsafe fn to_caller(context: &mut CONTEXT, stack: &Range<usize>) -> bool {
    // A broken stack leads anywhere.
    if !(stack.start..stack.end - 8).contains(&(context.Rsp as usize)) || context.Rsp % 8 != 0 {
        return false;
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
        RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, context.Rip, function, context, &mut data, &mut frame, null_mut());
    }
    context.Rip != 0
}

/// `signal` of the C library, and what it is given.
type Signal = unsafe extern "C" fn(i32, *mut c_void) -> *mut c_void;
/// `void (*)(const wchar_t*, const wchar_t*, const wchar_t*, unsigned, uintptr_t)`.
type OnNonsense = unsafe extern "C" fn(*const u16, *const u16, *const u16, u32, usize);
type GetOnNonsense = unsafe extern "C" fn() -> Option<OnNonsense>;
type SetOnNonsense = unsafe extern "C" fn(Option<OnNonsense>) -> Option<OnNonsense>;
/// What Windows calls every function it is asked for.
type Found = unsafe extern "system" fn() -> isize;

/// The signal of a program that gives up.
const SIGABRT: i32 = 22;
/// Whoever was to be told of that before: a function, or null.
static ABORT_BEFORE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// The system's C library, which most drivers use.  OpenVRX has one of its own
/// built in, so nothing it does itself is seen here.
struct SharedC {
    signal: Signal,
    nonsense_handler: GetOnNonsense,
    set_nonsense_handler: SetOnNonsense,
}

impl SharedC {
    /// It is looked for once, before there are drivers.
    fn get() -> Option<&'static Self> {
        static FOUND: OnceLock<Option<SharedC>> = OnceLock::new();
        let found = FOUND.get_or_init(|| {
            // SAFETY: the library is part of Windows and stays loaded, and its
            // functions have had these signatures as long as it exists.
            unsafe {
                let library = LoadLibraryExW(w!("ucrtbase.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if library.is_null() {
                    return None;
                }
                let signal = GetProcAddress(library, s!("signal"))?;
                let nonsense_handler = GetProcAddress(library, s!("_get_invalid_parameter_handler"))?;
                let set_nonsense_handler = GetProcAddress(library, s!("_set_invalid_parameter_handler"))?;
                Some(Self {
                    signal: std::mem::transmute::<Found, Signal>(signal),
                    nonsense_handler: std::mem::transmute::<Found, GetOnNonsense>(nonsense_handler),
                    set_nonsense_handler: std::mem::transmute::<Found, SetOnNonsense>(set_nonsense_handler),
                })
            }
        });
        if found.is_none() {
            static TOLD: OnceLock<()> = OnceLock::new();
            TOLD.get_or_init(|| tracing::warn!("a driver that gives up won't be written down: the C library isn't as expected"));
        }
        found.as_ref()
    }

    fn stay(&self) {
        // SAFETY: the functions have the right signatures and stay.
        unsafe {
            let before = (self.signal)(SIGABRT, on_abort as *mut c_void);
            // Small numbers and -1 mean that there is nobody, or an error.
            if before != on_abort as *mut c_void {
                let is_function = !(-1..=1).contains(&(before as isize));
                ABORT_BEFORE.store(if is_function { before } else { null_mut() }, Ordering::Release);
            }
            // One that a driver has set decides what happens then, which
            // needn't be the end.
            if (self.nonsense_handler)().is_none() {
                (self.set_nonsense_handler)(Some(on_nonsense));
            }
        }
    }
}

/// Called by the C library in a thread that gives up.  The process ends when
/// this returns.
unsafe extern "C" fn on_abort(signal: i32) {
    if !is_first() {
        return;
    }
    write_giving_up("it gave up by itself (abort)");
    let before = ABORT_BEFORE.load(Ordering::Acquire);
    if !before.is_null() && is_in_library(before as u64) {
        // SAFETY: the C library gave it to `stay` as such a function.
        std::mem::transmute::<*mut c_void, unsafe extern "C" fn(i32)>(before)(signal);
    }
}

/// Called by the C library when one of its functions is told something that
/// makes no sense.  Without this it ends the process, and so does this.
unsafe extern "C" fn on_nonsense(_: *const u16, _: *const u16, _: *const u16, _: u32, _: usize) {
    /// `FAST_FAIL_INVALID_ARG`
    const REASON: u32 = 5;
    if is_first() {
        write_giving_up("a function was given a value that makes no sense");
    }
    std::arch::asm!("int 0x29", in("ecx") REASON, options(noreturn, nostack));
}

/// Write the report about a thread whose C library is about to end the
/// process.  It says where that was called.
unsafe fn write_giving_up(why: &str) {
    let mut context = Aligned(std::mem::zeroed());
    let context = &mut context.0;
    RtlCaptureContext(context);
    let stack = this_stack();
    // The functions of this module come first.
    let here = around(context.Rip).AllocationBase;
    while around(context.Rip).AllocationBase == here && to_caller(context, &stack) {}
    // Windows ends such a process with this code.
    write(STATUS_STACK_BUFFER_OVERRUN as u32, context.Rip, |line| writeln!(line, "{why}"), context, &stack);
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
    use std::ptr::null;

    use openvrx_core::crash_report::CrashReport;
    use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX};
    use windows_sys::Win32::System::Threading::{CreateThread, WaitForSingleObject, INFINITE};

    use super::super::{install, note_ending};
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
        let test = format!("crash::windows::tests::{name}");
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
        assert!(text.lines().any(|line| line.starts_with("at 20") && line.ends_with(" UTC")), "{text}");
        assert!(report.started.is_some_and(|started| Some(started) > openvrx_drivers::this_process_start()), "after this one: {text}");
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

    /// Calls a function of the C library that drivers share, as they do.
    unsafe fn in_shared_c<T, R>(name: &str, call: impl FnOnce(T) -> R) -> R {
        let library = std::mem::ManuallyDrop::new(libloading::Library::new("ucrtbase.dll").unwrap());
        call(std::mem::transmute_copy(&*library.get::<T>(name.as_bytes()).unwrap()))
    }

    /// Of [`REPORT_TO`]'s file: a driver was told that the process ends.
    static DRIVER_WAS_TOLD: OnceLock<PathBuf> = OnceLock::new();

    unsafe extern "C" fn a_drivers_own_for_abort(_: i32) {
        use std::io::Write as _;
        let file = std::fs::File::options().append(true).open(DRIVER_WAS_TOLD.get().unwrap());
        file.unwrap().write_all(b"the driver was told\n").unwrap();
    }

    #[test]
    fn a_driver_that_gives_up_leaves_a_report() {
        let (code, text) = match crash("a_driver_that_gives_up_leaves_a_report") {
            Ok(file) => {
                install(&file).unwrap();
                DRIVER_WAS_TOLD.set(file).unwrap();
                // SAFETY: the functions have these types.
                unsafe {
                    in_shared_c("signal", |signal: Signal| signal(SIGABRT, a_drivers_own_for_abort as *mut c_void));
                    // As after a driver was loaded.
                    openvrx_core::crash_report::watch_again();
                    in_shared_c("abort", |abort: unsafe extern "C" fn()| abort());
                }
                panic!("it went on");
            }
            Err(ended) => ended,
        };
        assert_eq!(code, 0xC000_0409, "Windows still ends it: {text}");
        let report = report(&text);
        assert_eq!((report.code, report.ending), (code, false));
        assert_eq!(report.library().map(str::to_lowercase).as_deref(), Some("ucrtbase.dll"), "{text}");
        assert!(report.callers.iter().any(|caller| caller.starts_with(&this_program())), "{text}");
        assert!(text.contains("(abort)") && text.ends_with("the driver was told\n"), "{text}");
    }

    #[test]
    fn nonsense_for_the_c_library_leaves_a_report() {
        let (code, text) = match crash("nonsense_for_the_c_library_leaves_a_report") {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: it isn't, on purpose: there has to be a text.
                unsafe { in_shared_c("_wtoi", |number: unsafe extern "C" fn(*const u16) -> i32| assert_eq!(number(null()), 1)) };
                panic!("it went on");
            }
            Err(ended) => ended,
        };
        assert_eq!((code, report(&text).code), (0xC000_0409, 0xC000_0409), "{text}");
        assert_eq!(report(&text).library().map(str::to_lowercase).as_deref(), Some("ucrtbase.dll"), "{text}");
    }

    #[test]
    fn a_broken_heap_leaves_a_report() {
        let (code, text) = match crash("a_broken_heap_leaves_a_report") {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: it isn't, on purpose: memory is given back twice.
                unsafe {
                    in_shared_c("malloc", |malloc: unsafe extern "C" fn(usize) -> *mut c_void| {
                        in_shared_c("free", |free: unsafe extern "C" fn(*mut c_void)| {
                            let memory = malloc(4000);
                            free(memory);
                            free(memory);
                        });
                    });
                }
                panic!("it went on");
            }
            Err(ended) => ended,
        };
        assert_eq!((code, report(&text).code), (0xC000_0374, 0xC000_0374), "{text}");
        assert!(report(&text).callers.iter().any(|caller| caller.starts_with(&this_program())), "{text}");
    }

    /// Calls itself until there is no stack left.
    #[inline(never)]
    fn deeper(level: u64) -> u64 {
        let room = std::hint::black_box([level; 32]);
        if level == u64::MAX {
            return 0;
        }
        deeper(level + 1) + room[(level % 32) as usize]
    }

    /// A thread that Rust knows nothing of, like those of drivers.
    unsafe extern "system" fn without_an_end(_: *mut c_void) -> u32 {
        deeper(0) as u32
    }

    #[test]
    fn a_thread_that_uses_up_its_stack_leaves_a_report() {
        let (code, text) = match crash("a_thread_that_uses_up_its_stack_leaves_a_report") {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: the function has the right signature.
                unsafe {
                    let thread = CreateThread(null(), 0, Some(without_an_end), null(), 0, null_mut());
                    WaitForSingleObject(thread, INFINITE);
                }
                panic!("it went on");
            }
            Err(ended) => ended,
        };
        assert_eq!((code, report(&text).code), (0xC000_00FD, 0xC000_00FD), "{text}");
        assert_eq!(report(&text).library(), Some(this_program().as_str()), "{text}");
        assert_eq!(report(&text).callers.len(), MOST_CALLERS, "{text}");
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
