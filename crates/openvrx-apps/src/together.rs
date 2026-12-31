//! Looking at many files at once.
//!
//! Most of a search is waiting: for the disk, and for the virus scanner,
//! which looks at every program that is opened for the first time.  Several
//! threads wait for several files in the same time.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::system::StandBack;

/// Threads that work at once.  Few, because a search also runs while the
/// user is in VR.
const AT_ONCE: usize = 4;

/// `work` for each of `things`, some at the same time.  The results are in
/// the order of the things.
pub(crate) fn each<T: Sync, R: Send>(things: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let some = || {
        // A new thread doesn't take over the priority of the one that made it.
        let _others_first = StandBack::now();
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(thing) = things.get(index) else { return done };
            done.push((index, work(thing)));
        }
    };
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..AT_ONCE.min(things.len()))
            // Without another thread this one does it all.
            .filter_map(|_| std::thread::Builder::new().name("search".into()).spawn_scoped(scope, some).ok())
            .collect();
        let mut results = some();
        for other in others {
            results.extend(other.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        }
        results
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    #[test]
    fn everything_is_done_once_and_stays_in_order() {
        for count in [0, 1, 3, 100] {
            let things: Vec<usize> = (0..count).collect();
            assert_eq!(each(&things, |thing| thing * 2), things.iter().map(|thing| thing * 2).collect::<Vec<_>>());
        }
    }

    #[test]
    fn several_are_worked_on_at_the_same_time() {
        // Nobody gets past it alone.
        let together = Barrier::new(2);
        each(&[(); 4], |()| {
            together.wait();
        });
    }

    #[cfg(windows)]
    #[test]
    fn a_search_lets_tracking_go_first_and_leaves_its_thread_as_it_was() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL};
        // SAFETY: a plain call for the current thread.
        let priority = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let together = Barrier::new(2);
        let during = each(&[(); 4], |()| {
            together.wait();
            priority()
        });
        assert_eq!(during, [THREAD_PRIORITY_LOWEST; 4]);
        assert_eq!(priority(), THREAD_PRIORITY_NORMAL);
    }
}
