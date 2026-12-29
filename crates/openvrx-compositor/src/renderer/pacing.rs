//! For which refresh a program draws its next frame, and when it begins.
//!
//! ```text
//!          pick-up            pick-up            pick-up
//!  ───────────┼──────────────────┼──────────────────┼─────────►
//!   ticket ───┴─ (wait) ─ processor ─ graphics card ─┤ frame 1
//!                    ticket ─ (wait) ─ processor ─ graphics card ─┤ frame 2
//! ```
//!
//! A program gets a ticket per refresh, right after the compositor has handed
//! in its own work.  If a frame is nearly always ready before the next
//! pick-up, it is planned for that, and the head pose it was drawn for is as
//! new as it can be.  A program that needs longer is told so from the start:
//! it draws for a later refresh, computing one frame while the graphics card
//! draws the one before.
//!
//! What a frame was planned for also says when it is shown.  Without that, a
//! program whose frames take about as long as a refresh would lose many: one
//! is ready just before a pick-up and the next just after it, so that the
//! compositor finds none at one refresh and two at the next.
//!
//! A frame that is planned for a later refresh would often lie around until
//! then.  So the program begins it later, by what is left over, as long as
//! its processor time leaves room for that.
//!
//! ## One plan and not two
//!
//! Every time a program has to draw further ahead than before, a refresh stays
//! without a frame.  So a program whose frames only just fit must not go back
//! and forth between two plans:
//!
//! * What counts is how long after the pick-up of its refresh a frame was
//!   finished, over the last ones.  The compositor doesn't hand out its tickets
//!   at the same moment every time, and that is part of it, as any other delay.
//!   A single late ticket changes nothing for the frames after it.
//! * Too little time is acted upon at once.  A plan for an earlier refresh has
//!   to have fitted for a while without a break: a short one if there is plenty
//!   of time, a longer one if there is only some.
//! * If that turns out to be wrong soon after, the next time takes twice as
//!   long.
//!
//! ## Programs that ask late
//!
//! Many programs do something else for a while now and then, and ask for their
//! next ticket late.  Drawing for the very next refresh, each of those is a
//! refresh without a frame; one refresh further ahead there is time to catch up
//! ([`Pacing::still_in_time`], [`Pacing::catch_up`]).  When that would have saved
//! [`MANY_SAVED`] of them within ten seconds, frames are planned so, until it is
//! hardly ever of use any more.  Frames that even this wouldn't save don't count.
//!
//! None of that is for a program that always asks late because it has a slower
//! rhythm of its own: its tickets are brought up to date until it comes.

use std::collections::VecDeque;

use crate::timing::Recent;

/// Farthest a frame is planned ahead, in refreshes.
const MOST_AHEAD: u32 = 4;
/// Time that has to be left between a finished frame and its pick-up.
const MARGIN_NS: u64 = 500_000;
/// What has to be left in addition before frames are planned for an earlier
/// refresh than the last ones, and how long without a break: so that a program
/// that clearly fits is soon there again, and one at the limit doesn't go back
/// and forth.
const BOLDER: [Bolder; 2] = [Bolder { left_ns: 3_000_000, for_ns: 250_000_000 }, Bolder { left_ns: 500_000, for_ns: 2_000_000_000 }];
/// An earlier refresh that was too early after less than this was a mistake.
const RELAPSE_NS: u64 = 20_000_000_000;
/// After each mistake it takes twice as long, up to this many times.
const MOST_RELAPSES: u32 = 4;
/// The same for a frame that begins later than it could.
const LATER_MARGIN_NS: u64 = 1_000_000;
/// Waits shorter than this aren't worth it: the frame loop looks twice per
/// millisecond.
const LEAST_WAIT_NS: u64 = 500_000;
/// Frames that are remembered until they are finished.
const REMEMBERED: usize = 8;
/// Frames a plan is made from.  After loading, this many pass until the
/// program draws for the next refresh again.
const SAMPLES: usize = 120;
/// The part of them that may take longer than planned.  Each one that does is
/// a refresh without a new frame, so it has to cover the hitches a program has
/// every second or so, but nothing that belongs to its usual spread.
const EXCEPTIONS: f32 = 0.03;
/// Refreshes that drawing further ahead has saved, or would have, within this
/// time: with so many it is done, with so few in the second half of it no longer.
const SAVED_WITHIN_NS: u64 = 10_000_000_000;
const MANY_SAVED: usize = 7;
const FEW_SAVED: usize = 2;
/// Frames that don't count after the program has done something else: the graphics
/// card may still be busy with that.
const LEFTOVERS: u64 = 8;
/// Frames that took longer than this weren't drawn, the program was stuck.
const STUCK_NS: u64 = 500_000_000;

