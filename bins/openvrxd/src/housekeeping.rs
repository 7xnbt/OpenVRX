//! The thread that does what has to be done regularly: notice devices that
//! went silent, keep the shared memory alive, decide which program the user
//! sees, and watch the boundary.
//!
//! Nothing that shows on the display waits for it.  Poses and buttons are
//! published where they arrive, and the compositor has threads of its own.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_core::device::DeviceClass;
use openvrx_core::events::RuntimeEvent;
use openvrx_core::runtime::{Runtime, HOUSEKEEPING_INTERVAL};
use openvrx_room_setup::{BoundaryMonitor, RoomSetup};
use openvrx_sessions::SessionManager;
use tokio::sync::watch;

use crate::timing::LoopTiming;

/// The boundary is checked every so many rounds (50 times a second).
const BOUNDARY_ROUNDS: u64 = 5;
/// Break after a round that took too long, so that others get a turn.
const SHORTEST_BREAK: Duration = Duration::from_micros(500);
/// Rounds that may fail one after the other before the runtime gives up.
const FAILURES: u32 = 250;

/// The running thread.  It ends when this is dropped.
pub struct Housekeeping {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Housekeeping {
    /// Start it.  `give_up` is called when it can't go on.
    pub fn start(
        runtime: Arc<Runtime>,
        sessions: Arc<SessionManager>,
        room: watch::Receiver<RoomSetup>,
        timing: Arc<LoopTiming>,
        give_up: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("housekeeping".into()).spawn(move || {
            let mut boundary = Boundary::new(room);
            let mut failures = 0;
            let mut next = Instant::now();
            for round in 0u64.. {
                if stopped.load(Ordering::Acquire) {
                    return;
                }
                let began = Instant::now();
                let done = catch_unwind(AssertUnwindSafe(|| {
                    runtime.housekeeping_tick();
                    sessions.tick();
                    if round % BOUNDARY_ROUNDS == 0 {
                        boundary.check(&runtime);
                    }
                }));
                // The panic itself is in the log already.
                failures = if done.is_ok() { 0 } else { failures + 1 };
                if failures == FAILURES {
                    tracing::error!("housekeeping fails every time; the runtime ends");
                    return give_up();
                }
                timing.record(began, began.elapsed());
                next += HOUSEKEEPING_INTERVAL;
                let now = Instant::now();
                if next < now + SHORTEST_BREAK {
                    // Rounds that come late aren't made up for.
                    next = now + SHORTEST_BREAK;
                }
                std::thread::sleep(next - now);
            }
        })?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for Housekeeping {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // It catches panics, so there is nothing to learn from this one.
            let _ = thread.join();
        }
    }
}

/// Reports devices that come close to the edge of the play area.
struct Boundary {
    monitor: BoundaryMonitor,
    room: watch::Receiver<RoomSetup>,
}

impl Boundary {
    fn new(mut room: watch::Receiver<RoomSetup>) -> Self {
        let monitor = BoundaryMonitor::new(room.borrow_and_update().clone());
        Self { monitor, room }
    }

    fn check(&mut self, runtime: &Runtime) {
        if self.room.has_changed().unwrap_or(false) {
            self.monitor.set_setup(self.room.borrow_and_update().clone());
        }
        for entry in runtime.registry().all() {
            let moves = matches!(entry.descriptor().class, DeviceClass::HeadMountedDisplay | DeviceClass::Controller | DeviceClass::GenericTracker);
            if !moves || !entry.connected() {
                continue;
            }
            if let Some(distance) = self.monitor.evaluate(entry.id(), &entry.pose()) {
                runtime.events().publish(RuntimeEvent::BoundaryCrossed { device: entry.id(), distance });
            }
        }
    }
}
