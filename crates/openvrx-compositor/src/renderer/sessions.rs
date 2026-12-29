//! A program that takes part, as the frame loop knows it.
//!
//! ## While it loads
//!
//! Many programs load a little with every frame.  Each wait for a ticket makes
//! that longer, and gains nothing as long as nobody sees the frames
//! ([`Presence::is_loading`]).  So a program that loads gets its next ticket as
//! soon as it has begun the last one, [`HURRY`] times per refresh at most, and
//! not only once per refresh, wherever [`Pacing`] and the limit of its frame
//! rate would put it.  Time goes on for it as always: each ticket is for a later
//! moment than the one before.
//!
//! ## When it asks late
//!
//! A program that has done something else for a while asks for its next ticket
//! late.  That ticket stays what it is as long as its frame can still be in time,
//! and as soon as the program has begun it, it gets the one it would have had by
//! then, without waiting for the next refresh: so it catches up, and no refresh is
//! left without a frame.
//!
//! When it draws steadily, it can be seen again and gets a ticket per refresh.
//! How long its frames took while it loaded doesn't count for that.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::FrameSubmission;

use super::frames::{Complaint, Frame};
use super::images::Views;
use super::pacing::{Pacing, Plan};
use super::picture::Backdrop;
use super::presence::Presence;
use super::ramp::Ramp;
use crate::api::{SessionActivity, SessionSetup};
use crate::gpu::{FenceState, SharedFence};
use crate::ledger::Ledger;
use crate::timing::{Recent, Vsync};

/// How long a swapchain that was destroyed can still be named by a frame that
/// was submitted before.
const DEPARTURE_NS: u64 = 1_000_000_000;
/// Frames that are watched until the graphics card has finished them.
const WATCHED: usize = 4;
/// A frame that says it was drawn for a moment farther from the one it lights up
/// at than this doesn't know.
const FARTHEST_NS: u64 = 100_000_000;
/// Time over which frames are counted.
const SECOND_NS: u64 = 1_000_000_000;
/// Frames the graphics card may have in front of it when the program begins
/// another one.  More of them would only wait there, with older poses.
const MOST_WAITING: usize = 2;
/// How long a program waits for that at most: a frame may never be finished.
const LONGEST_WAIT_NS: u64 = 100_000_000;
/// Tickets per refresh for a program that loads: enough that it hardly waits,
/// and few enough that it can't spin.
const HURRY: u64 = 4;
/// A program that hasn't drawn anything for this long isn't loading.  Some never
/// draw at all.
const HURRIES_FOR_NS: u64 = 300_000_000_000;
/// How far apart the calls of [`Session::watch`] are, at most, while a ticket
/// is due.
const WATCH_NS: u64 = 500_000;

/// A program that has begun a frame within this time is watched until it begins
/// the next one, to know when that was.  One that rests may take forever.
const LIVELY_NS: u64 = 100_000_000;
/// Frames that say how long the program usually draws.
const DRAWN: usize = 60;
/// A program that begins its frame so long after the ticket was busy with
/// something else.
const LATE_START_NS: u64 = 1_000_000;

/// Why there was no new frame of a program at a refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Without {
    /// The graphics card was still working on it.
    OnCard,
    /// The program was still drawing it.
    Drawing,
    /// The program had its ticket but hadn't begun, or so late that the time
    /// a frame usually takes was no longer left.
    NotBegun,
    /// It had no ticket for this refresh, or none yet.
    NoTicket,
}

/// What the newest finished frame of a program took, in nanoseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Took {
    /// From beginning it until it was handed over.
    pub processor_ns: u64,
    /// From there, or from the end of the one before, until the graphics card
    /// had finished it.
    pub card_ns: u64,
    /// From its ticket until it was begun, and until it was finished.  `None`
    /// for a frame that doesn't count for the pacing.
    pub to_begin_ns: Option<u64>,
    pub to_finish_ns: Option<u64>,
}

