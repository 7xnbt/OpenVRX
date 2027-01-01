//! Waking up at the right moment, and being woken.

#[cfg_attr(windows, path = "wait/windows.rs")]
#[cfg_attr(target_os = "linux", path = "wait/linux.rs")]
mod system;

pub use system::{Precedence, Signal, Sleeper};

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::time::shared_now_ns;
    use std::sync::Arc;
    use std::time::Duration;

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
