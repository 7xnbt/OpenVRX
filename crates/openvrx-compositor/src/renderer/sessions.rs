//! A program that takes part, as the frame loop knows it.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_ipc::shared::FrameSubmission;

use super::frames::{Complaint, Frame};
use super::images::Views;
use super::pacing::Pacing;
use super::picture::Backdrop;
use super::ramp::Ramp;
use crate::api::{SessionActivity, SessionSetup};
use crate::gpu::{FenceState, SharedFence};
use crate::ledger::Ledger;
use crate::timing::Vsync;

/// How long a swapchain that was destroyed can still be named by a frame that
/// was submitted before.
const DEPARTURE_NS: u64 = 1_000_000_000;
/// Frames that are watched until the graphics card has finished them.
const WATCHED: usize = 4;
/// Time over which frames are counted.
const SECOND_NS: u64 = 1_000_000_000;

/// What tickets depend on at a refresh.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The time now.
    pub now_ns: u64,
    /// The refresh the compositor has just worked for.
    pub vsync: Vsync,
    /// Time between two refreshes.
    pub refresh_ns: u64,
    /// How long before a refresh frames for it are picked up.
    pub lead_ns: u64,
    /// Time from a refresh until its picture lights up.
    pub photons_ns: u64,
    /// There is a headset to see anything on.
    pub presenting: bool,
}

/// A swapchain that was destroyed.
struct Departing {
    number: u32,
    views: Arc<Views>,
    until_ns: u64,
}

/// A frame the program has submitted and its graphics card works on.
#[derive(Debug, Clone, Copy)]
struct InFlight {
    frame: u64,
    fence_value: u64,
    submitted_ns: u64,
}

/// Surroundings a program brings along.
#[derive(Default)]
struct OwnSky {
    waiting: Option<(Backdrop, u64)>,
    shown: Option<Backdrop>,
}

/// A session.
pub struct Session {
    /// Its tickets, frames and images.
    pub ledger: Ledger,
    /// How far ahead it draws.
    pub pacing: Pacing,
    /// The frame that is shown.
    pub frame: Option<Frame>,
    /// When that was taken over.
    pub fresh_ns: u64,
    /// The colour over its world.
    pub fade: Ramp<4>,
    /// How much of the surroundings it wants to be seen instead of its own
    /// picture.
    pub surroundings: Ramp<1>,
    /// Time it needed for its newest finished frame: its own, and the
    /// graphics card's.
    pub took_ns: [u64; 2],
    /// A frame that may be taken over at this refresh.
    candidate: Option<FrameSubmission>,
    sky: OwnSky,
    chains: HashMap<u32, Arc<Views>>,
    departing: Vec<Departing>,
    in_flight: VecDeque<InFlight>,
    /// Newest submission seen, and newest frame begun, with the time.
    submitted: u64,
    begun: [(u64, u64); 4],
    finished_ns: u64,
    complained: Vec<Complaint>,
    taken_ns: VecDeque<u64>,
}

impl Session {
    /// A new one.
    pub fn new(setup: SessionSetup, fence: SharedFence) -> Self {
        Self {
            ledger: Ledger::new(setup, fence),
            pacing: Pacing::default(),
            frame: None,
            fresh_ns: 0,
            fade: Ramp::still([0.0; 4]),
            surroundings: Ramp::still([0.0]),
            took_ns: [0; 2],
            candidate: None,
            sky: OwnSky::default(),
            chains: HashMap::new(),
            departing: Vec::new(),
            in_flight: VecDeque::with_capacity(WATCHED),
            submitted: 0,
            begun: [(0, 0); 4],
            finished_ns: 0,
            complained: Vec::new(),
            taken_ns: VecDeque::new(),
        }
    }

    /// Its number.
    pub fn id(&self) -> u32 {
        self.ledger.setup.id
    }

    /// It has a new swapchain.
    pub fn add_chain(&mut self, number: u32, views: Arc<Views>) {
        self.chains.insert(number, views);
    }

    /// It has destroyed a swapchain.  A frame it has submitted before may
    /// still name it.
    pub fn remove_chain(&mut self, number: u32, now_ns: u64) {
        if let Some(views) = self.chains.remove(&number) {
            self.departing.push(Departing { number, views, until_ns: now_ns + DEPARTURE_NS });
        }
    }

    /// Its images are gone, together with the graphics device.
    pub fn forget_images(&mut self) {
        self.frame = None;
        self.candidate = None;
        self.sky = OwnSky::default();
        self.chains.clear();
        self.departing.clear();
    }

    /// Give it surroundings of its own once they are drawn, or take them
    /// away.
    pub fn set_sky(&mut self, sky: Option<(Backdrop, u64)>) {
        match sky {
            Some(waiting) => self.sky.waiting = Some(waiting),
            None => self.sky = OwnSky::default(),
        }
    }

    /// Its surroundings, as far as they are drawn.
    pub fn sky(&mut self) -> Option<&Backdrop> {
        if self.sky.waiting.as_ref().is_some_and(|(_, value)| self.ledger.fence.state(*value) == FenceState::Reached) {
            self.sky.shown = self.sky.waiting.take().map(|(sky, _)| sky);
        }
        self.sky.shown.as_ref()
    }

