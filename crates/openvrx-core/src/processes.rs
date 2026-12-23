//! Notices cheaply that programs were started or have ended.
//!
//! Listing the processes with their names takes Windows some 15 ms on a PC
//! with 300 of them.  Whoever waits for a program looks every few seconds,
//! also while a game needs that time.  Their numbers alone take less than a
//! tenth of a millisecond, and tell whether the list is worth another look.

use std::time::{Duration, Instant};

/// A number can be given out again between two looks, and then nothing seems
/// to have changed.  So the list is worth a look after this long in any case.
const LONGEST: Duration = Duration::from_secs(60);

/// Remembers which processes there were.
#[derive(Debug, Default)]
pub struct ProcessWatch {
    seen: Vec<u32>,
    told: Option<Instant>,
}

impl ProcessWatch {
    /// Whether processes were started or have ended since the last call.
    /// Also true the first time, once a minute, and when Windows doesn't say.
    pub fn changed(&mut self) -> bool {
        self.changed_from(ids(), Instant::now())
    }

    fn changed_from(&mut self, now_there: Option<Vec<u32>>, now: Instant) -> bool {
        let mut there = now_there.unwrap_or_default();
        there.sort_unstable();
        let same = !there.is_empty() && there == self.seen;
        self.seen = there;
        if same && self.told.is_some_and(|told| now.duration_since(told) < LONGEST) {
            return false;
        }
        self.told = Some(now);
        true
    }
}

/// The numbers of all processes, or `None` when Windows doesn't give them.
#[cfg(windows)]
fn ids() -> Option<Vec<u32>> {
    #[link(name = "kernel32")]
    extern "system" {
        fn K32EnumProcesses(ids: *mut u32, bytes: u32, needed: *mut u32) -> i32;
    }

    let mut ids = vec![0u32; 1024];
    loop {
        let bytes = u32::try_from(ids.len() * size_of::<u32>()).ok()?;
        let mut used = 0;
        // SAFETY: the array has `bytes` bytes, and both outlive the call.
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut used) } == 0 {
            return None;
        }
        if used < bytes {
            ids.truncate(used as usize / size_of::<u32>());
            return Some(ids);
        }
        // There may be more than had room.
        ids.resize(ids.len() * 2, 0);
    }
}

#[cfg(not(windows))]
fn ids() -> Option<Vec<u32>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_change_is_worth_a_look() {
        let mut watch = ProcessWatch::default();
        let start = Instant::now();
        let mut look = |ids: Option<&[u32]>, after: u64| watch.changed_from(ids.map(<[u32]>::to_vec), start + Duration::from_secs(after));
        assert!(look(Some(&[4, 8]), 0), "nobody has looked yet");
        assert!(!look(Some(&[8, 4]), 2));
        assert!(look(Some(&[4, 8, 12]), 4), "one was started");
        assert!(look(Some(&[4, 12]), 6), "one has ended");
        assert!(!look(Some(&[4, 12]), 60));
        assert!(look(Some(&[4, 12]), 66), "a number may have been given out again");
        assert!(look(None, 68) && look(None, 70), "nobody knows");
        assert!(look(Some(&[4, 12]), 72));
    }

    #[cfg(windows)]
    #[test]
    fn this_process_is_among_them() {
        assert!(ids().unwrap().contains(&std::process::id()));
    }
}
