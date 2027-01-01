//! With the monotonic clock and the scheduler of Linux.

use std::sync::{Condvar, Mutex, Once, PoisonError};
use std::time::Duration;

use openvrx_core::time::shared_now_ns;

use crate::renderer::backend;

/// Something that happened, for a thread that sleeps until it does.
#[derive(Default)]
pub struct Signal {
    happened: Mutex<bool>,
    news: Condvar,
}

impl Signal {
    /// A new one that hasn't happened.  Unlike on Windows, this can't fail.
    pub fn new() -> backend::Result<Self> {
        Ok(Self::default())
    }

    /// It happened.
    pub fn set(&self) {
        *self.happened.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.news.notify_one();
    }

    /// Sleep until it happens, or for at most this long.
    pub fn wait(&self, most: Option<Duration>) {
        let happened = self.happened.lock().unwrap_or_else(PoisonError::into_inner);
        let mut happened = match most {
            None => self.news.wait_while(happened, |happened| !*happened).unwrap_or_else(PoisonError::into_inner),
            Some(most) => self.news.wait_timeout_while(happened, most, |happened| !*happened).unwrap_or_else(PoisonError::into_inner).0,
        };
        *happened = false;
    }
}

/// Sleeps until a moment, to a fraction of a millisecond.
pub struct Sleeper;

impl Sleeper {
    /// It needs nothing.
    pub fn new() -> Self {
        Self
    }

    /// Sleep until `time_ns` on the shared clock, which is the one the system
    /// waits by here.
    pub fn until(&self, time_ns: u64) {
        let until = libc::timespec {
            tv_sec: libc::time_t::try_from(time_ns / 1_000_000_000).unwrap_or(libc::time_t::MAX),
            tv_nsec: (time_ns % 1_000_000_000) as libc::c_long,
        };
        while shared_now_ns() < time_ns {
            // SAFETY: the time outlives the call, and nobody asks for what is left
            // of it.
            let code = unsafe { libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME, &until, std::ptr::null_mut()) };
            // Something else than a signal that came in between: nothing it
            // could do better the next time.
            if code != 0 && code != libc::EINTR {
                return;
            }
        }
    }
}

/// How urgent the threads are among those that go before all usual ones, from 1
/// to 99.  Sound comes before the picture.
const URGENCY: libc::c_int = 10;
/// And if the system doesn't allow that: how much sooner than others, down to
/// -20.
const NICE: libc::c_int = -11;

/// Lets a thread go before others as long as it exists.
pub struct Precedence {
    /// It goes before all usual threads.
    first: bool,
}

fn worked(code: libc::c_int) -> std::io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// The user may have been allowed more than a program gets without asking.
fn allow_urgency() {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: plain calls with one structure that outlives them.  When they fail,
    // everything stays as it was.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_RTPRIO, &mut limit) == 0 && limit.rlim_cur < limit.rlim_max {
            limit.rlim_cur = limit.rlim_max;
            libc::setrlimit(libc::RLIMIT_RTPRIO, &limit);
        }
    }
}

impl Precedence {
    /// For the calling thread.  Most systems allow that only to some users; the
    /// log says so once.
    pub fn take() -> Self {
        static SAID: Once = Once::new();
        allow_urgency();
        let wanted = libc::sched_param { sched_priority: URGENCY };
        // SAFETY: plain calls for the current thread.  Threads that it starts, such
        // as those of a driver, don't inherit it.
        let first = unsafe {
            // The system may otherwise wake it up 50 microseconds late, so that it
            // has less to do.
            libc::prctl(libc::PR_SET_TIMERSLACK, 1 as libc::c_ulong);
            worked(libc::sched_setscheduler(0, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &wanted))
        };
        if let Err(refused) = &first {
            // SAFETY: as above; 0 is the calling thread here, not the process.
            if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) } != 0 {
                SAID.call_once(|| {
                    tracing::warn!(
                        "the compositor's threads can't go before others ({refused}); other programs may make the picture stutter. To allow it, \
                         give your user a limit \"rtprio\" of {URGENCY} or more in /etc/security/limits.conf and log in again"
                    );
                });
            }
        }
        Self { first: first.is_ok() }
    }
}

impl Drop for Precedence {
    fn drop(&mut self) {
        if self.first {
            let usual = libc::sched_param { sched_priority: 0 };
            // SAFETY: plain call for the current thread.  That usually ends right
            // after this, so nothing depends on the result.
            unsafe { libc::sched_setscheduler(0, libc::SCHED_OTHER, &usual) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheduler() -> libc::c_int {
        // SAFETY: plain call for the current thread.
        unsafe { libc::sched_getscheduler(0) }
    }

    /// Where it is allowed, as it is for root in WSL; elsewhere nothing happens.
    #[test]
    fn a_thread_goes_first_only_while_it_wants_to_and_leaves_that_to_nobody() {
        let urgent = libc::SCHED_RR | libc::SCHED_RESET_ON_FORK;
        std::thread::spawn(move || {
            let before = scheduler();
            let precedence = Precedence::take();
            assert_eq!(scheduler(), if precedence.first { urgent } else { before });
            assert_eq!(std::thread::spawn(scheduler).join().expect("it only looks"), before, "a thread it starts is a usual one");
            drop(precedence);
            assert_eq!(scheduler() & !libc::SCHED_RESET_ON_FORK, before);
        })
        .join()
        .expect("a thread of its own");
    }
}