    /// See how far the program is with its frames.  Called about twice per
    /// millisecond while one is awaited, because nobody reports it.  Returns
    /// whether it still works on one.
    pub fn watch(&mut self, now_ns: u64) -> bool {
        let block = &self.ledger.setup.block;
        let begun = block.begun.load(Ordering::Acquire);
        if self.begun.iter().all(|(frame, _)| *frame != begun) {
            self.begun.rotate_right(1);
            self.begun[0] = (begun, now_ns);
        }
        let newest = block.submitted.load(Ordering::Acquire);
        if newest != self.submitted {
            self.submitted = newest;
            // Anything the program writes is fine here: it only tells how
            // fast it is.
            let slot = block.submissions.get(newest as usize % block.submissions.len()).and_then(|s| s.try_load());
            if let Some(submission) = slot.filter(|s| s.number == newest) {
                if self.in_flight.len() == WATCHED {
                    self.in_flight.pop_front();
                }
                self.in_flight.push_back(InFlight { frame: submission.frame, fence_value: submission.fence_value, submitted_ns: now_ns });
            }
        }
        while let Some(first) = self.in_flight.front().copied() {
            if self.ledger.fence.state(first.fence_value) != FenceState::Reached {
                break;
            }
            self.in_flight.pop_front();
            self.pacing.finished(first.frame, now_ns);
            if let Some((_, begun_ns)) = self.begun.iter().find(|(frame, _)| *frame == first.frame && first.frame != 0) {
                self.took_ns = [first.submitted_ns.saturating_sub(*begun_ns), now_ns.saturating_sub(first.submitted_ns.max(self.finished_ns))];
            }
            self.finished_ns = now_ns;
        }
        !self.in_flight.is_empty() || self.ledger.ticket_is_used()
    }

    /// Read the newest finished frame.  Comes before the changes other
    /// threads have asked for are carried out, so that every swapchain it
    /// names is known.
    pub fn look(&mut self) {
        self.candidate = if self.ledger.is_lost() { None } else { self.ledger.newest_frame() };
    }

    /// Take over what [`Self::look`] found.  It lights up at `lights_up_ns`;
    /// the frame before was last read at the GPU work `read_until`.  Returns
    /// whether there was one, and calls `complain` for everything about it
    /// that can't be shown, once per reason.
    pub fn take(&mut self, now_ns: u64, lights_up_ns: u64, read_until: u64, mut complain: impl FnMut(&SessionSetup, Complaint)) -> bool {
        while self.taken_ns.front().is_some_and(|t| now_ns.saturating_sub(*t) > SECOND_NS) {
            self.taken_ns.pop_front();
        }
        let Some(submission) = self.candidate.take() else {
            self.departing.retain(|d| d.until_ns > now_ns);
            if self.frame.is_some() {
                self.ledger.repeated();
            }
            return false;
        };
        let (chains, departing) = (&self.chains, &self.departing);
        let find = |number: u32| chains.get(&number).or_else(|| departing.iter().find(|d| d.number == number).map(|d| &d.views)).cloned();
        let complained = &mut self.complained;
        let setup = &self.ledger.setup;
        let frame = Frame::check(&submission, find, |why| {
            if !complained.contains(&why) {
                complained.push(why);
                complain(setup, why);
            }
        });
        self.departing.retain(|d| d.until_ns > now_ns);
        self.ledger.took_over(submission.number, lights_up_ns, read_until);
        self.frame = Some(frame);
        self.fresh_ns = now_ns;
        self.taken_ns.push_back(now_ns);
        true
    }

    /// Give the program its next ticket when it is time for that, or bring
    /// the last one up to date as long as it hasn't used it.
    pub fn offer_ticket(&mut self, timing: &Timing, scene: Option<u32>) {
        let Timing { now_ns, vsync, refresh_ns, lead_ns, photons_ns, presenting } = *timing;
        let due = self.ledger.ticket_is_due(vsync.time_ns, refresh_ns);
        if !due && self.ledger.ticket_is_used() {
            return;
        }
        let ahead = self.pacing.choose(now_ns, |ahead| vsync.time_ns + u64::from(ahead) * refresh_ns - lead_ns);
        let mut lights_up_ns = vsync.time_ns + u64::from(ahead) * refresh_ns + photons_ns;
        // Time never goes back for a program, and every frame has one of its
        // own: a whole period after the last, which is longer than a refresh
        // under a frame-rate limit.  Without that, a frame chosen to light up
        // fewer refreshes ahead than the last one did came a refresh early.
        let last_ns = self.ledger.ticket().display_time_ns;
        let period_ns = self.ledger.period_ns(refresh_ns);
        let earliest_ns = if due { last_ns + period_ns - refresh_ns / 2 } else { last_ns.saturating_sub(refresh_ns / 2) };
        if lights_up_ns < earliest_ns {
            lights_up_ns += (earliest_ns - lights_up_ns).div_ceil(refresh_ns) * refresh_ns;
        }
        let should_render = self.ledger.is_seen(presenting, scene);
        self.ledger.issue_ticket(!due, vsync.time_ns, refresh_ns, lights_up_ns, should_render);
        self.pacing.issued(self.ledger.ticket().index, now_ns, should_render);
    }

    /// Frame rate and size, for whoever asks.
    pub fn activity(&self) -> SessionActivity {
        SessionActivity { fps: self.taken_ns.len() as f32, render_size: self.frame.as_ref().map_or([0; 2], |f| f.size) }
    }
}
