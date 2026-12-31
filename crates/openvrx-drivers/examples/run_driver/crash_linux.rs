//! Says where a driver crashed: the name of the library and the place in it
//! are what one needs to find out more, and Linux doesn't keep them by
//! default.

use std::ffi::{c_int, c_void, CStr};
use std::ptr::null_mut;

/// More callers than this are of no interest.
const MOST_CALLERS: usize = 40;

/// Print a report when this process crashes, before it ends.
pub fn report_crashes() {
    for signal in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT] {
        // SAFETY: zeros are valid for the structure, and the function has the
        // signature that goes with `SA_SIGINFO` and stays.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = report as *const () as usize;
            // The next signal of this kind ends the process as usual.
            action.sa_flags = libc::SA_SIGINFO | libc::SA_RESETHAND;
            libc::sigaction(signal, &action, null_mut());
        }
    }
}

/// The process is lost already, so it doesn't matter that printing isn't
/// meant to be done here.
unsafe extern "C" fn report(signal: c_int, information: *mut libc::siginfo_t, _context: *mut c_void) {
    eprintln!("\nCRASH: signal {signal}");
    if signal == libc::SIGSEGV || signal == libc::SIGBUS {
        eprintln!("  it tried to use {:#x}", (*information).si_addr() as usize);
    }
    let mut callers = [null_mut(); MOST_CALLERS];
    let count = libc::backtrace(callers.as_mut_ptr(), MOST_CALLERS as c_int);
    for caller in callers.iter().take(count.max(0) as usize) {
        eprintln!("  called from {}", place(*caller));
    }
    libc::raise(signal);
}

/// An address as a library's name and a place in it.
unsafe fn place(address: *const c_void) -> String {
    let mut found: libc::Dl_info = std::mem::zeroed();
    if libc::dladdr(address, &mut found) == 0 || found.dli_fname.is_null() {
        return format!("{:#x}", address as usize);
    }
    let name = CStr::from_ptr(found.dli_fname).to_string_lossy();
    format!("{}+{:#x}", name.rsplit('/').next().unwrap_or_default(), address as usize - found.dli_fbase as usize)
}