/// When frames may be planned for an earlier refresh.
struct Bolder {
    left_ns: u64,
    for_ns: u64,
}

/// An earlier refresh that has fitted since a while.
#[derive(Debug, Clone, Copy)]
struct Nearer {
    ahead: u32,
    since_ns: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct Issued {
    frame: u64,
    at_ns: u64,
    /// How long after the pick-up of its refresh the ticket was planned.
    late_ns: u64,
    /// The refresh it is planned for.
    vsync_ns: u64,
    /// The pick-up after which the program could have begun it first, and as much
    /// later as it was held back.
    due_ns: u64,
    should_render: bool,
}

/// When a frame begins and when it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Refreshes from the current one to the one the frame is for.
    pub ahead: u32,
    /// When the program gets its ticket.
    pub begins_ns: u64,
}

/// What is known about a program's speed.
#[derive(Debug, Clone)]
pub struct Pacing {
    issued: [Issued; REMEMBERED],
    /// From the ticket to the finished frame.
    took: Recent,
    /// From the pick-up of the refresh the ticket was planned at until then,
    /// without the time a ticket was held back on purpose.
    ended: Recent,
    /// From the ticket until the program had handed the frame over and could
    /// turn to the next one.
    busy: Recent,
    ahead: u32,
    /// How long after the pick-up the last plan was made.
    late_ns: u64,
    /// For each of [`BOLDER`], what has fitted without a break until now.
    nearer: [Option<Nearer>; BOLDER.len()],
    /// When frames were last planned for an earlier refresh than before, and how
    /// often in a row that was a mistake.
    came_back_ns: Option<u64>,
    relapses: u32,
    /// The last pick-up, and the time between two of them.
    picked_up_ns: u64,
    apart_ns: u64,
    /// How long the planned frame is held back although it could begin.
    held_ns: u64,
    /// The last three frames that weren't begun within a refresh.
    late: [u64; 3],
    /// When drawing further ahead saved a refresh or would have, and the least
    /// that frames are planned ahead because of that.
    saved_ns: VecDeque<u64>,
    least: u32,
    /// Frames up to this one say nothing about how fast the program is.
    counts_after: u64,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            issued: [Issued::default(); REMEMBERED],
            took: Recent::new(SAMPLES),
            ended: Recent::new(SAMPLES),
            busy: Recent::new(SAMPLES),
            ahead: 1,
            late_ns: 0,
            nearer: [None; BOLDER.len()],
            came_back_ns: None,
            relapses: 0,
            picked_up_ns: 0,
            apart_ns: 0,
            held_ns: 0,
            late: [0; 3],
            saved_ns: VecDeque::new(),
            least: 1,
            counts_after: 0,
        }
    }
}

impl Pacing {
    /// The ticket for a frame that is shown at the refresh `vsync_ns` was
    /// issued, or brought up to date.
    pub fn issued(&mut self, frame: u64, at_ns: u64, vsync_ns: u64, should_render: bool) {
        // One that is only brought up to date has been due for a while.
        let due_ns = self.find(frame).map_or(self.picked_up_ns + self.held_ns, |before| before.due_ns);
        self.issued[frame as usize % REMEMBERED] = Issued { frame, at_ns, late_ns: self.late_ns, vsync_ns, due_ns, should_render };
    }

    /// Whether the program can still draw the frame of a ticket in time, although
    /// it hasn't begun it a refresh after it could have.  Its refresh is picked up
    /// `lead_ns` before.
    pub fn still_in_time(&mut self, frame: u64, now_ns: u64, lead_ns: u64) -> bool {
        if frame != self.late[0] {
            self.late = [frame, self.late[0], self.late[1]];
        }
        let Some((issued, usual)) = self.find(frame).zip(self.took.middle()) else { return false };
        !self.has_own_rhythm() && issued.should_render && issued.vsync_ns >= now_ns + usual + lead_ns
    }

