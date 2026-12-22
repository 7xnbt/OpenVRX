//! Waking up at the right moment, and being woken.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use openvrx_core::time::shared_now_ns;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, CreateWaitableTimerExW, GetCurrentThread, SetEvent,
    SetThreadPriority, SetWaitableTimer, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, THREAD_PRIORITY_TIME_CRITICAL,
    TIMER_ALL_ACCESS,
};

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: the callers pass handles that were just created and that
    // nobody else closes.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// Something that happened, for a thread that sleeps until it does.
pub struct Signal(OwnedHandle);

impl Signal {
    /// A new one that hasn't happened.
    pub fn new() -> windows::core::Result<Self> {
        // SAFETY: plain call; the result is checked.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map(|h| Self(owned(h)))
    }

    /// The event, for functions of Windows that set it.  Valid as long as
    /// `self` exists.
    pub fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    /// It happened.
    pub fn set(&self) {
        // SAFETY: the handle is an event as long as `self` exists.  Setting
        // one can't fail then.
        let _ = unsafe { SetEvent(self.handle()) };
    }

    /// Sleep until it happens, or for at most this long.
    pub fn wait(&self, most: Option<Duration>) {
        let most = most.map_or(INFINITE, |d| d.as_millis().min(u128::from(INFINITE - 1)) as u32);
        // SAFETY: as above.  However the wait ends, the caller looks at what
        // there is to do.
        unsafe { WaitForSingleObject(self.handle(), most) };
    }
}

/// Sleeps until a moment, to a fraction of a millisecond.
///
/// `Sleep` and the waits with a timeout wake up with the next tick of the
/// system's clock, which can be 15 ms away.  This uses the timers Windows
/// made for such purposes and leaves the system's clock alone.
pub struct Sleeper {
    /// `None` on a Windows that doesn't have them (before version 1803).
    timer: Option<OwnedHandle>,
}

impl Sleeper {
    /// Get a timer.
    pub fn new() -> Self {
        // SAFETY: plain call; the result is checked.
        let timer = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) };
        match timer {
            Ok(handle) => Self { timer: Some(owned(handle)) },
            Err(e) => {
                tracing::warn!("this Windows has no precise timers ({e}); the picture may stutter");
                Self { timer: None }
            }
        }
    }

    /// Sleep until `time_ns` on the shared clock.
    pub fn until(&self, time_ns: u64) {
        let left = time_ns.saturating_sub(shared_now_ns());
        if left == 0 {
            return;
        }
        let Some(timer) = &self.timer else {
            std::thread::sleep(Duration::from_nanos(left));
            return;
        };
        let timer = HANDLE(timer.as_raw_handle());
        // A negative time counts from now, in units of 100 ns.
        let due = -((left / 100).max(1) as i64);
        // SAFETY: the timer lives as long as `self`.
        let set = unsafe { SetWaitableTimer(timer, &due, 0, None, None, false) };
        if set.is_ok() {
            // SAFETY: as above.
            unsafe { WaitForSingleObject(timer, INFINITE) };
        } else {
            std::thread::sleep(Duration::from_nanos(left));
        }
    }
}

/// Lets a thread go before others as long as it exists.
pub struct Precedence {
    task: Option<HANDLE>,
}

impl Precedence {
    /// For the calling thread.  Windows has a service for threads that work
    /// against a clock; without it, the thread only gets a high priority.
    pub fn take() -> Self {
        let mut index = 0;
        // SAFETY: plain calls for the current thread.
        let task = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index) };
        if let Err(e) = &task {
            tracing::debug!("the multimedia class scheduler isn't available ({e})");
            // SAFETY: as above.
            if let Err(e) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } {
                tracing::warn!("the compositor can't raise its priority ({e}); other programs may make the picture stutter");
            }
        }
        Self { task: task.ok() }
    }
}

impl Drop for Precedence {
    fn drop(&mut self) {
        if let Some(task) = self.task {
            // SAFETY: the handle came from the call in `take`, on this
            // thread.  The thread ends right after this, so nothing depends
            // on the result.
            let _ = unsafe { AvRevertMmThreadCharacteristics(task) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_wakes_up_in_time_and_not_before() {
        let sleeper = Sleeper::new();
        // Other programs may keep every core busy for a while, so one quiet
        // round is enough.  Windows' ordinary timer, with its 15 milliseconds,
        // would never have one.
        let usual = (0..20).map(|_| {
            let mut late: Vec<u64> = (0..21)
                .map(|_| {
                    let wanted = shared_now_ns() + 2_000_000;
                    sleeper.until(wanted);
                    let now = shared_now_ns();
                    assert!(now + 50_000 >= wanted, "{} ns too early", wanted - now);
                    now.saturating_sub(wanted)
                })
                .collect();
            late.sort_unstable();
            eprintln!("woke up {} us late at best, {} in the middle, {} at worst", late[0] / 1000, late[10] / 1000, late[20] / 1000);
            late[10]
        });
        assert!({ usual }.any(|late| late < 1_000_000), "usually within a millisecond");
        // A moment in the past is now.
        sleeper.until(1);
    }

    #[test]
    fn a_signal_wakes_up_once_also_when_it_came_before() {
        let signal = Arc::new(Signal::new().expect("an event"));
        let other = Arc::clone(&signal);
        let start = std::time::Instant::now();
        std::thread::spawn(move || other.set()).join().expect("the thread works");
        signal.wait(Some(Duration::from_secs(10)));
        assert!(start.elapsed() < Duration::from_secs(5));
        // It is used up by that.
        let start = std::time::Instant::now();
        signal.wait(Some(Duration::from_millis(50)));
        assert!(start.elapsed() >= Duration::from_millis(30));
    }
}
