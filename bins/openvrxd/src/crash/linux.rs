//! The kernel calls [`on_crash`] in a crash: a handler for the signals that
//! end a program because of a mistake in it.
//!
//! Such a signal can come at any place, also while its thread holds a lock.
//! So the report is written with nothing but memory that is there already and
//! calls that a signal handler may make.  Finding the callers is the
//! exception: the compiler's library for that may wait for a lock.  That comes
//! last, when the important lines are written, and an alarm ends the process
//! if it doesn't come back.

use std::ffi::{c_int, c_uint, c_void};
use std::fmt::Write as _;
use std::io::Write as _;
use std::mem::zeroed;
use std::ptr::{null, null_mut, with_exposed_provenance};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;

use openvrx_core::crash_report::Utc;

use super::{Line, ENDING, MOST_CALLERS, REPORT};

/// The signals of a crash.
const SIGNALS: [(c_int, &str); 5] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGILL, "SIGILL"),
    (libc::SIGFPE, "SIGFPE"),
    (libc::SIGABRT, "SIGABRT"),
];
/// How long a second thread that crashes waits for the report of the first,
/// in seconds.
const REPORT_TIME: libc::time_t = 2;
/// The process ends when the report takes longer than this, in seconds.
const LONGEST_REPORT: c_uint = 5;

/// The thread that writes the report, or 0.
static REPORTING: AtomicI32 = AtomicI32::new(0);
/// What was to happen before, in the order of [`SIGNALS`].
static BEFORE: OnceLock<[libc::sigaction; SIGNALS.len()]> = OnceLock::new();

/// Ask for the signals, once.
///
/// A driver may ask for them after this, and then comes first.  That stays so
/// here: a handler can also repair what happened, as those of languages with
/// a runtime of their own do all the time, and then it was no crash.  One that
/// can't calls the handler it has found, which is this one.
pub fn stay() {
    if REPORT.get().is_none() || BEFORE.get().is_some() {
        return;
    }
    // SAFETY: structures of numbers for which zero means nothing special, and
    // calls that only read and write them.
    let before = SIGNALS.map(|(signal, _)| unsafe {
        let mut before: libc::sigaction = zeroed();
        libc::sigaction(signal, null(), &mut before);
        before
    });
    if BEFORE.set(before).is_err() {
        return;
    }
    for (signal, name) in SIGNALS {
        // SAFETY: as above; the function has the signature that the flag
        // `SA_SIGINFO` asks for, and stays.
        let asked = unsafe {
            let mut action: libc::sigaction = zeroed();
            action.sa_sigaction = on_crash as *const () as usize;
            // A thread that has used up its stack may have a second one.
            action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigaction(signal, &action, null_mut())
        };
        if asked != 0 {
            tracing::warn!(error = %std::io::Error::last_os_error(), name, "crashes of this kind won't be written down");
        }
    }
}

/// Called by the kernel in the thread that crashed.
unsafe extern "C" fn on_crash(signal: c_int, about: *mut libc::siginfo_t, context: *mut c_void) {
    let me = libc::gettid();
    let mut next = SIGNALS.iter().position(|(other, _)| *other == signal).and_then(|index| BEFORE.get()?.get(index));
    match REPORTING.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            let mut crash = Crash { signal, about, context };
            with_room(write, (&raw mut crash).cast());
        }
        // Writing the report crashed, or whoever came before calls this
        // again: what is written has to do.
        Err(thread) if thread == me => next = None,
        Err(_) => {
            let time = libc::timespec { tv_sec: REPORT_TIME, tv_nsec: 0 };
            libc::nanosleep(&time, null_mut());
        }
    }
    // Go on as without this: what crashed runs once more after this returns,
    // and crashes again.  A signal that was sent, as a program does that gives
    // up, has to be sent again.  It comes when this has returned, and ends the
    // process: the handler before this one would wait for a second crash.
    let was_sent = (*about).si_code <= 0;
    let usual: libc::sigaction = zeroed();
    libc::sigaction(signal, next.filter(|_| !was_sent).unwrap_or(&usual), null_mut());
    if was_sent {
        libc::raise(signal);
    }
}

/// Memory for the stack of [`write`].
#[cfg(target_arch = "x86_64")]
#[repr(C, align(16))]
struct Room(std::cell::UnsafeCell<[u8; Room::SIZE]>);

#[cfg(target_arch = "x86_64")]
impl Room {
    const SIZE: usize = 256 * 1024;
}

// SAFETY: only the one thread that writes the report uses it.
#[cfg(target_arch = "x86_64")]
unsafe impl Sync for Room {}