/// How a program did at a refresh.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Doing {
    /// Its session.
    pub session: u32,
    /// It had a new frame.
    pub fresh: bool,
    /// Why not, if it hadn't.
    pub without: Option<Without>,
    /// A frame that was missing at a refresh has been finished since the refresh
    /// before this one: so long after it would have been picked up.
    pub overdue_ns: Option<u64>,
    /// What its newest finished frame took.
    pub took: Took,
    /// What its frames are planned to take ([`Pacing::needs_ns`]).
    pub needs_ns: Option<u64>,
    /// How far ahead they are planned ([`Pacing::ahead`]).
    pub ahead: u32,
}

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

/// A ticket that is handed out a little later.
#[derive(Debug, Clone, Copy)]
struct Planned {
    /// When.
    begins_ns: u64,
    /// When there first was one that the program didn't get.
    since_ns: u64,
    /// The refresh it was planned at, and the one its frame is for.
    vsync_ns: u64,
    for_ns: u64,
    refresh_ns: u64,
    lights_up_ns: u64,
    should_render: bool,
}

/// A program that loads.
#[derive(Debug, Clone, Copy)]
struct Hurry {
    /// The last refresh.
    timing: Timing,
    /// When it got its last ticket.
    given_ns: u64,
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
    /// Whether they come steadily enough to be seen.
    pub presence: Presence,
    /// The colour over its world.
    pub fade: Ramp<4>,
    /// How much of the surroundings it wants to be seen instead of its own
    /// picture.
    pub surroundings: Ramp<1>,
    /// What its newest finished frame took.
    took: Took,
    /// From beginning a frame until it was finished, for the last ones.
    drawing: Recent,
    /// Why there was no new frame at this refresh, if there was none.
    without: Option<Without>,
    /// A frame that was missing, and when it would have been picked up; how much
    /// later one was finished since the last refresh, and before it.
    missing: Option<(u64, u64)>,
    overdue_ns: Option<u64>,
    told_overdue_ns: Option<u64>,
    /// Number of `frame`, and the moment it was drawn for.
    pub frame_is: (u64, u64),
    planned: Option<Planned>,
    hurry: Option<Hurry>,
    /// The refresh whose ticket it gets as soon as it has begun the last one,
    /// which it could have long ago.
    owed: Option<Timing>,
    /// The last refresh that a ticket was for which the program didn't begin in
    /// time.
    given_up_ns: u64,
    /// Since when it loads, or when it last drew something meanwhile.
    loads_since_ns: Option<u64>,
    /// There was no ticket at the last refresh, for time to catch up.
    left_out: bool,
    /// A frame that may be taken over at this refresh.
    candidate: Option<FrameSubmission>,
    sky: OwnSky,
    chains: HashMap<u32, Arc<Views>>,
    departing: Vec<Departing>,
    in_flight: VecDeque<InFlight>,
    /// Newest submission seen, and newest frame begun, with the time.
    submitted: u64,
    begun: [(u64, u64); 4],
    /// The frame of that submission.
    handed_over: u64,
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
            presence: Presence::default(),
            fade: Ramp::still([0.0; 4]),
            surroundings: Ramp::still([0.0]),
            took: Took::default(),
            drawing: Recent::new(DRAWN),
            without: None,
            missing: None,
            overdue_ns: None,
            told_overdue_ns: None,
            frame_is: (0, 0),
            planned: None,
            hurry: None,
            owed: None,
            given_up_ns: 0,
            loads_since_ns: None,
            left_out: false,
            candidate: None,
            sky: OwnSky::default(),
            chains: HashMap::new(),
            departing: Vec::new(),
            in_flight: VecDeque::with_capacity(WATCHED),
            submitted: 0,
            begun: [(0, 0); 4],
            handed_over: 0,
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

