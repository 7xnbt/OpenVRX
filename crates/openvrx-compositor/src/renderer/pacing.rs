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

use crate::timing::Recent;

/// Farthest a frame is planned ahead, in refreshes.
const MOST_AHEAD: u32 = 4;
/// Time that has to be left between a finished frame and its pick-up.
const MARGIN_NS: u64 = 500_000;
/// What has to be left in addition before a frame is planned for an earlier
/// refresh than the last ones, so that it doesn't go back and forth.
const BOLDER_NS: u64 = 1_000_000;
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
/// Frames that took longer than this weren't drawn, the program was stuck.
const STUCK_NS: u64 = 500_000_000;

#[derive(Debug, Clone, Copy, Default)]
struct Issued {
    frame: u64,
    at_ns: u64,
    /// The refresh it is planned for.
    vsync_ns: u64,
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
    /// From the ticket until the program had handed the frame over and could
    /// turn to the next one.
    busy: Recent,
    ahead: u32,
}

impl Default for Pacing {
    fn default() -> Self {
        Self { issued: [Issued::default(); REMEMBERED], took: Recent::new(SAMPLES), busy: Recent::new(SAMPLES), ahead: 1 }
    }
}

impl Pacing {
    /// The ticket for a frame that is shown at the refresh `vsync_ns` was
    /// issued, or brought up to date.
    pub fn issued(&mut self, frame: u64, at_ns: u64, vsync_ns: u64, should_render: bool) {
        self.issued[frame as usize % REMEMBERED] = Issued { frame, at_ns, vsync_ns, should_render };
    }

    /// What was planned for a frame.  The program names it, so it may be one
    /// that never was.
    fn find(&self, frame: u64) -> Option<&Issued> {
        Some(&self.issued[frame as usize % REMEMBERED]).filter(|issued| frame != 0 && issued.frame == frame)
    }

    /// How long ago a frame that counts got its ticket.
    fn since_ticket(&self, frame: u64, at_ns: u64) -> Option<u64> {
        let issued = self.find(frame).filter(|issued| issued.should_render)?;
        Some(at_ns.saturating_sub(issued.at_ns)).filter(|took| *took < STUCK_NS)
    }

    /// The program has handed over the frame of a ticket.
    pub fn handed_over(&mut self, frame: u64, at_ns: u64) {
        if let Some(busy) = self.since_ticket(frame, at_ns) {
            self.busy.push(busy);
        }
    }

    /// The graphics card has finished the frame of a ticket.
    pub fn finished(&mut self, frame: u64, at_ns: u64) {
        if let Some(took) = self.since_ticket(frame, at_ns) {
            self.took.push(took);
        }
    }

    /// Whether a finished frame may be shown at the refresh `vsync_ns`, or is
    /// one for a later refresh.
    pub fn is_for(&self, frame: u64, vsync_ns: u64, refresh_ns: u64) -> bool {
        self.find(frame).is_none_or(|issued| issued.vsync_ns <= vsync_ns + refresh_ns / 2)
    }

    /// Plan the next frame.  `picked_up_ns` says when frames for a refresh
    /// that many after the current one are picked up, and `period_ns` how far
    /// apart the program's frames are.
    pub fn choose(&mut self, now_ns: u64, period_ns: u64, picked_up_ns: impl Fn(u32) -> u64) -> Plan {
        let at_once = |ahead| Plan { ahead, begins_ns: now_ns };
        let Some(needs) = self.took.high(EXCEPTIONS) else { return at_once(self.ahead) };
        let ready = now_ns + needs + MARGIN_NS;
        let fits = |ahead: u32| picked_up_ns(ahead) >= if ahead < self.ahead { ready + BOLDER_NS } else { ready };
        self.ahead = (1..=MOST_AHEAD).find(|ahead| fits(*ahead)).unwrap_or(MOST_AHEAD);
        // With a frame for the very next refresh, the time that is left helps
        // against hitches and costs nothing.
        let Some(busy) = self.busy.high(EXCEPTIONS).filter(|_| self.ahead > 1) else { return at_once(self.ahead) };
        let left_over = picked_up_ns(self.ahead).saturating_sub(now_ns + needs + LATER_MARGIN_NS);
        // Whoever is behind has to be able to catch up.
        let bearable = period_ns.saturating_sub(busy + LATER_MARGIN_NS);
        let wait = left_over.min(bearable);
        if wait < LEAST_WAIT_NS { at_once(self.ahead) } else { Plan { ahead: self.ahead, begins_ns: now_ns + wait } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: u64 = 11_111_111;
    const LEAD: u64 = 2_000_000;

    /// Run a program that needs `processor` and `card` nanoseconds for a
    /// frame, and return the last plan, with the wait in place of the time.
    fn run(pacing: &mut Pacing, processor: u64, card: impl Fn(u64) -> u64, frames: u64) -> (u32, u64) {
        let mut last = (0, 0);
        for frame in 1..=frames {
            // Tickets come a moment after the compositor has started.
            let vsync = frame * REFRESH;
            let now = vsync - LEAD + 700_000;
            let plan = pacing.choose(now, REFRESH, |k| vsync + u64::from(k) * REFRESH - LEAD);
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
        assert_eq!(ahead(&mut pacing, 8_500_000), 1);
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