    /// Whether asking late is how the program works, not a pause now and then: it
    /// draws every second frame for instance.  There is nothing to catch up with
    /// then, and its frames have to come evenly.  Whether one more refresh can
    /// still be reached would change from frame to frame.  Three in a row: a game
    /// with many pauses can be late three times in eight frames by chance.
    fn has_own_rhythm(&self) -> bool {
        let [last, _, third] = self.late;
        third != 0 && last == third + 2
    }

    /// The ticket stays as it is.  How fast the program is counts from here on, as
    /// if it had got another one.
    pub fn kept(&mut self, frame: u64, now_ns: u64, picked_up_ns: u64) {
        (self.picked_up_ns, self.late_ns) = (picked_up_ns, now_ns.saturating_sub(picked_up_ns));
        let late_ns = self.late_ns;
        if let Some(issued) = self.issued.get_mut(frame as usize % REMEMBERED).filter(|issued| issued.frame == frame) {
            (issued.at_ns, issued.late_ns) = (now_ns, late_ns);
        }
    }

    /// How far ahead the frame is for that a program gets which has only now begun
    /// the one before, in the middle of a refresh.  It begins at once.
    pub fn catch_up(&mut self, now_ns: u64, picked_up_ns: impl Fn(u32) -> u64) -> u32 {
        self.picked_up_ns = picked_up_ns(0);
        self.late_ns = now_ns.saturating_sub(self.picked_up_ns);
        self.held_ns = 0;
        let usual = self.took.middle().unwrap_or(0);
        Self::in_time(self.ahead, now_ns, usual, picked_up_ns)
    }

    /// This far ahead, or farther when not even the usual frame would be in time
    /// for that.
    fn in_time(from: u32, now_ns: u64, usual: u64, picked_up_ns: impl Fn(u32) -> u64) -> u32 {
        (from..MOST_AHEAD).find(|ahead| picked_up_ns(*ahead) >= now_ns + usual).unwrap_or(MOST_AHEAD)
    }

    /// Forget how fast the program was: it does something else from now on, after
    /// the frame `last`.
    pub fn forget(&mut self, last: u64) {
        *self = Self { issued: self.issued, counts_after: last + LEFTOVERS, ..Self::default() };
    }

    /// What was planned for a frame.  The program names it, so it may be one
    /// that never was.
    fn find(&self, frame: u64) -> Option<&Issued> {
        Some(&self.issued[frame as usize % REMEMBERED]).filter(|issued| frame != 0 && issued.frame == frame)
    }

    /// How long ago a frame that counts got its ticket.
    pub fn since_ticket(&self, frame: u64, at_ns: u64) -> Option<u64> {
        let issued = self.find(frame).filter(|issued| issued.should_render)?;
        Some(at_ns.saturating_sub(issued.at_ns)).filter(|took| *took < STUCK_NS)
    }

    /// The program has handed over the frame of a ticket.
    pub fn handed_over(&mut self, frame: u64, at_ns: u64) {
        if let Some(busy) = self.since_ticket(frame, at_ns).filter(|_| frame > self.counts_after) {
            self.busy.push(busy);
        }
    }

    /// The graphics card has finished the frame of a ticket.
    pub fn finished(&mut self, frame: u64, at_ns: u64) {
        if let Some(took) = self.since_ticket(frame, at_ns).filter(|_| frame > self.counts_after) {
            self.took.push(took);
            let Some(issued) = self.find(frame).copied() else { return };
            self.ended.push(took + issued.late_ns);
            // Too late for the refresh after the first one, but not for the next,
            // and unlike most: a program that always needs that long is planned
            // farther ahead for that alone.
            let needed = at_ns.saturating_sub(issued.due_ns) + MARGIN_NS;
            let mostly_fits = self.ended.high(EXCEPTIONS).is_some_and(|ended| ended + MARGIN_NS <= self.apart_ns);
            if mostly_fits && needed > self.apart_ns && needed <= 2 * self.apart_ns {
                self.saved_ns.push_back(at_ns);
            }
        }
    }

    /// What a frame is planned to take, from its ticket until it is finished;
    /// `None` before the first one was.
    pub fn needs_ns(&self) -> Option<u64> {
        self.took.high(EXCEPTIONS)
    }

    /// Refreshes from the one at which a program gets a ticket to the one its
    /// frame is for, as planned the last time.
    pub fn ahead(&self) -> u32 {
        self.ahead
    }