    /// See how far the program is with its frames, and give it the ticket
    /// that is due.  Called about twice per millisecond while there is
    /// something to wait for, because nobody reports it.  Returns whether
    /// there is.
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
                self.pacing.handed_over(submission.frame, now_ns);
                self.handed_over = submission.frame;
                self.in_flight.push_back(InFlight { frame: submission.frame, fence_value: submission.fence_value, submitted_ns: now_ns });
            }
        }
        while let Some(first) = self.in_flight.front().copied() {
            if self.ledger.fence.state(first.fence_value) != FenceState::Reached {
                break;
            }
            self.in_flight.pop_front();
            self.pacing.finished(first.frame, now_ns);
            if let Some(begun_ns) = self.begun_ns(first.frame) {
                self.took = Took {
                    processor_ns: first.submitted_ns.saturating_sub(begun_ns),
                    card_ns: now_ns.saturating_sub(first.submitted_ns.max(self.finished_ns)),
                    to_begin_ns: self.pacing.since_ticket(first.frame, begun_ns),
                    to_finish_ns: self.pacing.since_ticket(first.frame, now_ns),
                };
                if self.took.to_finish_ns.is_some() {
                    self.drawing.push(now_ns.saturating_sub(begun_ns));
                }
            }
            if let Some((_, picked_up_ns)) = self.missing.take_if(|(frame, _)| *frame == first.frame) {
                self.overdue_ns = Some(now_ns.saturating_sub(picked_up_ns));
            }
            self.finished_ns = now_ns;
        }
        if let Some(planned) = self.planned.filter(|planned| now_ns + WATCH_NS / 2 >= planned.begins_ns && self.may_begin(planned, now_ns)) {
            self.hand_out(&planned, now_ns);
        }
        if self.ledger.ticket_is_used() {
            self.hurry(now_ns);
            if let Some(owed) = self.owed.take() {
                self.catch_up(&Timing { now_ns, ..owed });
            }
        }
        let begins_soon = self.ledger.ticket().should_render != 0 && now_ns.saturating_sub(self.begun[0].1) < LIVELY_NS;
        self.planned.is_some() || !self.in_flight.is_empty() || self.ledger.ticket_is_used() || begins_soon
    }

    /// When the program began one of its last frames, if that was noticed.
    fn begun_ns(&self, frame: u64) -> Option<u64> {
        self.begun.iter().find(|(begun, _)| *begun == frame && frame != 0).map(|(_, at_ns)| *at_ns)
    }

    /// Which frame should have been there for the refresh `vsync_ns` and isn't,
    /// and why, when frames are picked up at `now_ns`.
    fn missing_at(&self, now_ns: u64, vsync_ns: u64, refresh_ns: u64) -> (Option<u64>, Without) {
        let ticket = self.ledger.ticket().index;
        let on_card = self.in_flight.iter().map(|flight| flight.frame).find(|frame| self.pacing.is_for(*frame, vsync_ns, refresh_ns));
        // What was handed over and isn't on the card has been shown already.
        let handed_over = self.handed_over >= ticket;
        // It can have the ticket for a later refresh while it still draws the
        // frame for this one.
        let begun = self.begun.iter().map(|(frame, _)| *frame).filter(|frame| *frame > self.handed_over && *frame < ticket);
        let drawing = begun.filter(|frame| self.pacing.was_for(*frame, vsync_ns, refresh_ns)).min();
        let (frame, stage) = match on_card {
            Some(frame) => (frame, Without::OnCard),
            None if drawing.is_some() => (drawing.unwrap_or(ticket), Without::Drawing),
            None if self.given_up_ns.abs_diff(vsync_ns) < refresh_ns / 2 => return (None, Without::NotBegun),
            None if handed_over || !self.pacing.was_for(ticket, vsync_ns, refresh_ns) => return (None, Without::NoTicket),
            None if self.ledger.ticket_is_used() => (ticket, Without::Drawing),
            None => return (Some(ticket), Without::NotBegun),
        };
        // Where a frame got stuck says little if the time it usually takes was no
        // longer left when it was begun.
        let too_late = self.begun_ns(frame).is_some_and(|begun_ns| {
            let waited_ns = self.pacing.since_ticket(frame, begun_ns).unwrap_or(0);
            waited_ns > LATE_START_NS && now_ns.saturating_sub(begun_ns) < self.drawing.middle().unwrap_or(0)
        });
        (Some(frame), if too_late { Without::NotBegun } else { stage })
    }

    /// How it did at this refresh, whose frames were picked up at `now_ns`.
    pub fn doing(&self, now_ns: u64) -> Doing {
        // Nobody looks at the frames of a lost one any more, so what was found
        // out the last time doesn't count again.
        let looked = !self.ledger.is_lost();
        Doing {
            session: self.id(),
            fresh: self.fresh_ns == now_ns,
            without: self.without.filter(|_| looked),
            overdue_ns: self.told_overdue_ns.filter(|_| looked),
            took: self.took,
            needs_ns: self.pacing.needs_ns(),
            ahead: self.pacing.ahead(),
        }
    }

    /// Whether another frame would be drawn soon after the program has begun
    /// it.
    fn may_begin(&self, planned: &Planned, now_ns: u64) -> bool {
        // One that has only just come may be loading, and its processor has
        // enough to do meanwhile.
        let longest_ns = if self.presence.is_settled() { LONGEST_WAIT_NS } else { planned.refresh_ns };
        self.in_flight.len() < MOST_WAITING || now_ns.saturating_sub(planned.since_ns) > longest_ns
    }

    /// Whether the program loads and nobody sees its frames, so that it need not
    /// wait for a refresh.
    fn may_hurry(&mut self, timing: &Timing, scene: Option<u32>) -> bool {
        let is_scene = self.ledger.setup.kind == AppKind::Scene && scene == Some(self.id());
        if !(is_scene && timing.presenting && self.presence.is_loading()) {
            self.loads_since_ns = None;
            return false;
        }
        let since_ns = self.loads_since_ns.get_or_insert(timing.now_ns);
        *since_ns = self.fresh_ns.max(*since_ns);
        timing.now_ns.saturating_sub(*since_ns) < HURRIES_FOR_NS
    }

    /// Give a program that loads its next ticket as soon as it has begun the last
    /// one, or bring that up to date.
    fn hurry(&mut self, now_ns: u64) {
        let Some(Hurry { timing: Timing { vsync, refresh_ns, lead_ns, photons_ns, .. }, given_ns, .. }) = self.hurry else { return };
        let step_ns = refresh_ns / HURRY;
        let used = self.ledger.ticket_is_used();
        // Its frames are worth nothing before they are drawn, but they mustn't
        // pile up on the graphics card either.
        let begun_ns = self.begun.iter().map(|(_, at_ns)| *at_ns).max().unwrap_or(0);
        let piles_up = self.in_flight.len() >= MOST_WAITING && now_ns.saturating_sub(begun_ns) < refresh_ns.saturating_sub(WATCH_NS);
        if used && (now_ns < given_ns + step_ns || piles_up) || !used && self.ledger.ticket_is_taken() {
            return;
        }
        // The first refresh whose frames haven't been picked up yet.
        let passed = (now_ns + lead_ns).saturating_sub(vsync.time_ns) / refresh_ns.max(1);
        let for_ns = vsync.time_ns + (passed + 1) * refresh_ns;
        let last_ns = self.ledger.ticket().display_time_ns;
        let lights_up_ns = (for_ns + photons_ns).max(last_ns + if used { step_ns } else { 0 });
        let should_render = self.ledger.is_seen(true, Some(self.id()));
        self.ledger.put_ticket(!used, vsync.time_ns, step_ns, lights_up_ns, should_render);
        self.pacing.issued(self.ledger.ticket().index, now_ns, for_ns, should_render);
        if let Some(hurry) = self.hurry.as_mut().filter(|_| used) {
            hurry.given_ns = now_ns;
        }
    }

    fn hand_out(&mut self, planned: &Planned, now_ns: u64) {
        self.planned = None;
        self.ledger.issue_ticket(false, planned.vsync_ns, planned.refresh_ns, planned.lights_up_ns, planned.should_render);
        self.pacing.issued(self.ledger.ticket().index, now_ns, planned.for_ns, planned.should_render);
    }

    /// Read the newest finished frame for the refresh `vsync_ns`, or find out why
    /// there is none.  Those for later ones wait.  Comes before the changes other
    /// threads have asked for are carried out, so that every swapchain it names is
    /// known.
    pub fn look(&mut self, now_ns: u64, vsync_ns: u64, refresh_ns: u64) {
        let pacing = &self.pacing;
        let is_due = |frame: &FrameSubmission| pacing.is_for(frame.frame, vsync_ns, refresh_ns);
        self.candidate = if self.ledger.is_lost() { None } else { self.ledger.newest_frame(is_due) };
        self.told_overdue_ns = self.overdue_ns.take();
        self.without = None;
        if self.candidate.is_none() {
            let (missing, without) = self.missing_at(now_ns, vsync_ns, refresh_ns);
            self.without = Some(without);
            // It is late since the first refresh that didn't find it.
            if let Some(frame) = missing.filter(|frame| self.missing.is_none_or(|(known, _)| known != *frame)) {
                self.missing = Some((frame, now_ns));
            }
        }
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
        // Programs say themselves what a frame was drawn for.
        let drawn_ns = submission.display_time_ns;
        let sane = drawn_ns.abs_diff(lights_up_ns) <= FARTHEST_NS;
        self.frame_is = (submission.number, if sane { drawn_ns } else { lights_up_ns });
        self.fresh_ns = now_ns;
        self.presence.frame(now_ns);
        self.taken_ns.push_back(now_ns);
        true
    }

    /// Plan the program's next ticket when it is time for that, or bring the
    /// last one up to date as long as the program hasn't got it.
    pub fn offer_ticket(&mut self, timing: &Timing, scene: Option<u32>) {
        let Timing { now_ns, vsync, refresh_ns, lead_ns, photons_ns, presenting } = *timing;
        self.owed = None;
        if self.may_hurry(timing, scene) {
            self.planned = None;
            self.hurry = Some(Hurry { timing: *timing, given_ns: self.hurry.map_or(0, |hurry| hurry.given_ns) });
            self.hurry(now_ns);
            return;
        }
        if self.hurry.take().is_some() {
            self.pacing.forget(self.ledger.ticket().index);
        }
        let mut since_ns = now_ns;
        if let Some(planned) = self.planned {
            if self.may_begin(&planned, now_ns) {
                // The refreshes have moved.  It is better a little early than
                // put off once more.
                self.hand_out(&planned, now_ns);
                return;
            }
            // The graphics card was busy all the time: another plan.
            self.planned = None;
            since_ns = planned.since_ns;
        }
        let due = self.ledger.ticket_is_due(vsync.time_ns, refresh_ns);
        if !due && self.ledger.ticket_is_taken() {
            return;
        }
        if !due {
            let ticket = *self.ledger.ticket();
            let seen = self.ledger.is_seen(presenting, scene);
            if seen && self.pacing.still_in_time(ticket.index, now_ns, lead_ns) {
                self.pacing.kept(ticket.index, now_ns, vsync.time_ns - lead_ns);
                self.owed = self.ledger.is_time(vsync.time_ns, refresh_ns).then_some(*timing);
                return;
            }
        }
        let period_ns = self.ledger.period_ns(refresh_ns);
        let Plan { ahead, begins_ns } = self.pacing.choose(now_ns, period_ns, !due, |ahead| vsync.time_ns + u64::from(ahead) * refresh_ns - lead_ns);
        let mut for_ns = vsync.time_ns + u64::from(ahead) * refresh_ns;
        // Time never goes back for a program, and every frame has one of its
        // own: a whole period after the last, which is longer than a refresh
        // under a frame-rate limit.  Without that, a frame chosen to light up
        // fewer refreshes ahead than the last one did came a refresh early.
        let last_ns = self.ledger.ticket().display_time_ns;
        let earliest_ns = if due { last_ns + period_ns - refresh_ns / 2 } else { last_ns.saturating_sub(refresh_ns / 2) };
        let left_out = std::mem::take(&mut self.left_out);
        if for_ns + photons_ns < earliest_ns {
            // Never twice in a row while it may be loading.
            if due && !(left_out && !self.presence.is_settled()) {
                // The program is faster than it was, or the display shows
                // pictures sooner.  Without a ticket this once, time catches
                // up.  A later moment instead would be as far ahead as the
                // last one, and so on for as long as the program keeps up:
                // everything would be drawn for poses predicted too far.
                self.left_out = true;
                return;
            }
            for_ns += (earliest_ns - for_ns - photons_ns).div_ceil(refresh_ns) * refresh_ns;
        }
        let (lights_up_ns, should_render) = (for_ns + photons_ns, self.ledger.is_seen(presenting, scene));
        if !due {
            if let Some(vsync_ns) = self.pacing.planned_for(self.ledger.ticket().index).filter(|vsync_ns| vsync_ns + refresh_ns / 2 < for_ns) {
                self.given_up_ns = vsync_ns;
            }
            // The frame after one that is planned less far ahead than usual would
            // leave out a refresh.
            let owes = ahead < self.pacing.ahead() && self.ledger.is_time(vsync.time_ns, refresh_ns);
            self.ledger.issue_ticket(true, vsync.time_ns, refresh_ns, lights_up_ns, should_render);
            self.pacing.issued(self.ledger.ticket().index, now_ns, for_ns, should_render);
            self.owed = owes.then_some(*timing);
            return;
        }
        let planned = Planned { begins_ns, since_ns, vsync_ns: vsync.time_ns, for_ns, refresh_ns, lights_up_ns, should_render };
        if begins_ns <= now_ns && self.may_begin(&planned, now_ns) {
            self.hand_out(&planned, now_ns);
        } else {
            self.planned = Some(planned);
        }
    }

    /// Give a program that has fallen behind the ticket of a refresh that is
    /// already under way.
    fn catch_up(&mut self, timing: &Timing) {
        let Timing { now_ns, vsync, refresh_ns, lead_ns, photons_ns, .. } = *timing;
        if self.planned.is_some() || self.hurry.is_some() {
            return;
        }
        let ahead = self.pacing.catch_up(now_ns, |ahead| vsync.time_ns + u64::from(ahead) * refresh_ns - lead_ns);
        // Every frame has a refresh of its own.
        let last_ns = self.ledger.ticket().display_time_ns;
        let earliest_ns = last_ns + self.ledger.period_ns(refresh_ns) - refresh_ns / 2;
        let mut for_ns = vsync.time_ns + u64::from(ahead) * refresh_ns;
        if for_ns + photons_ns < earliest_ns {
            for_ns += (earliest_ns - for_ns - photons_ns).div_ceil(refresh_ns) * refresh_ns;
        }
        let should_render = self.ledger.ticket().should_render != 0;
        let planned =
            Planned { begins_ns: now_ns, since_ns: now_ns, vsync_ns: vsync.time_ns, for_ns, refresh_ns, lights_up_ns: for_ns + photons_ns, should_render };
        if self.may_begin(&planned, now_ns) {
            self.hand_out(&planned, now_ns);
        } else {
            self.planned = Some(planned);
        }
    }

    /// Frame rate and size, for whoever asks.
    pub fn activity(&self) -> SessionActivity {
        SessionActivity { fps: self.taken_ns.len() as f32, render_size: self.frame.as_ref().map_or([0; 2], |f| f.size) }
    }
}

