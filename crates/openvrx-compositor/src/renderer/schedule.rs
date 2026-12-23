//! Which refresh the frame loop works for, and when it starts.

use crate::timing::{Vsync, VsyncClock, WakeBudget};

/// Time between two refreshes while there is no display: programs still need
/// a rhythm.
pub const DEFAULT_REFRESH_NS: u64 = 1_000_000_000 / 90;

/// The next thing to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    /// The refresh to draw for.
    pub vsync: Vsync,
    /// When to start.
    pub start_ns: u64,
    /// Refreshes that were skipped because it was too late for them.
    pub skipped: u32,
}

/// The loop's timetable.
pub struct Schedule {
    clock: VsyncClock,
    budget: WakeBudget,
    refresh_ns: u64,
    last: Vsync,
    /// Pictures the output can have on their way at the same time.
    deepest: u32,
}

impl Schedule {
    /// Begin at `now_ns`, without a display.
    pub fn new(now_ns: u64) -> Self {
        Self {
            clock: VsyncClock::new(DEFAULT_REFRESH_NS, 1, now_ns),
            budget: WakeBudget::new(1),
            refresh_ns: DEFAULT_REFRESH_NS,
            last: Vsync { index: 1, time_ns: now_ns },
            deepest: 1,
        }
    }

    /// The display refreshes every `refresh_ns`.  Numbers go on from the
    /// refreshes so far.
    pub fn set_refresh(&mut self, refresh_ns: u64) {
        // Beyond these limits it isn't a display but a mistake, and the loop
        // would spin or stand still.
        let refresh_ns = refresh_ns.clamp(1_000_000, 200_000_000);
        if refresh_ns != self.refresh_ns {
            self.refresh_ns = refresh_ns;
            self.restart();
        }
    }

    /// Pictures go to another display, which can have `deepest` of them on
    /// their way at the same time.
    pub fn move_to(&mut self, deepest: u32) {
        self.deepest = deepest;
        self.restart();
    }

    /// Forget the rhythm so far: another display has another one.
    fn restart(&mut self) {
        self.clock = VsyncClock::new(self.refresh_ns, self.last.index, self.last.time_ns);
        self.budget = WakeBudget::new(self.deepest);
    }

    /// There was nothing to do for a while; that doesn't count as skipped.
    pub fn resume(&mut self, now_ns: u64) {
        let next = self.clock.next_after(now_ns);
        self.last = Vsync { index: next.index.saturating_sub(1), time_ns: next.time_ns.saturating_sub(self.clock.period_ns()) };
    }

    /// Time between two refreshes, as measured.
    pub fn period_ns(&self) -> u64 {
        self.clock.period_ns()
    }

    /// How long before a refresh the loop starts.
    pub fn lead_ns(&self) -> u64 {
        self.budget.lead_ns(self.clock.period_ns())
    }

    /// Pictures that may be on their way to the display at the same time: one,
    /// or two while the graphics card is too busy to get one there within a
    /// refresh.
    pub fn pictures_under_way(&self) -> u32 {
        self.budget.pictures_under_way(self.clock.period_ns())
    }

    /// The last refresh there has been, seen from `vsync`, which is still to
    /// come.
    pub fn before(&self, vsync: Vsync, now_ns: u64) -> Vsync {
        let period = self.clock.period_ns().max(1);
        // Pictures can be begun more than one refresh ahead.
        let steps = (vsync.time_ns.saturating_sub(now_ns) / period + 1).min(vsync.index);
        Vsync { index: vsync.index - steps, time_ns: vsync.time_ns.saturating_sub(steps * period) }
    }

    /// What the display has reported: a refresh at this time.
    pub fn observe(&mut self, vsync_ns: u64) {
        self.clock.observe(vsync_ns);
    }

    /// What was learned about how long the work takes.
    pub fn budget(&mut self) -> &mut WakeBudget {
        &mut self.budget
    }

    /// The refresh after the last one, or if it is too late for that, the
    /// first one that can still be reached.
    pub fn next(&mut self, now_ns: u64) -> Turn {
        self.budget.settle(self.clock.period_ns());
        let lead = self.lead_ns();
        // Any later, and the picture would come too late and take the place of
        // the next one.
        let earliest = now_ns + self.budget.least_ns(self.clock.period_ns());
        let mut vsync = self.clock.following(self.last);
        if vsync.time_ns < earliest {
            vsync = self.clock.next_after(earliest);
        }
        vsync.index = vsync.index.max(self.last.index + 1);
        let skipped = (vsync.index - self.last.index - 1).min(u64::from(u32::MAX)) as u32;
        self.last = vsync;
        Turn { vsync, start_ns: vsync.time_ns.saturating_sub(lead), skipped }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn it_takes_every_refresh_in_turn() {
        let mut schedule = Schedule::new(1_000 * MS);
        schedule.set_refresh(10 * MS);
        let first = schedule.next(1_000 * MS);
        assert_eq!((first.vsync.time_ns, first.skipped), (1_010 * MS, 0));
        assert_eq!(first.start_ns, 1_010 * MS - schedule.lead_ns());
        let second = schedule.next(first.vsync.time_ns - 2 * MS);
        assert_eq!((second.vsync.index, second.vsync.time_ns), (first.vsync.index + 1, 1_020 * MS));
    }

    #[test]
    fn what_cannot_be_reached_is_skipped_and_counted() {
        let mut schedule = Schedule::new(1_000 * MS);
        schedule.set_refresh(10 * MS);
        let first = schedule.next(1_000 * MS);
        let late = schedule.next(1_045 * MS);
        assert_eq!((late.vsync.time_ns, late.skipped), (1_050 * MS, 3));
        assert_eq!(late.vsync.index, first.vsync.index + 4);
        // A moment before a refresh is too late for it as well.
        assert_eq!(schedule.next(1_060 * MS - 100_000).vsync.time_ns, 1_070 * MS);
    }

    #[test]
    fn a_rest_is_not_counted() {
        let mut schedule = Schedule::new(1_000 * MS);
        schedule.next(1_000 * MS);
        schedule.resume(9_000 * MS);
        let turn = schedule.next(9_000 * MS);
        assert_eq!(turn.skipped, 0);
        assert!(turn.vsync.time_ns > 9_000 * MS && turn.vsync.time_ns < 9_020 * MS);
    }

    #[test]
    fn numbers_never_go_back() {
        let mut schedule = Schedule::new(1_000 * MS);
        let mut last = 0;
        for i in 0..400u64 {
            match i {
                100 => schedule.set_refresh(8_333_333),
                200 => schedule.set_refresh(0),
                300 => schedule.set_refresh(u64::MAX),
                _ => {}
            }
            // Reports that jump about.
            schedule.observe(1_000 * MS + i * 7_654_321);
            let turn = schedule.next(schedule.last.time_ns.saturating_sub(MS));
            assert!(turn.vsync.index > last, "refresh {i}");
            last = turn.vsync.index;
        }
    }
}