/// Call `write` with enough room.  The second stacks that Rust gives its
/// threads for a signal have 8 KiB, which isn't enough to find the callers.
#[cfg(target_arch = "x86_64")]
unsafe fn with_room(write: unsafe extern "C" fn(*mut c_void), crash: *mut c_void) {
    static ROOM: Room = Room(std::cell::UnsafeCell::new([0; Room::SIZE]));
    openvrxd_call_on_stack(ROOM.0.get().cast::<u8>().add(Room::SIZE).cast(), write, crash);
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn with_room(write: unsafe extern "C" fn(*mut c_void), crash: *mut c_void) {
    write(crash);
}

// Calls a function on another stack.  It keeps the old one in `rbx` and says
// so, for `_Unwind_Backtrace` to get from one to the other.
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".pushsection .text.openvrxd_call_on_stack,\"ax\",@progbits",
    ".hidden openvrxd_call_on_stack",
    ".globl openvrxd_call_on_stack",
    ".type openvrxd_call_on_stack,@function",
    "openvrxd_call_on_stack:",
    ".cfi_startproc",
    "push rbx",
    ".cfi_def_cfa_offset 16",
    ".cfi_offset rbx, -16",
    "mov rbx, rsp",
    ".cfi_def_cfa_register rbx",
    "mov rsp, rdi",
    "mov rdi, rdx",
    "call rsi",
    "mov rsp, rbx",
    ".cfi_def_cfa_register rsp",
    "pop rbx",
    ".cfi_def_cfa_offset 8",
    "ret",
    ".cfi_endproc",
    ".size openvrxd_call_on_stack, . - openvrxd_call_on_stack",
    ".popsection",
);

#[cfg(target_arch = "x86_64")]
extern "C" {
    /// `top`: the end of the other stack, on a multiple of 16.
    fn openvrxd_call_on_stack(top: *mut c_void, function: unsafe extern "C" fn(*mut c_void), data: *mut c_void);
}

/// What the kernel told [`on_crash`].
struct Crash {
    signal: c_int,
    about: *const libc::siginfo_t,
    context: *mut c_void,
}

/// Write the report, the most important lines first.
unsafe extern "C" fn write(crash: *mut c_void) {
    // SAFETY: from `on_crash`, which waits meanwhile, as does the kernel's.
    let Crash { signal, about, context } = *crash.cast::<Crash>();
    let about = &*about;
    let Some((file, start)) = REPORT.get() else { return };
    let usual: libc::sigaction = zeroed();
    libc::sigaction(libc::SIGALRM, &usual, null_mut());
    let mut alarm: libc::sigset_t = zeroed();
    libc::sigemptyset(&mut alarm);
    libc::sigaddset(&mut alarm, libc::SIGALRM);
    libc::pthread_sigmask(libc::SIG_UNBLOCK, &alarm, null_mut());
    libc::alarm(LONGEST_REPORT);

    let mut line = Line::new(file);
    // Nothing can be done about an error here.
    let _ = line.file.write_all(start.as_bytes());
    let _ = writeln!(line, "at {}", Utc(SystemTime::now()));
    let _ = writeln!(line, "ending {}", if ENDING.load(Ordering::Acquire) { "yes" } else { "no" });
    let _ = writeln!(line, "code {signal:#x}");
    let name = SIGNALS.iter().find(|(other, _)| *other == signal).map_or("unknown", |(_, name)| name);
    let _ = writeln!(line, "signal {name}");
    if let Some(moment) = Moment::of(context) {
        let _ = writeln!(line, "in {}", Place(moment.instruction));
        // A signal that somebody sent comes at any place, and the registers
        // may still tell of an earlier mistake.
        if let Some(what) = moment.access.filter(|_| about.si_code > 0) {
            let _ = writeln!(line, "{what} {:#x}", about.si_addr() as usize);
        }
        if Module::around(moment.instruction).is_none() && moment.stack % 8 == 0 {
            // A jump to nowhere: the caller's address is on top of the stack.
            let caller = with_exposed_provenance::<usize>(moment.stack).read();
            if Module::around(caller).is_some() {
                let _ = writeln!(line, "called by {}", Place(caller));
            }
        } else {
            let mut callers = Callers { line, crashed: moment.instruction, found: false, left: MOST_CALLERS };
            _Unwind_Backtrace(next_caller, (&raw mut callers).cast());
        }
    }
    libc::alarm(0);
}

/// The state of a thread when a signal came.
struct Moment {
    instruction: usize,
    stack: usize,
    /// What it did with an address, when that was the mistake.
    access: Option<&'static str>,
}