#[cfg(test)]
mod loads;
#[cfg(test)]
mod replay;

#[cfg(test)]
mod tests {
    use openvrx_ipc::shared::SessionState;

    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use crate::ledger::tests::setup;

    const REFRESH: u64 = 11_111_111;
    const PHOTONS: u64 = 11_000_000;
    const LEAD: u64 = 2_000_000;

    /// A program that needs `took` for each of its frames, refresh after
    /// refresh.  Returns how far ahead of the refresh each ticket was, in
    /// refreshes, and `None` where there was none.
    fn work(session: &mut Session, first: u64, took: &[u64]) -> Vec<Option<u64>> {
        let mut last = session.ledger.ticket().display_time_ns;
        let tickets = took.iter().enumerate().map(|(i, took)| {
            let index = first + i as u64;
            let time_ns = index * REFRESH;
            let now_ns = time_ns - LEAD;
            let before = session.ledger.ticket().index;
            // It is seen all the time.
            session.presence.frame(now_ns);
            let timing =
                Timing { now_ns, vsync: Vsync { index, time_ns }, refresh_ns: REFRESH, lead_ns: LEAD, photons_ns: PHOTONS, presenting: true };
            session.offer_ticket(&timing, Some(session.id()));
            let ticket = *session.ledger.ticket();
            (ticket.index != before).then(|| {
                // It begins the frame at once.
                session.ledger.setup.block.begun.store(ticket.index, Ordering::Release);
                session.pacing.finished(ticket.index, now_ns + took);
                assert!(ticket.display_time_ns >= last + REFRESH / 2, "time goes on at refresh {index}");
                last = ticket.display_time_ns;
                (ticket.display_time_ns - PHOTONS - time_ns + REFRESH / 2) / REFRESH
            })
        });
        tickets.collect()
    }

