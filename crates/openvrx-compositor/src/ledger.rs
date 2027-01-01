//! What a compositor and a program owe each other: tickets, frames and images.
//!
//! This is the same whether a frame is drawn or only counted, so the real
//! compositor and the stand-in for tests ([`crate::headless`]) share it.
//!
//! A program can write to its block whenever and whatever it wants.  Every
//! number from there is checked here, nothing here waits for it, and what the
//! compositor itself has written there is never read back.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use openvrx_core::time::shared_now_ns;
use openvrx_ipc::session::{AppKind, AppLimits};
use openvrx_ipc::shared::{FrameStats, FrameSubmission, FrameTicket, SessionState};

use crate::api::SessionSetup;
use crate::gpu::{FenceState, SharedFence};
use crate::timing::frame_period_ns;

/// More frames than a program can submit between two refreshes.  A jump
/// beyond that is a made-up number.
const MOST_NEW_FRAMES: u64 = 1 << 20;

/// What a session is owed and owes.
pub(crate) struct Ledger {
    /// The program, and where to talk to it.
    pub setup: SessionSetup,
    /// The fence its GPU work signals.
    pub fence: SharedFence,
    /// What it may do.
    pub limits: AppLimits,
    /// What became of its frames.
    pub stats: FrameStats,
    /// Changes of its overlays' pictures.
    pub updates: OverlayUpdates,
    /// Frames that were taken over, each with the last refresh that read an
    /// older one.
    latching: VecDeque<(u64, u64)>,
    ticket: FrameTicket,
    /// The refresh the last ticket was issued at.
    ticket_vsync_ns: u64,
    lost: bool,
}

impl Ledger {
    /// Open the books of a new session.
    pub fn new(setup: SessionSetup, fence: SharedFence) -> Self {
        // A fence of Windows notices by itself when its program ends.
        #[cfg(target_os = "linux")]
        let fence = {
            let mut fence = fence;
            fence.watch(setup.pid);
            fence
        };
        Self {
            limits: setup.limits,
            setup,
            fence,
            stats: FrameStats::default(),
            updates: OverlayUpdates::default(),
            latching: VecDeque::with_capacity(8),
            ticket: FrameTicket::default(),
            ticket_vsync_ns: 0,
            lost: false,
        }
    }

    /// The program died; only the first call after that says so.
    pub fn died(&mut self) -> bool {
        !self.lost && {
            self.lost = self.fence.state(0) == FenceState::Lost;
            self.lost
        }
    }

    /// The program has died, or the session was given up.
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// The session can't go on: nothing is taken from it any more.
    #[cfg(feature = "renderer")]
    pub fn give_up(&mut self) {
        self.lost = true;
    }

    /// The newest finished frame that `is_due`, if it is newer than the last
    /// one.
    pub fn newest_frame(&self, is_due: impl Fn(&FrameSubmission) -> bool) -> Option<FrameSubmission> {
        let block = &self.setup.block;
        let shown = self.stats.shown;
        let plausible = |number: u64| number > shown && number - shown <= MOST_NEW_FRAMES;
        if !plausible(block.submitted.load(Ordering::Acquire)) {
            return None;
        }
        // The program may have changed the number in the meantime.
        block.newest_ready(shown, |s| is_due(s) && self.fence.state(s.fence_value) == FenceState::Reached).filter(|s| plausible(s.number))
    }

    /// A frame was taken over.  It lights up at `lights_up_ns`; its
    /// predecessors were last read at refresh `read_until`.
    pub fn took_over(&mut self, number: u64, lights_up_ns: u64, read_until: u64) {
        self.stats.fresh += 1;
        self.stats.dropped += number.saturating_sub(self.stats.shown + 1);
        self.stats.shown = number;
        self.stats.shown_ns = lights_up_ns;
        if self.latching.len() == 8 {
            // The later ones cover it.
            self.latching.pop_front();
        }
        self.latching.push_back((number, read_until));
    }

    /// There was no new frame, so the last one was shown again.
    pub fn repeated(&mut self) {
        self.stats.reprojected += 1;
    }

    /// Tell the program what became of its frames.
    pub fn publish_stats(&self) {
        self.setup.block.stats.store_alone(self.stats);
    }

    /// The GPU has finished all work up to refresh `done`: let go of the
    /// images nothing reads any more.
    pub fn let_go(&mut self, done: u64) {
        let block = &self.setup.block;
        let mut changed = false;
        let mut latched = None;
        while let Some((number, read_until)) = self.latching.front().copied() {
            if read_until > done {
                break;
            }
            latched = Some(number);
            self.latching.pop_front();
        }
        if let Some(number) = latched {
            block.latched.store(number, Ordering::Release);
            changed = true;
        }
        if let Some(update) = self.updates.finished(done) {
            block.overlays_latched.store(update, Ordering::Release);
            changed = true;
        }
        if changed {
            self.setup.image_event.set();
        }
    }

    /// What the program may do at the moment.
    pub fn state(&self) -> SessionState {
        SessionState::from_raw(self.setup.block.state.load(Ordering::Acquire))
    }

    /// Whether anybody would see what the program draws now.  `scene` is the
    /// scene application being shown, if frames are shown at all.
    pub fn is_seen(&self, presenting: bool, scene: Option<u32>) -> bool {
        presenting && self.state() >= SessionState::Visible && (self.setup.kind != AppKind::Scene || scene == Some(self.setup.id))
    }

