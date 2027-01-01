//! The thread that watches.

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use openvrx_core::hardware::{HardwareItem, HardwareReport};

use crate::drivers::{Drivers, KnownDriver};
use crate::pending::{Pace, Pending};
use crate::scan::Source;
use crate::state::{HardwareChange, How, State};
use crate::words::SYSTEM;
use crate::HardwareError;

/// What the watcher's thread is told.
#[derive(Debug)]
pub(crate) enum Message {
    /// Something was plugged in or out.
    Changed {
        /// A display, to be precise.
        displays: bool,
    },
    /// Look at everything now. Not needed when there was such a look since it was asked for.
    Look { asked: Instant },
    /// Go by these drivers from now on.
    Drivers(Vec<KnownDriver>),
    /// End the thread.
    Stop,
}

/// Wakes the watcher when something was plugged in or out.
#[derive(Debug, Clone)]
pub(crate) struct Nudge(Sender<Message>);

impl Nudge {
    /// `displays` says whether it was a display.
    pub fn changed(&self, displays: bool) {
        // An error means that the watcher is gone. Then nobody wants to know.
        let _ = self.0.send(Message::Changed { displays });
    }

    #[cfg(test)]
    pub fn for_tests() -> (Self, Receiver<Message>) {
        let (sender, receiver) = mpsc::channel();
        (Self(sender), receiver)
    }
}

/// Watches what is plugged in, for as long as it exists.
///
/// The work is done on a thread of its own. Windows wakes it when a USB device,
/// an input device or a monitor comes or goes; it waits until things have been
/// quiet for 300 ms, at most 2 s, and looks. Every 3 s, and every 30 s once
/// nothing has happened for a few minutes, it also checks for what Windows
/// doesn't report, such as the video cable of a headset that the graphics
/// driver hides. That check takes about 7 ms.
///
/// On Linux the kernel and udev wake it, and the check also finds out that the
/// user may use a device now that was closed before.
///
/// The parts of a headset and its display don't arrive all at once. One that
/// was just plugged in and isn't complete is reported when Windows reports
/// something more and that completes it, and at the latest after 3 s, as it is
/// then.
#[derive(Debug)]
pub struct HardwareWatcher {
    messages: Sender<Message>,
    report: Arc<Mutex<HardwareReport>>,
    thread: Option<JoinHandle<()>>,
}

impl HardwareWatcher {
    /// Look once, then keep watching.
    ///
    /// Returns after the first look, so that [`report`](Self::report) is
    /// complete right away. That takes about 10 ms, or 100 to 200 ms when a
    /// graphics driver has to be asked for a headset's display. But such a driver
    /// can be slow to answer (6 s were seen once), so don't call this where nobody
    /// may wait.
    ///
    /// `on_change` is called from the watcher's thread: once for the first
    /// look, possibly before this function has returned, then after each change
    /// of the report. While it runs, nothing else is noticed.
    ///
    /// Fails when the system can't list the devices or the thread doesn't start.
    pub fn start(drivers: Vec<KnownDriver>, on_change: impl Fn(&HardwareChange) + Send + Sync + 'static) -> Result<Self, HardwareError> {
        Self::start_with(crate::system::ThisPc::new, Pace::default(), drivers, on_change)
    }

    /// The newest report. Only copies what is known; nothing is looked up.
    pub fn report(&self) -> HardwareReport {
        lock(&self.report).clone()
    }

    /// Go by these drivers from now on. Returns at once. If this changes
    /// anything, `on_change` is called.
    ///
    /// A driver whose library (`bin/win64/driver_<name>.dll` in its folder, or
    /// `bin/linux64/driver_<name>.so`) doesn't exist counts as missing.
    pub fn set_drivers(&self, drivers: Vec<KnownDriver>) {
        self.tell(Message::Drivers(drivers));
    }

    /// Look again now, at the displays too. Returns at once. If anything has
    /// changed, `on_change` is called.
    pub fn rescan(&self) {
        self.tell(Message::Look { asked: Instant::now() });
    }

    fn tell(&self, message: Message) {
        if self.messages.send(message).is_err() {
            tracing::error!("the hardware isn't watched any more; restart OpenVRX");
        }
    }

