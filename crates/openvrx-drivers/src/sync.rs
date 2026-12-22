//! Locks, and the gate other threads pass to get into a driver.
//!
//! Nothing in this crate may hold a lock while a driver's code runs: drivers
//! call back from inside their functions and from threads of their own.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

/// Lock a mutex.  A panic elsewhere leaves nothing half done in the data
/// kept here, so a poisoned lock is as good as any.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lock for reading; see [`lock`].
pub(crate) fn read<T: ?Sized>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

/// Lock for writing; see [`lock`].
pub(crate) fn write<T: ?Sized>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

/// Counts the threads inside a driver's code, and keeps new ones out once
/// the driver is about to be stopped.
///
/// The compositor calls a driver's display from threads of its own.  A
/// library must not be unloaded while one of them is in it.
#[derive(Debug, Default)]
pub(crate) struct Gate {
    closed: AtomicBool,
    inside: AtomicUsize,
}

/// Leave to be inside, until it's dropped.
#[derive(Debug)]
pub(crate) struct Pass<'a>(&'a Gate);

impl Gate {
    /// Go in.  `None` once the gate is closed.
    pub fn enter(&self) -> Option<Pass<'_>> {
        // Whoever comes after the end shouldn't look as if they were inside.
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        // Counted before looking again, so that `close` sees everybody who
        // got in.
        self.inside.fetch_add(1, Ordering::SeqCst);
        let pass = Pass(self);
        (!self.closed.load(Ordering::SeqCst)).then_some(pass)
    }

    /// Let nobody in any more and wait for those inside, at most
    /// `patience`.  Returns whether everybody has left.
    pub fn close(&self, patience: Duration) -> bool {
        self.closed.store(true, Ordering::SeqCst);
        let start = Instant::now();
        while self.inside.load(Ordering::SeqCst) > 0 {
            if start.elapsed() > patience {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.0.inside.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_closed_gate_lets_nobody_in() {
        let gate = Gate::default();
        drop(gate.enter().unwrap());
        assert!(gate.close(Duration::ZERO));
        assert!(gate.enter().is_none());
        assert!(gate.close(Duration::ZERO), "a refused visitor isn't inside");
    }

    #[test]
    fn closing_waits_for_those_inside() {
        let gate = Arc::new(Gate::default());
        let pass = gate.enter().unwrap();
        assert!(!gate.close(Duration::from_millis(5)));
        let closing = {
            let gate = Arc::clone(&gate);
            std::thread::spawn(move || gate.close(Duration::from_secs(10)))
        };
        std::thread::sleep(Duration::from_millis(20));
        drop(pass);
        assert!(closing.join().unwrap());
    }
}