    /// The refresh a frame is planned for.
    pub fn planned_for(&self, frame: u64) -> Option<u64> {
        self.find(frame).map(|issued| issued.vsync_ns)
    }

    /// Whether a frame got a ticket for the refresh `vsync_ns` or one before.
    pub fn was_for(&self, frame: u64, vsync_ns: u64, refresh_ns: u64) -> bool {
        self.find(frame).is_some() && self.is_for(frame, vsync_ns, refresh_ns)
    }

    /// Whether a finished frame may be shown at the refresh `vsync_ns`, or is
    /// one for a later refresh.
    pub fn is_for(&self, frame: u64, vsync_ns: u64, refresh_ns: u64) -> bool {
        self.find(frame).is_none_or(|issued| issued.vsync_ns <= vsync_ns + refresh_ns / 2)
    }

    /// Plan the next frame.  `picked_up_ns` says when frames for a refresh
    /// that many after the current one are picked up, and `period_ns` how far
    /// apart the program's frames are.  `again`: the program hasn't begun the
    /// frame that was planned before, and that one's refresh is lost.
    pub fn choose(&mut self, now_ns: u64, period_ns: u64, again: bool, picked_up_ns: impl Fn(u32) -> u64) -> Plan {
        (self.picked_up_ns, self.apart_ns) = (picked_up_ns(0), picked_up_ns(1).saturating_sub(picked_up_ns(0)));
        self.late_ns = now_ns.saturating_sub(self.picked_up_ns);
        self.held_ns = 0;
        let at_once = |ahead| Plan { ahead, begins_ns: now_ns };
        let (Some(needs), Some(ended), Some(usual)) = (self.needs_ns(), self.ended.high(EXCEPTIONS), self.took.middle()) else {
            return at_once(self.ahead);
        };
        let ready = picked_up_ns(0) + ended + MARGIN_NS;
        self.settle(now_ns, |ahead, left_ns| picked_up_ns(ahead) >= ready + left_ns);
        // A ticket that is so late that not even the usual frame would be in
        // time is for a later refresh, but only this one.
        // One that has lost its refresh already gets the first one it can still
        // reach: with all the time a plan leaves, the refresh in between would
        // have no frame either.
        let from = if again && !self.has_own_rhythm() { 1 } else { self.ahead };
        let ahead = Self::in_time(from, now_ns, usual, &picked_up_ns);
        // With a frame for the very next refresh, the time that is left helps
        // against hitches and costs nothing.
        let Some(busy) = self.busy.high(EXCEPTIONS).filter(|_| ahead > 1) else { return at_once(ahead) };
        let left_over = picked_up_ns(ahead).saturating_sub(now_ns + needs + LATER_MARGIN_NS);
        // Whoever is behind has to be able to catch up.  The refresh that was
        // added for frames that begin late isn't there to be waited away.
        let room_ns = if self.least > 1 { period_ns.min(self.apart_ns) } else { period_ns };
        let bearable = room_ns.saturating_sub(busy + LATER_MARGIN_NS);
        let wait = left_over.min(bearable);
        if wait < LEAST_WAIT_NS {
            return at_once(ahead);
        }
        self.held_ns = wait;
        Plan { ahead, begins_ns: now_ns + wait }
    }