impl Moment {
    #[cfg(target_arch = "x86_64")]
    unsafe fn of(context: *mut c_void) -> Option<Self> {
        /// The processor's number for an address that can't be used so.
        const PAGE_FAULT: i64 = 14;
        let registers = &(*context.cast::<libc::ucontext_t>()).uc_mcontext.gregs;
        let of = |register: c_int| registers[register as usize];
        let access = (of(libc::REG_TRAPNO) == PAGE_FAULT).then(|| match of(libc::REG_ERR) {
            error if error & 16 != 0 => "running",
            error if error & 2 != 0 => "writing",
            _ => "reading",
        });
        Some(Self { instruction: of(libc::REG_RIP) as usize, stack: of(libc::REG_RSP) as usize, access })
    }

    /// Only the signal is known.
    #[cfg(not(target_arch = "x86_64"))]
    unsafe fn of(_context: *mut c_void) -> Option<Self> {
        None
    }
}

// The compiler's library that finds the callers of a function; Rust's own
// uses it for panics.
extern "C" {
    fn _Unwind_Backtrace(each: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int, data: *mut c_void) -> c_int;
    fn _Unwind_GetIP(frame: *mut c_void) -> usize;
}

struct Callers<'a> {
    line: Line<'a>,
    /// Where it crashed.  What comes before that is this handler.
    crashed: usize,
    found: bool,
    left: usize,
}

unsafe extern "C" fn next_caller(frame: *mut c_void, data: *mut c_void) -> c_int {
    /// `_URC_NO_REASON`: go on.
    const GO_ON: c_int = 0;
    /// `_URC_NORMAL_STOP`.
    const STOP: c_int = 4;
    // SAFETY: the structure in `write`, which waits meanwhile.
    let callers = &mut *data.cast::<Callers>();
    let place = _Unwind_GetIP(frame);
    if !callers.found {
        callers.found = place == callers.crashed;
        return GO_ON;
    }
    if place == 0 || callers.left == 0 {
        return STOP;
    }
    callers.left -= 1;
    let _ = writeln!(callers.line, "called by {}", Place(place));
    GO_ON
}

/// An address, written as a library's name and a place in it.  The usual
/// functions for that wait for the list of libraries, which another thread
/// may be changing; the kernel's list can always be read.
struct Place(usize);

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(module) = Module::around(self.0) else { return write!(f, "{:#x}", self.0) };
        for part in module.name().utf8_chunks() {
            f.write_str(part.valid())?;
            if !part.invalid().is_empty() {
                f.write_char(char::REPLACEMENT_CHARACTER)?;
            }
        }
        write!(f, "+{:#x}", self.0 - module.start)
    }
}

/// A file that is mapped into this process, or the part of the kernel that is.
struct Module {
    start: usize,
    /// Without the folders, which may have the user's name in them.
    name: [u8; 128],
    length: usize,
}

impl Module {
    fn name(&self) -> &[u8] {
        &self.name[..self.length]
    }

    /// The one around an address.
    fn around(address: usize) -> Option<Self> {
        let mut search = Search::new(address);
        // SAFETY: a name that ends with a zero, an open descriptor, and a
        // buffer as long as said.
        unsafe {
            let list = libc::open(c"/proc/self/maps".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
            if list < 0 {
                return None;
            }
            let mut buffer = [0u8; 512];
            let mut found = false;
            while !found {
                let read = libc::read(list, buffer.as_mut_ptr().cast(), buffer.len());
                let Some(read) = usize::try_from(read).ok().filter(|read| *read > 0) else { break };
                found = buffer[..read].iter().any(|byte| search.take(*byte));
            }
            libc::close(list);
            found.then_some(search.module)
        }
    }
}

/// Reads the kernel's list letter by letter, so that long lines need no room:
///
/// ```text
/// 7f1c00000000-7f1c00020000 r--p 00000000 08:02 1234      /usr/lib/libc.so.6
/// ```
struct Search {
    address: usize,
    /// The column that is being read, and the number in it so far.
    column: usize,
    number: usize,
    from: usize,
    to: usize,
    device: usize,
    file: usize,
    /// Device and number of the last file, whose parts follow each other.
    last: (usize, usize),
    module: Module,
}

impl Search {
    fn new(address: usize) -> Self {
        let module = Module { start: 0, name: [0; 128], length: 0 };
        Self { address, column: 0, number: 0, from: 0, to: 0, device: 0, file: 0, last: (0, 0), module }
    }