    /// `make` makes the source on the watcher's thread.
    fn start_with<S: Source>(
        make: impl FnOnce(Nudge) -> S + Send + 'static,
        pace: Pace,
        drivers: Vec<KnownDriver>,
        on_change: impl Fn(&HardwareChange) + Send + Sync + 'static,
    ) -> Result<Self, HardwareError> {
        let (messages, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let report = Arc::new(Mutex::new(HardwareReport::default()));
        let nudge = Nudge(messages.clone());
        let shared = report.clone();
        let work = move || {
            // Reports of plug-ins start before the first look, so that nothing
            // is missed between the two.
            let source = make(nudge);
            let state = State::new(Drivers::new(drivers));
            let seen_all = Instant::now();
            let mut watch = Watch {
                source,
                state,
                pace,
                mark: 0,
                report: shared,
                on_change,
                failing: false,
                looked: seen_all,
                seen_all,
                waits_until: None,
            };
            // What isn't complete now has probably been like that for a while.
            let first = match watch.look(How { displays: true, patient: false }) {
                Ok(change) => change,
                // `start` is waiting for this, so it can't fail.
                Err(error) => return drop(ready.send(Err(HardwareError::Devices(error)))),
            };
            *lock(&watch.report) = watch.state.report().clone();
            // Let `start` go before calling `on_change`: that may need something
            // the caller of `start` holds. This can't fail either.
            drop(ready.send(Ok(())));
            let panicked = catch_unwind(AssertUnwindSafe(|| {
                watch.tell(first);
                watch.run(&inbox);
            }));
            if panicked.is_err() {
                tracing::error!("an internal error ended the watching of the hardware");
            }
        };
        let thread = thread::Builder::new().name("hardware".into()).spawn(work).map_err(HardwareError::Thread)?;
        match started.recv() {
            Ok(Ok(())) => Ok(Self { messages, report, thread: Some(thread) }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(HardwareError::Thread(io::Error::other("it ended during the first look"))),
        }
    }
}

impl Drop for HardwareWatcher {
    /// Stops watching. If a look is under way or `on_change` is running, this waits
    /// for it, so don't hold anything then that `on_change` waits for.
    fn drop(&mut self) {
        // An error means that the thread has ended already.
        let _ = self.messages.send(Message::Stop);
        let Some(thread) = self.thread.take() else { return };
        // `on_change` may be what drops this. The thread can't wait for itself;
        // it ends once `on_change` has returned.
        if thread.thread().id() != thread::current().id() {
            // A panic has been reported by the thread.
            let _ = thread.join();
        }
    }
}

fn lock(report: &Mutex<HardwareReport>) -> MutexGuard<'_, HardwareReport> {
    // A report is replaced as a whole, so there is no broken one to be afraid of.
    report.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the thread works with.
struct Watch<S, F> {
    source: S,
    state: State,
    pace: Pace,
    /// [`Source::devices_mark`] as of the last look.
    mark: u64,
    report: Arc<Mutex<HardwareReport>>,
    on_change: F,
    /// The last look didn't work.
    failing: bool,
    /// When the last look began.
    looked: Instant,
    /// When the last look at everything began, the displays too.
    seen_all: Instant,
    /// When the rest of a headset that isn't complete should have arrived.
    waits_until: Option<Instant>,
}

impl<S: Source, F: Fn(&HardwareChange)> Watch<S, F> {
    fn run(mut self, inbox: &Receiver<Message>) {
        let mut pending = Pending::new(self.pace);
        let mut checked = Instant::now();
        loop {
            let now = Instant::now();
            let due = pending.due().into_iter().chain(self.waits_until).min();
            let check = self.pace.next_check(self.looked, checked);
            if due.is_some_and(|due| due <= now) {
                self.look_again(pending.take());
            } else if due.is_none() && check <= now {
                if self.failing || self.source.devices_mark() != self.mark {
                    pending.report(now, false);
                }
                if self.state.displays_have_changed(&mut self.source) {
                    pending.report(now, true);
                }
                tracing::trace!(took = ?now.elapsed(), found = pending.due().is_some(), "checked for changes that {SYSTEM} doesn't report");
                checked = now;
            } else {
                match inbox.recv_timeout(due.unwrap_or(check) - now) {
                    Ok(Message::Changed { displays }) => pending.report(Instant::now(), displays),
                    Ok(Message::Look { asked }) if asked > self.seen_all => {
                        pending.take();
                        self.look_again(true);
                    }
                    Ok(Message::Look { .. }) => {}
                    Ok(Message::Drivers(drivers)) => {
                        let change = self.state.use_drivers(&mut self.source, Drivers::new(drivers));
                        self.tell(change);
                    }
                    Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }

    fn look(&mut self, how: How) -> io::Result<Option<HardwareChange>> {
        let start = Instant::now();
        self.looked = start;
        // The mark first: what changes during the look is then found by the next check.
        self.mark = self.source.devices_mark();
        let change = self.state.look(&mut self.source, how)?;
        if how.displays {
            self.seen_all = start;
        }
        let waiting = self.state.is_waiting();
        tracing::debug!(took = ?start.elapsed(), ?how, changed = change.is_some(), waiting, "looked at the hardware");
        Ok(change)
    }

    /// Look, at the displays too if `displays` is set, and tell what has changed.
    fn look_again(&mut self, displays: bool) {
        let waited_until = self.waits_until.take();
        let enough = waited_until.is_some_and(|until| until <= Instant::now());
        // After waiting in vain, and after a look that didn't work, the displays
        // can have changed without anybody saying so. While waiting, the display
        // can be what is missing, and nobody reports one that is hidden.
        let displays = displays || enough || self.failing || waited_until.is_some() && self.state.displays_have_changed(&mut self.source);
        match self.look(How { displays, patient: !enough }) {
            Ok(change) => {
                self.failing = false;
                if self.state.is_waiting() {
                    self.waits_until = waited_until.or_else(|| Some(Instant::now() + self.pace.arrival));
                }
                self.tell(change);
            }
            Err(error) => {
                if !self.failing {
                    tracing::warn!(%error, "{SYSTEM} can't list the devices; what is plugged in isn't known at the moment");
                }
                self.failing = true;
            }
        }
    }

    fn tell(&self, change: Option<HardwareChange>) {
        let Some(change) = change else { return };
        let before = std::mem::replace(&mut *lock(&self.report), change.report.clone());
        for item in &change.vanished {
            tracing::info!(key = %item.key, "{} was unplugged", item.name);
        }
        for item in &change.appeared {
            tracing::info!(key = %item.key, panel = ?item.panel, driver = ?item.driver, "{} is plugged in", item.name);
        }
        let is_different = |item: &&HardwareItem| before.items.iter().any(|old| old.key == item.key && old != *item);
        for item in change.report.items.iter().filter(is_different) {
            tracing::info!(key = %item.key, panel = ?item.panel, driver = ?item.driver, "{} has changed", item.name);
        }
        if catch_unwind(AssertUnwindSafe(|| (self.on_change)(&change))).is_err() {
            tracing::error!("the program's reaction to a change of the hardware panicked");
        }
    }
}

#[cfg(test)]
mod tests;