    /// Decide how far ahead frames are planned from now on.  `fits` says
    /// whether a frame for a refresh that many ahead is ready so long before it
    /// is picked up.
    fn settle(&mut self, now_ns: u64, fits: impl Fn(u32, u64) -> bool) {
        while self.saved_ns.front().is_some_and(|at_ns| now_ns.saturating_sub(*at_ns) > SAVED_WITHIN_NS) {
            self.saved_ns.pop_front();
        }
        let lately = self.saved_ns.iter().rev().take_while(|at_ns| now_ns.saturating_sub(**at_ns) < SAVED_WITHIN_NS / 2).count();
        self.least = match lately {
            0..=FEW_SAVED => 1,
            _ if self.saved_ns.len() >= MANY_SAVED => 2,
            _ => self.least,
        };
        let least = (self.least..MOST_AHEAD).find(|ahead| fits(*ahead, 0)).unwrap_or(MOST_AHEAD);
        if least > self.ahead {
            let mistake = self.came_back_ns.is_some_and(|at_ns| now_ns.saturating_sub(at_ns) < RELAPSE_NS);
            self.relapses = if mistake { (self.relapses + 1).min(MOST_RELAPSES) } else { 0 };
            self.ahead = least;
            self.nearer = [None; BOLDER.len()];
            return;
        }
        let mut chosen = None;
        for (nearer, bolder) in self.nearer.iter_mut().zip(&BOLDER) {
            let fitting = (self.least..self.ahead).find(|ahead| fits(*ahead, bolder.left_ns));
            *nearer = fitting.map(|ahead| match *nearer {
                Some(known) => Nearer { ahead: ahead.max(known.ahead), ..known },
                None => Nearer { ahead, since_ns: now_ns },
            });
            let long_enough = |nearer: &Nearer| now_ns.saturating_sub(nearer.since_ns) >= bolder.for_ns << self.relapses;
            chosen = chosen.or(nearer.filter(long_enough));
        }
        if let Some(Nearer { ahead, .. }) = chosen {
            self.ahead = ahead;
            self.came_back_ns = Some(now_ns);
            self.nearer = [None; BOLDER.len()];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: u64 = 11_111_111;
    const LEAD: u64 = 2_000_000;

    /// Run a program that needs `processor` and `card` nanoseconds for a
    /// frame, from where it was, and return the last plan, with the wait in place
    /// of the time.
    fn run(pacing: &mut Pacing, processor: u64, card: impl Fn(u64) -> u64, frames: u64) -> (u32, u64) {
        let mut last = (0, 0);
        let before = pacing.issued.iter().map(|issued| issued.frame).max().unwrap_or(0);
        for frame in before + 1..=before + frames {
            // Tickets come a moment after the compositor has started.
            let vsync = frame * REFRESH;
            let now = vsync - LEAD + 700_000;
            let plan = pacing.choose(now, REFRESH, false, |k| vsync + u64::from(k) * REFRESH - LEAD);
            let begins = plan.begins_ns;
            pacing.issued(frame, begins, vsync + u64::from(plan.ahead) * REFRESH, true);
            pacing.handed_over(frame, begins + processor);
            pacing.finished(frame, begins + processor + card(frame));
            last = (plan.ahead, begins - now);
        }
        last
    }

    fn ahead(pacing: &mut Pacing, took: u64) -> u32 {
        run(pacing, 1_000_000, |_| took - 1_000_000, 200).0
    }

    #[test]
    fn a_fast_program_draws_for_the_next_refresh_and_begins_at_once() {
        assert_eq!(run(&mut Pacing::default(), 2_000_000, |_| 4_000_000, 100), (1, 0));
    }

    #[test]
    fn a_slower_one_draws_for_a_later_refresh_from_the_start() {
        let mut pacing = Pacing::default();
        assert_eq!(ahead(&mut pacing, 15_000_000), 2);
        assert_eq!(ahead(&mut pacing, 28_000_000), 3);
        // However slow it is, a pose can't be predicted any farther.
        assert_eq!(ahead(&mut pacing, 300_000_000), MOST_AHEAD);
        assert_eq!(ahead(&mut pacing, 5_000_000), 1);
    }

    #[test]
    fn it_begins_as_late_as_it_can() {
        // Two refreshes and what is left of this one are 21.5 ms.
        let (ahead, wait) = run(&mut Pacing::default(), 4_000_000, |_| 9_000_000, 100);
        assert_eq!((ahead, wait), (2, 2 * REFRESH - 700_000 - 13_000_000 - LATER_MARGIN_NS).min((2, REFRESH - 4_000_000 - LATER_MARGIN_NS)));
        // One that is busy for nearly a whole refresh couldn't catch up.
        assert_eq!(run(&mut Pacing::default(), 10_500_000, |_| 2_500_000, 100), (2, 0));
    }

    #[test]
    fn a_hitch_now_and_then_changes_nothing_but_more_of_them_do() {
        let every = |n: u64| run(&mut Pacing::default(), 1_000_000, |frame| if frame % n == 0 { 29_000_000 } else { 5_000_000 }, 400);
        assert_eq!(every(90), (1, 0));
        // One in ten is a refresh without a new frame nine times a second.
        assert_eq!(every(10).0, 3);
    }

    #[test]
    fn a_program_at_the_limit_does_not_go_back_and_forth() {
        let mut pacing = Pacing::default();
        // From ticket to pick-up there are 10.4 ms.  10.2 are too many.
        assert_eq!(ahead(&mut pacing, 10_200_000), 2);
        // 9.5 would fit, but not comfortably.
        assert_eq!(ahead(&mut pacing, 9_500_000), 2);
        // 8.5 have to fit for longer than the two seconds of this.
        assert_eq!(ahead(&mut pacing, 8_500_000), 2);
        assert_eq!(ahead(&mut pacing, 8_500_000), 1);
    }

    #[test]
    fn frames_that_often_just_miss_their_refresh_are_planned_for_a_later_one() {
        let every = |n: u64, card: u64| run(&mut Pacing::default(), 1_000_000, move |frame| if frame % n == 0 { card } else { 4_000_000 }, 1000).0;
        assert_eq!(every(50, 12_000_000), 2, "nearly two a second");
        assert_eq!(every(300, 12_000_000), 1, "one in three seconds isn't worth older pictures");
        assert_eq!(every(50, 30_000_000), 1, "and this wouldn't help");
    }

    /// Programs with frames of `short` nanoseconds and, for a while every few
    /// seconds, of `long` ones.  Returns how often another plan was made in five
    /// minutes.
    fn changes(short: u64, long: u64) -> u32 {
        let mut pacing = Pacing::default();
        let mut changes = 0;
        for i in 0..27_000u64 {
            let before = pacing.ahead;
            let vsync = (i + 1) * REFRESH;
            let now = vsync - LEAD + 700_000;
            let plan = pacing.choose(now, REFRESH, false, |k| vsync + u64::from(k) * REFRESH - LEAD);
            pacing.issued(i + 1, plan.begins_ns, vsync + u64::from(plan.ahead) * REFRESH, true);
            pacing.finished(i + 1, plan.begins_ns + if i % 450 < 45 { long } else { short });
            changes += u32::from(pacing.ahead != before);
        }
        changes
    }

    #[test]
    fn a_plan_that_was_wrong_again_and_again_is_made_less_and_less_often() {
        // Every five seconds there would be time for a return, and each costs a
        // refresh.
        let often = changes(5_000_000, 14_000_000);
        // It used to be 120 for both.
        assert!(often <= 12, "{often}");
        let at_the_limit = changes(8_500_000, 10_500_000);
        assert!(at_the_limit <= 4, "{at_the_limit}");
    }

    #[test]
    fn one_late_ticket_is_for_a_later_refresh_and_changes_nothing_else() {
        let mut pacing = Pacing::default();
        assert_eq!(ahead(&mut pacing, 7_000_000), 1);
        let vsync = 201 * REFRESH;
        let plan = |pacing: &mut Pacing, late: u64| pacing.choose(vsync - LEAD + late, REFRESH, false, |k| vsync + u64::from(k) * REFRESH - LEAD).ahead;
        assert_eq!(plan(&mut pacing, 3_500_000), 1, "it will most likely be in time");
        assert_eq!(plan(&mut pacing, 5_000_000), 2, "it can't be");
        assert_eq!((plan(&mut pacing, 700_000), pacing.ahead()), (1, 1));
    }

    #[test]
    fn a_frame_is_shown_at_its_refresh_and_not_before() {
        let mut pacing = Pacing::default();
        pacing.issued(5, 0, 3 * REFRESH, true);
        assert!(!pacing.is_for(5, 2 * REFRESH, REFRESH));
        // The clock may have learned something since.
        assert!(pacing.is_for(5, 3 * REFRESH - 90_000, REFRESH));
        assert!(pacing.is_for(5, 7 * REFRESH, REFRESH), "late is better than never");
        for unknown in [0, 6, 13, u64::MAX] {
            assert!(pacing.is_for(unknown, 0, REFRESH), "nobody planned frame {unknown}");
        }
    }

    #[test]
    fn frames_that_never_were_and_those_nobody_sees_do_not_count() {
        let mut pacing = Pacing::default();
        pacing.issued(5, 1000, 0, false);
        for frame in [5, 6, u64::MAX, 0] {
            pacing.handed_over(frame, 90_000_000);
            pacing.finished(frame, 90_000_000);
        }
        // Neither does a program that stood still in a debugger.
        pacing.issued(7, 1000, 0, true);
        pacing.finished(7, 60_000_000_000);
        assert!(pacing.took.is_empty() && pacing.busy.is_empty());
    }
}