    /// Take the next letter.  True when the module is found.
    fn take(&mut self, letter: u8) -> bool {
        match (self.column, letter) {
            (_, b'\n') => {
                if self.column == 4 {
                    // Without a name there is no blank behind the number.
                    self.file = self.number;
                    self.module.length = 0;
                }
                let is_file = self.file != 0 || self.module.name() == b"[vdso]";
                if is_file && self.last != (self.device, self.file) {
                    (self.module.start, self.last) = (self.from, (self.device, self.file));
                }
                if (self.from..self.to).contains(&self.address) {
                    self.column = 0;
                    self.number = 0;
                    return is_file && self.module.length > 0;
                }
                (self.column, self.number) = (0, 0);
            }
            (5, b' ') if self.module.length == 0 => {}
            // The name begins again after each folder.
            (5, b'/') => self.module.length = 0,
            (5, letter) => {
                if let Some(place) = self.module.name.get_mut(self.module.length) {
                    *place = letter;
                    self.module.length += 1;
                }
            }
            (0, b'-') => (self.from, self.number) = (self.number, 0),
            (column, b' ') => {
                match column {
                    0 => self.to = self.number,
                    3 => self.device = self.number,
                    4 => (self.file, self.module.length) = (self.number, 0),
                    _ => {}
                }
                (self.column, self.number) = (column + 1, 0);
            }
            (column, letter) => {
                let base = if column == 4 { 10 } else { 16 };
                // The rights, and the colon in a device's number, are left out.
                if let Some(digit) = char::from(letter).to_digit(base) {
                    self.number = self.number.wrapping_mul(base as usize).wrapping_add(digit as usize);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::Command;

    use openvrx_core::crash_report::CrashReport;

    use super::super::{install, note_ending};
    use super::*;

    /// The file for the report of a test program that is to crash.
    const REPORT_TO: &str = "OPENVRX_TEST_CRASH_REPORT";
    /// An address nobody may read or write.
    const NOWHERE: usize = 8;

    /// Runs this test once more in a process of its own, in which this
    /// returns the file for its report.  Here it returns the signal that ended
    /// the process and what it wrote.
    fn crash() -> Result<PathBuf, (Option<i32>, String)> {
        if let Some(file) = std::env::var_os(REPORT_TO) {
            return Ok(file.into());
        }
        let test = std::thread::current().name().unwrap().to_owned();
        let folder = std::env::temp_dir().join(format!("openvrx-crash-{}-{}", test.replace(':', "-"), std::process::id()));
        let file = CrashReport::path_in(&folder);
        let ended = Command::new(std::env::current_exe().unwrap()).args(["--exact", &test, "--nocapture"]).env(REPORT_TO, &file).output().unwrap();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&folder);
        Err((ended.status.signal(), text))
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

    fn read_nowhere() -> ! {
        // SAFETY: it isn't, on purpose.
        let read = unsafe { with_exposed_provenance::<u64>(NOWHERE).read_volatile() };
        panic!("it read {read}");
    }

    #[test]
    fn a_crash_leaves_the_place_behind() {
        let (signal, text) = match crash() {
            Ok(file) => {
                install(&file).unwrap();
                read_nowhere();
            }
            Err(ended) => ended,
        };
        assert_eq!(signal, Some(libc::SIGSEGV), "the system still sees the crash");
        let report = report(&text);
        assert_eq!((report.code, report.ending), (libc::SIGSEGV as u32, false));
        assert_eq!(report.library(), Some(this_program().as_str()));
        assert!(text.contains("\nsignal SIGSEGV\n") && text.contains("\nreading 0x8\n") && report.callers.len() > 3, "{text}");
        assert!(!text.contains('/'), "no folders: {text}");
        assert!(report.started.is_some_and(|started| Some(started) >= openvrx_drivers::this_process_start()), "after this one: {text}");
    }

    #[test]
    fn a_crash_in_a_library_names_it_and_its_caller() {
        let (signal, text) = match crash() {
            Ok(file) => {
                install(&file).unwrap();
                note_ending();
                // SAFETY: it isn't, on purpose: nothing is there.
                let length = unsafe { libc::strlen(std::hint::black_box(with_exposed_provenance(NOWHERE))) };
                panic!("it is {length} long");
            }
            Err(ended) => ended,
        };
        let report = report(&text);
        assert_eq!((signal, report.ending), (Some(libc::SIGSEGV), true));
        assert_eq!(report.library(), Some("libc.so.6"));
        assert!(report.callers[0].starts_with(&this_program()), "{text}");
    }

    #[test]
    fn a_jump_to_nowhere_names_who_jumped() {
        let (signal, text) = match crash() {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: it isn't, on purpose.
                let nothing: extern "C" fn() = unsafe { std::mem::transmute(std::hint::black_box(NOWHERE)) };
                nothing();
                panic!("nothing is there");
            }
            Err(ended) => ended,
        };
        assert_eq!(signal, Some(libc::SIGSEGV));
        assert!(text.contains("\nin 0x8\nrunning 0x8\ncalled by ") && report(&text).callers[0].starts_with(&this_program()), "{text}");
    }

    #[test]
    fn a_program_that_gives_up_leaves_a_report() {
        let (signal, text) = match crash() {
            Ok(file) => {
                install(&file).unwrap();
                std::process::abort();
            }
            Err(ended) => ended,
        };
        assert_eq!(signal, Some(libc::SIGABRT));
        let report = report(&text);
        assert_eq!((report.code, report.library()), (libc::SIGABRT as u32, Some("libc.so.6")));
        assert!(report.callers.iter().any(|caller| caller.starts_with(&this_program())), "{text}");
        assert!(!text.contains("reading"), "{text}");
    }

    #[test]
    fn a_thread_that_used_up_its_stack_leaves_a_report() {
        fn deeper(depth: u64) -> u64 {
            let room = std::hint::black_box([depth; 64]);
            if depth == u64::MAX { 0 } else { deeper(depth + 1) + room[3] }
        }
        let (signal, text) = match crash() {
            Ok(file) => {
                install(&file).unwrap();
                panic!("{}", std::thread::spawn(|| deeper(0)).join().unwrap());
            }
            Err(ended) => ended,
        };
        // Rust's own handler comes next, says what it was and gives up.
        assert_eq!(signal, Some(libc::SIGABRT));
        assert_eq!((report(&text).code, report(&text).library()), (libc::SIGSEGV as u32, Some(this_program().as_str())), "{text}");
    }

    /// Exit code of [`a_drivers_own`].
    const DRIVERS_CODE: i32 = 77;

    /// What a driver might put in place for its own crashes.
    extern "C" fn a_drivers_own(signal: c_int) {
        // The address that `read_nowhere` wanted can't be made readable, so
        // this ends the process as if it had been repaired.
        assert_eq!(signal, libc::SIGSEGV);
        std::process::exit(DRIVERS_CODE);
    }

    #[test]
    fn a_driver_that_repairs_what_happened_leaves_no_report() {
        match crash() {
            Ok(file) => {
                install(&file).unwrap();
                // SAFETY: the function has the right signature and stays.
                unsafe { libc::signal(libc::SIGSEGV, a_drivers_own as *const () as usize) };
                stay();
                read_nowhere();
            }
            Err(ended) => assert_eq!(ended, (None, String::new())),
        }
    }

    #[test]
    fn the_report_of_an_earlier_crash_is_kept() {
        match crash() {
            Ok(file) => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, "process 1\ncode 0xb\n").unwrap();
                install(&file).unwrap();
                assert_eq!(std::fs::metadata(&file).unwrap().len(), 0, "this run hasn't crashed");
                let kept = std::fs::read(file.with_extension("previous.txt")).unwrap();
                std::fs::write(&file, kept).unwrap();
            }
            Err((signal, text)) => assert_eq!((signal, report(&text).process), (None, 1)),
        }
    }

    #[test]
    fn the_kernels_list_is_read_letter_by_letter() {
        let list = "1000-2000 r--p 00000000 08:02 77      /usr/lib/driver_a b.so\n2000-3000 r-xp 00001000 08:02 77      /usr/lib/driver_a b.so\n\
                    3000-4000 rw-p 00000000 00:00 0 \n4000-5000 rw-p 00000000 00:00 0       [stack]\n5000-6000 r-xp 00000000 08:02 78 /x\n\
                    7000-8000 r-xp 00000000 00:00 0      [vdso]\n";
        let find = |address: usize| {
            let mut search = Search::new(address);
            list.bytes().any(|letter| search.take(letter)).then(|| (search.module.start, String::from_utf8_lossy(search.module.name()).into_owned()))
        };
        assert_eq!(find(0x2fff), Some((0x1000, "driver_a b.so".into())));
        assert_eq!(find(0x1000), Some((0x1000, "driver_a b.so".into())));
        assert_eq!(find(0x5000), Some((0x5000, "x".into())));
        assert_eq!(find(0x7010), Some((0x7000, "[vdso]".into())));
        for nowhere in [0, 0x3000, 0x4800, 0x6000, 0x8000] {
            assert_eq!(find(nowhere), None, "{nowhere:#x}");
        }
    }
}