    /// Nobody reports when a program begins its frame, and one that rests would
    /// keep the frame loop awake.
    #[test]
    fn a_program_is_watched_until_it_begins_but_not_while_it_rests() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
        let fence = gpu.create_shared_fence().expect("a fence");
        let mut session = Session::new(setup(7, AppKind::Scene), fence);
        session.ledger.setup.block.state.store(SessionState::Focused as u32, Ordering::Release);
        work(&mut session, 1000, &[6_000_000; 3]);
        // It has begun the third frame, and gets a ticket for a fourth.
        let (index, time_ns) = (1003, 1003 * REFRESH);
        let now_ns = time_ns - LEAD;
        session.watch(now_ns);
        let timing = Timing { now_ns, vsync: Vsync { index, time_ns }, refresh_ns: REFRESH, lead_ns: LEAD, photons_ns: PHOTONS, presenting: true };
        session.offer_ticket(&timing, Some(session.id()));
        assert!(!session.ledger.ticket_is_used());
        assert!(session.watch(now_ns + 8_000_000));
        assert!(!session.watch(now_ns + LIVELY_NS));
    }

    /// Its last picture is still seen while it fades away.
    #[test]
    fn a_program_that_is_lost_has_nothing_more_to_say_about_its_frames() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
        let fence = gpu.create_shared_fence().expect("a fence");
        let mut session = Session::new(setup(7, AppKind::Scene), fence);
        (session.without, session.told_overdue_ns) = (Some(Without::OnCard), Some(3_000_000));
        let said = |session: &Session| (session.doing(1).without, session.doing(1).overdue_ns);
        assert_eq!(said(&session), (Some(Without::OnCard), Some(3_000_000)));
        session.ledger.give_up();
        assert_eq!(said(&session), (None, None));
    }

    #[test]
    fn a_program_that_gets_faster_draws_for_the_next_refresh_again() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
        let fence = gpu.create_shared_fence().expect("a fence");
        let mut session = Session::new(setup(7, AppKind::Scene), fence);
        session.ledger.setup.block.state.store(SessionState::Focused as u32, Ordering::Release);
        // While it loads, every frame takes long.
        let loading = work(&mut session, 1000, &[40_000_000; 30]);
        assert_eq!(loading.last(), Some(&Some(4)), "{loading:?}");
        let playing = work(&mut session, 1030, &[6_000_000; 150]);
        assert_eq!(playing.last(), Some(&Some(1)), "{playing:?}");
        assert_eq!(playing.iter().filter(|ticket| ticket.is_none()).count(), 3, "one refresh for each it was too far ahead: {playing:?}");
        // One slow frame among many changes nothing.
        let mut hitch = [6_000_000; 40];
        hitch[5] = 40_000_000;
        assert!(work(&mut session, 1180, &hitch).iter().all(|ticket| *ticket == Some(1)));
    }
}
