//! One process at a time: the app and the runtime both change the same files.
//! And a mark that tells the runtime whether the app is open.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use linux::{lock, Mark};
#[cfg(windows)]
pub use windows::{lock, Mark};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_mark_is_seen_until_the_last_one_is_gone() {
        let name = format!("Local\\OpenVRX-compat-test-mark-{}", std::process::id());
        assert!(!Mark::is_set(&name));
        let (first, second) = (Mark::set(&name).unwrap(), Mark::set(&name).unwrap());
        assert!(Mark::is_set(&name));
        drop(first);
        assert!(Mark::is_set(&name));
        drop(second);
        // On Linux a program that another test starts just then has a copy of
        // the open file for a moment, until it is really running.
        let gone = (0..200).any(|_| !Mark::is_set(&name) || { std::thread::sleep(Duration::from_millis(10)); false });
        assert!(gone);
    }

    #[test]
    fn a_lock_is_held_by_one_at_a_time() {
        let name = format!("Local\\OpenVRX-compat-test-lock-{}", std::process::id());
        let held = lock(&name, Duration::ZERO).unwrap();
        // Windows lets the same thread have it twice.
        let other = |longest| std::thread::scope(|scope| scope.spawn(|| lock(&name, longest).map(drop).map_err(|e| e.kind())).join().unwrap());
        assert_eq!(other(Duration::from_millis(50)), Err(std::io::ErrorKind::TimedOut));
        drop(held);
        assert_eq!(other(Duration::from_secs(5)), Ok(()));
    }
}
