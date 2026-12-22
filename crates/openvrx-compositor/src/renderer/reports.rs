//! What the compositor tells others: its status, how programs are doing, and
//! when every refresh was.
//!
//! The frame loop never waits for a reader.  What it can't hand over because
//! somebody is just reading goes along at the next refresh.

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::JoinHandle;
use std::time::Duration;

use openvrx_ipc::status::{CompositorStatus, RefreshTiming};

use crate::api::{CompositorEvent, CompositorServices, SessionActivity};

/// Refreshes that are remembered: about 20 seconds.
const REMEMBERED: usize = 2048;

/// What anybody may read.
#[derive(Default)]
pub struct Reports {
    /// What the compositor is doing.
    pub status: CompositorStatus,
    /// How every session is doing.
    pub activities: HashMap<u32, SessionActivity>,
    timings: VecDeque<RefreshTiming>,
}

impl Reports {
    /// Add the report of a refresh.
    pub fn add(&mut self, timing: RefreshTiming) {
        if self.timings.len() == REMEMBERED {
            self.timings.pop_front();
        }
        self.timings.push_back(timing);
    }

    /// Refreshes from number `since` on, and the number to ask for next.
    pub fn since(&self, since: u64) -> (Vec<RefreshTiming>, u64) {
        let found: Vec<_> = self.timings.iter().filter(|t| t.seq >= since).copied().collect();
        let next = self.timings.back().map_or(since, |last| since.max(last.seq + 1));
        (found, next)
    }
}

/// Reports of refreshes that aren't complete yet, because the time the
/// graphics card needed comes in some refreshes later.
#[derive(Default)]
pub struct Journal {
    /// Each with the work whose time is missing, 0 for none.
    entries: VecDeque<(u64, RefreshTiming)>,
    seq: u64,
}

impl Journal {
    /// Write down a refresh, and the number of the work the card does for
    /// it.
    pub fn write(&mut self, work: Option<u64>, timing: RefreshTiming) {
        self.seq += 1;
        if self.entries.len() == REMEMBERED {
            self.entries.pop_front();
        }
        self.entries.push_back((work.unwrap_or(0), RefreshTiming { seq: self.seq, ..timing }));
    }

    /// The card needed this long for a work, if that could be measured.
    pub fn measured(&mut self, work: u64, took: Option<Duration>) {
        for (waiting, timing) in &mut self.entries {
            // Measurements come in their order, so for anything older there
            // won't be one.
            if *waiting != 0 && *waiting <= work {
                if *waiting == work {
                    timing.compositor_gpu_ms = took.map_or(0.0, |t| t.as_secs_f32() * 1000.0);
                }
                *waiting = 0;
            }
        }
    }

    /// Nothing that is missing will come any more.
    pub fn give_up(&mut self) {
        self.measured(u64::MAX, None);
    }

    /// Hand over what is complete.
    pub fn deliver(&mut self, reports: &mut Reports) {
        while let Some((0, timing)) = self.entries.front() {
            reports.add(*timing);
            self.entries.pop_front();
        }
    }
}

/// Lock a mutex whose data stays usable when a thread panicked with it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lock it only if nobody else has.
pub fn try_lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// Something to say that isn't said in the frame loop itself: writing to a
/// full disk or calling somebody who is busy takes as long as it takes.
pub enum Note {
    /// For the session manager.
    Event(CompositorEvent),
    /// For the log: something is wrong.
    Warning(String),
    /// For the log: how the last while went.
    Summary(String),
    /// Something nobody needs any more.  Freeing the textures of a program
    /// can take longer than the loop has time.
    Trash(Box<dyn Any + Send>),
}

/// Passes notes on from a thread of its own.
pub struct Notes {
    sender: Sender<Note>,
    thread: JoinHandle<()>,
}

impl Notes {
    /// Start passing them on.
    pub fn start(services: &CompositorServices) -> std::io::Result<Self> {
        let (sender, receiver): (_, Receiver<Note>) = channel();
        let events = services.events.clone();
        let thread = std::thread::Builder::new().name("compositor-notes".into()).spawn(move || {
            for note in receiver {
                match note {
                    Note::Event(event) => events(event),
                    Note::Warning(text) => tracing::warn!("{text}"),
                    Note::Summary(text) => tracing::info!("{text}"),
                    Note::Trash(things) => drop(things),
                }
            }
        })?;
        Ok(Self { sender, thread })
    }

    /// Where to put them.  The thread ends when the last of these is gone.
    pub fn sender(&self) -> Sender<Note> {
        self.sender.clone()
    }

    /// Pass on what is left, then stop.  All other senders have to be gone.
    pub fn finish(self) {
        drop(self.sender);
        if self.thread.join().is_err() {
            tracing::error!("the thread that passes on the compositor's notes has failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_is_reported_when_its_gpu_time_is_known() {
        let (mut journal, mut reports) = (Journal::default(), Reports::default());
        for work in [Some(1), None, Some(2), Some(3)] {
            journal.write(work, RefreshTiming::default());
        }
        journal.deliver(&mut reports);
        assert!(reports.since(0).0.is_empty(), "the order is kept");
        // The first one was never measured.
        journal.measured(2, Some(Duration::from_millis(2)));
        journal.deliver(&mut reports);
        let times: Vec<_> = reports.since(0).0.iter().map(|t| (t.seq, t.compositor_gpu_ms)).collect();
        assert_eq!(times, [(1, 0.0), (2, 0.0), (3, 2.0)]);
        journal.give_up();
        journal.deliver(&mut reports);
        assert_eq!(reports.since(4).0.len(), 1);
    }

    #[test]
    fn readers_get_every_refresh_once() {
        let mut reports = Reports::default();
        assert_eq!(reports.since(0), (Vec::new(), 0));
        for seq in 1..=3000 {
            reports.add(RefreshTiming { seq, ..Default::default() });
        }
        let (all, next) = reports.since(0);
        assert_eq!((all.len(), all[0].seq, next), (REMEMBERED, 3001 - REMEMBERED as u64, 3001));
        assert_eq!(reports.since(next), (Vec::new(), 3001));
        assert_eq!(reports.since(2999).0.len(), 2);
    }
}