    /// The program has begun the frame of the last ticket, so it can have
    /// another one.
    pub fn ticket_is_used(&self) -> bool {
        self.setup.block.begun.load(Ordering::Acquire) >= self.ticket.index
    }

    /// The program has read the last ticket, so changing it is of no use any
    /// more.
    #[cfg(feature = "renderer")]
    pub fn ticket_is_taken(&self) -> bool {
        self.setup.block.taken.load(Ordering::Acquire) == self.ticket.index as u32 || self.ticket_is_used()
    }

    /// Whether it is time for another ticket at the refresh `vsync_ns`.
    pub fn ticket_is_due(&self, vsync_ns: u64, refresh_ns: u64) -> bool {
        self.ticket_is_used() && self.is_time(vsync_ns, refresh_ns)
    }

    /// The same, whether or not the program has begun the last one.
    pub fn is_time(&self, vsync_ns: u64, refresh_ns: u64) -> bool {
        let since = vsync_ns.saturating_sub(self.ticket_vsync_ns);
        since + refresh_ns / 2 >= self.period_ns(refresh_ns)
    }

    /// Time between two of its frames.
    pub fn period_ns(&self, refresh_ns: u64) -> u64 {
        let period_ns = frame_period_ns(refresh_ns, self.limits.frame_rate_cap);
        // Motion smoothing makes every second picture of a world.  Overlays and
        // the dashboard have to draw all of theirs.
        if self.setup.kind == AppKind::Scene && self.limits.motion_smoothing && self.limits.smoothing_half_rate {
            period_ns.max(2 * refresh_ns)
        } else {
            period_ns
        }
    }

    /// The last ticket.
    #[cfg(any(test, feature = "renderer"))]
    pub fn ticket(&self) -> &FrameTicket {
        &self.ticket
    }

    /// Let the program draw a frame that lights up at `display_time_ns`.
    /// With `again`, the last ticket is only brought up to date.
    #[cfg(any(test, feature = "renderer"))]
    pub fn issue_ticket(&mut self, again: bool, vsync_ns: u64, refresh_ns: u64, display_time_ns: u64, should_render: bool) {
        self.put_ticket(again, vsync_ns, self.period_ns(refresh_ns), display_time_ns, should_render);
    }

    /// The same for a program whose frames come every `period_ns`, whatever its
    /// limit is.
    pub fn put_ticket(&mut self, again: bool, vsync_ns: u64, period_ns: u64, display_time_ns: u64, should_render: bool) {
        self.ticket = FrameTicket {
            index: if again { self.ticket.index } else { self.ticket.index + 1 },
            display_time_ns,
            period_ns,
            issued_ns: shared_now_ns(),
            should_render: u32::from(should_render),
            reserved: 0,
        };
        self.ticket_vsync_ns = vsync_ns;
        self.setup.block.ticket.store_alone(self.ticket);
        if !again {
            self.setup.frame_event.set();
        }
    }
}

/// A change of an overlay's picture that isn't completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenUpdate {
    overlay: u32,
    /// The first of the changes that are completed together.
    first: u64,
    /// The last refresh that read the picture they replaced; `None` while the
    /// new picture isn't drawn yet.
    read_until: Option<u64>,
}

/// Which changes of its overlays' pictures a program has to be told about
/// ([`openvrx_ipc::shared::SessionBlock::overlays_latched`]).
///
/// They are announced as one number: everything up to it is completed.  But
/// they are completed in any order, because one picture takes longer to draw
/// than another, and because a program may replace a picture before it was ever
/// shown.  The one before that stays in use then, so the older change isn't
/// completed either.
#[derive(Debug, Default)]
pub(crate) struct OverlayUpdates {
    open: Vec<OpenUpdate>,
    /// The newest change there was.
    newest: u64,
    announced: u64,
}

impl OverlayUpdates {
    /// The program asked for change number `update`.
    pub fn requested(&mut self, overlay: u32, update: u64) {
        self.newest = self.newest.max(update);
        match self.open.iter_mut().find(|o| o.overlay == overlay && o.read_until.is_none()) {
            Some(waiting) => waiting.first = waiting.first.min(update),
            None => self.open.push(OpenUpdate { overlay, first: update, read_until: None }),
        }
    }

    /// The overlay shows the picture asked for last, or nothing any more.
    /// The one before was last read at refresh `read_until`.
    pub fn took_effect(&mut self, overlay: u32, read_until: u64) {
        for open in self.open.iter_mut().filter(|o| o.overlay == overlay && o.read_until.is_none()) {
            open.read_until = Some(read_until);
        }
    }

    /// The number to announce now that the GPU has finished everything up to
    /// refresh `done`, if it has gone up.
    pub fn finished(&mut self, done: u64) -> Option<u64> {
        self.open.retain(|o| o.read_until.is_none_or(|refresh| refresh > done));
        let oldest = self.open.iter().map(|o| o.first).min();
        let finished = oldest.map_or(self.newest, |oldest| oldest.saturating_sub(1).min(self.newest));
        (finished > self.announced).then(|| {
            self.announced = finished;
            finished
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
