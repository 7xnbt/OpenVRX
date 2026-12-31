//! What a test game does when its process is asked to end.  It has no windows,
//! and nobody would know of them.

use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{BY_WINDOW, PART};

static ASKED_TO_END: AtomicBool = AtomicBool::new(false);

extern "C" fn asked_to_end(_signal: libc::c_int) {
    ASKED_TO_END.store(true, Ordering::Release);
}

/// What the user sees of a game: nothing here.
pub struct Desktop;

impl Desktop {
    pub fn new(_shown: bool) -> Self {
        // SAFETY: the function only sets a flag, which a signal may do at any
        // time.
        unsafe { libc::signal(libc::SIGTERM, asked_to_end as extern "C" fn(libc::c_int) as libc::sighandler_t) };
        Self
    }

    /// End, if it was asked to and listens to that.
    pub fn react(&self) {
        if ASKED_TO_END.load(Ordering::Acquire) && std::env::var(PART).unwrap_or_default().contains("window") {
            std::process::exit(BY_WINDOW);
        }
    }

    /// Nobody would see it.
    pub fn ask(&self) {}

    /// The same.
    pub fn replace(&self) {}
}

/// How a game ended: 1 when it was made to.
pub fn code_of(status: ExitStatus) -> i32 {
    if status.signal() == Some(libc::SIGKILL) {
        return 1;
    }
    status.code().unwrap()
}

/// A program that has nothing to do with VR.
pub fn waits_for_a_line() -> Command {
    Command::new("cat")
}
