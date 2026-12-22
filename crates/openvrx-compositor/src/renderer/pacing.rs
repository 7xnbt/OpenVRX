//! For which refresh a program draws its next frame.
//!
//! A program gets its ticket right after the compositor has handed in its own
//! work for a refresh.  If its frame is ready before the compositor picks up
//! frames for the next one, it is shown there, and the head pose it was drawn
//! for is as new as it can be.  A program that needs longer is told so from
//! the start: it draws for a later refresh, instead of always being late for
//! the next one with a pose that was predicted for the wrong moment.  It still
//! gets a ticket per refresh, because most programs compute one frame while
//! the graphics card draws the one before.

use crate::timing::Recent;

/// Farthest a frame is planned ahead, in refreshes.
const MOST_AHEAD: u32 = 4;
/// Time that has to be left between a finished frame and its pick-up.
const MARGIN_NS: u64 = 500_000;
/// What has to be left in addition before a frame is planned for an earlier
/// refresh than the last ones, so that it doesn't go back and forth.
const BOLDER_NS: u64 = 1_000_000;
/// Frames that are remembered until they are finished.
const REMEMBERED: usize = 8;
/// One frame in this many may take longer than planned.
const EXCEPTIONS: f32 = 0.1;
/// Frames that took longer than this weren't drawn, the program was stuck.
const STUCK_NS: u64 = 500_000_000;

#[derive(Debug, Clone, Copy, Default)]
struct Issued {
    frame: u64,
    at_ns: u64,
    should_render: bool,
}

/// What is known about a program's speed.
#[derive(Debug, Clone)]
pub struct Pacing {
    issued: [Issued; REMEMBERED],
    /// From the ticket to the finished frame.
    took: Recent,
    ahead: u32,
}

impl Default for Pacing {
    fn default() -> Self {
        Self { issued: [Issued::default(); REMEMBERED], took: Recent::new(64), ahead: 1 }
    }
}

impl Pacing {
    /// The ticket for a frame was issued, or brought up to date.
    pub fn issued(&mut self, frame: u64, at_ns: u64, should_render: bool) {
        self.issued[frame as usize % REMEMBERED] = Issued { frame, at_ns, should_render };
    }

    /// The graphics card has finished the frame of a ticket.
    pub fn finished(&mut self, frame: u64, at_ns: u64) {
        let issued = self.issued[frame as usize % REMEMBERED];
        let took = at_ns.saturating_sub(issued.at_ns);
        // The program names the frame, so it may be one that never was.
        if frame != 0 && issued.frame == frame && issued.should_render && took < STUCK_NS {
            self.took.push(took);
        }
    }

    /// Choose how many refreshes after the current one the next frame is
    /// shown.  `picked_up_ns` says when frames for a refresh that far ahead
    /// are picked up.
    pub fn choose(&mut self, now_ns: u64, picked_up_ns: impl Fn(u32) -> u64) -> u32 {
        let Some(needs) = self.took.high(EXCEPTIONS) else { return self.ahead };
        let ready = now_ns + needs + MARGIN_NS;
        let fits = |ahead: u32| picked_up_ns(ahead) >= if ahead < self.ahead { ready + BOLDER_NS } else { ready };
        self.ahead = (1..=MOST_AHEAD).find(|ahead| fits(*ahead)).unwrap_or(MOST_AHEAD);
        self.ahead
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: u64 = 11_111_111;
    const LEAD: u64 = 2_000_000;

    /// Run a program that needs `work_ns` for a frame and return how far
    /// ahead its frames are planned in the end.
    fn run(pacing: &mut Pacing, work_ns: impl Fn(u64) -> u64, frames: u64) -> u32 {
        let mut ahead = 0;
        for frame in 1..=frames {
            // Tickets come a moment after the compositor has started.
            let vsync = frame * REFRESH;
            let now = vsync - LEAD + 700_000;
            ahead = pacing.choose(now, |k| vsync + u64::from(k) * REFRESH - LEAD);
            pacing.issued(frame, now, true);
            pacing.finished(frame, now + work_ns(frame));
        }
        ahead
    }

    #[test]
    fn a_fast_program_draws_for_the_next_refresh() {
        assert_eq!(run(&mut Pacing::default(), |_| 6_000_000, 100), 1);
    }

    #[test]
    fn a_slower_one_draws_for_a_later_refresh_from_the_start() {
        let mut pacing = Pacing::default();
        assert_eq!(run(&mut pacing, |_| 15_000_000, 100), 2);
        assert_eq!(run(&mut pacing, |_| 28_000_000, 200), 3);
        // However slow it is, a pose can't be predicted any farther.
        assert_eq!(run(&mut pacing, |_| 300_000_000, 200), MOST_AHEAD);
        assert_eq!(run(&mut pacing, |_| 5_000_000, 200), 1);
    }

    #[test]
    fn a_few_slow_frames_change_nothing() {
        assert_eq!(run(&mut Pacing::default(), |frame| if frame % 20 == 0 { 30_000_000 } else { 6_000_000 }, 300), 1);
    }

    #[test]
    fn a_program_at_the_limit_does_not_go_back_and_forth() {
        let mut pacing = Pacing::default();
        // From ticket to pick-up there are 10.4 ms.  10.2 are too many.
        assert_eq!(run(&mut pacing, |_| 10_200_000, 100), 2);
        // 9.5 would fit, but not comfortably.
        assert_eq!(run(&mut pacing, |_| 9_500_000, 200), 2);
        assert_eq!(run(&mut pacing, |_| 8_500_000, 200), 1);
    }

    #[test]
    fn frames_that_never_were_and_those_nobody_sees_do_not_count() {
        let mut pacing = Pacing::default();
        pacing.issued(5, 1000, false);
        pacing.finished(5, 90_000_000);
        pacing.finished(6, 90_000_000);
        pacing.finished(u64::MAX, 90_000_000);
        pacing.finished(0, 90_000_000);
        assert!(pacing.took.is_empty());
        // Neither does a program that stood still in a debugger.
        pacing.issued(7, 1000, true);
        pacing.finished(7, 60_000_000_000);
        assert!(pacing.took.is_empty());
    }
}
