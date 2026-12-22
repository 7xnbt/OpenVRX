//! A thread that makes the calls into a driver that shows pictures itself.
//!
//! A driver may take its time: some of its functions are made to wait for the
//! next refresh, and one that has got stuck never comes back.  So neither the
//! frame loop nor the workshop calls it.  They leave errands here, which are
//! run one after the other, because drivers aren't made for several callers
//! at once.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use openvrx_core::time::shared_now_ns;

use crate::renderer::wait::Precedence;

/// A driver that hasn't come back from a call for this long is stuck.
pub const STUCK_NS: u64 = 2_000_000_000;
/// Time the last errands get when the compositor is shut down.
const FAREWELL: Duration = Duration::from_millis(500);

type Errand = Box<dyn FnOnce() + Send>;

/// Where errands are left.
#[derive(Clone)]
pub struct Errands {
    queue: Sender<Errand>,
    /// When the errand that is being run was begun; 0 between two.
    busy_since: Arc<AtomicU64>,
}

impl Errands {
    /// Have something done.
    pub fn leave(&self, errand: impl FnOnce() + Send + 'static) {
        // The thread listens as long as there is one of these.
        let _ = self.queue.send(Box::new(errand));
    }

    fn is_stuck(&self) -> bool {
        match self.busy_since.load(Ordering::Acquire) {
            0 => false,
            since => shared_now_ns().saturating_sub(since) > STUCK_NS,
        }
    }
}

struct Runner {
    errands: Errands,
    /// Closed when the thread has ended.
    ended: Receiver<()>,
    /// Address of the driver's object it works for at the moment.
    driver: usize,
}

impl Runner {
    fn start(driver: usize) -> std::io::Result<Self> {
        let (queue, received) = channel::<Errand>();
        let (alive, ended) = sync_channel(0);
        let busy_since = Arc::new(AtomicU64::new(0));
        let busy = Arc::clone(&busy_since);
        std::thread::Builder::new().name("compositor-driver".into()).spawn(move || {
            let _alive: std::sync::mpsc::SyncSender<()> = alive;
            // These calls decide when a picture gets to the headset.
            let _precedence = Precedence::take();
            for errand in received {
                busy.store(shared_now_ns(), Ordering::Release);
                // A driver written in Rust can panic; the next errand is
                // none the worse for it.
                if catch_unwind(AssertUnwindSafe(errand)).is_err() {
                    tracing::error!("a call into the headset's driver failed");
                }
                busy.store(0, Ordering::Release);
            }
        })?;
        Ok(Self { errands: Errands { queue, busy_since }, ended, driver })
    }
}

/// Keeps the thread.  The same one is used for every output and every driver,
/// so that the last one's textures are given back before new ones are made,
/// unless it has got stuck.
#[derive(Default)]
pub struct Runners(Option<Runner>);

impl Runners {
    /// Where to leave errands for the driver whose object is at this
    /// address.  `None` while that driver is stuck.
    pub fn working_for(&mut self, driver: usize) -> std::io::Result<Option<Errands>> {
        if let Some(runner) = &mut self.0 {
            if !runner.errands.is_stuck() {
                runner.driver = driver;
                return Ok(Some(runner.errands.clone()));
            }
            if runner.driver == driver {
                return Ok(None);
            }
            // That thread is lost with the other driver.
        }
        let runner = Runner::start(driver)?;
        let errands = runner.errands.clone();
        self.0 = Some(runner);
        Ok(Some(errands))
    }
}

impl Drop for Runners {
    fn drop(&mut self) {
        if let Some(Runner { errands, ended, .. }) = self.0.take() {
            drop(errands);
            // Either the thread has ended, or it is stuck in the driver and
            // nobody can help it.
            let _ = ended.recv_timeout(FAREWELL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn errands_are_run_in_their_order_and_finished_at_the_end() {
        let (sender, results) = channel();
        let mut runners = Runners::default();
        for i in 0..100 {
            let sender = sender.clone();
            let errands = runners.working_for(1 + i % 2).expect("a thread").expect("nobody is stuck");
            errands.leave(move || {
                assert_ne!(i, 50, "one that fails");
                // The receiver waits for all of them.
                let _ = sender.send(i);
            });
        }
        drop(sender);
        drop(runners);
        let expected: Vec<usize> = (0..100).filter(|i| *i != 50).collect();
        assert_eq!(results.try_iter().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_stuck_driver_holds_nobody_up_but_itself() {
        let mut runners = Runners::default();
        let (release, stuck) = channel::<()>();
        let errands = runners.working_for(1).expect("a thread").expect("nobody is stuck yet");
        errands.leave(move || {
            // Until the test ends.
            let _ = stuck.recv();
        });
        let start = Instant::now();
        while runners.working_for(1).expect("a thread").is_some() {
            assert!(start.elapsed() < Duration::from_secs(5), "never found out");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(start.elapsed() > Duration::from_millis(1800), "a moment's silence is no reason to give up");
        let (done, answer) = channel();
        let other = runners.working_for(2).expect("a thread").expect("another driver gets another thread");
        other.leave(move || done.send(()).expect("the test waits for it"));
        answer.recv_timeout(Duration::from_secs(5)).expect("the other driver is called");
        drop(release);
    }
}
