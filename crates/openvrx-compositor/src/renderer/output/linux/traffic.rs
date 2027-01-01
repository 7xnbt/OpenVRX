//! What is known about the pictures on their way to a display whose driver
//! shows one after the other.
//!
//! The rules about being late, and about leaving a picture out, are those of
//! [`Queue`], as on Windows.  This adds what Linux doesn't say: which picture a
//! refresh has shown, or how many refreshes there were.

use std::collections::VecDeque;

use crate::renderer::output::queue::Queue;
use crate::renderer::output::way::Way;
use crate::renderer::output::Feedback;
use crate::timing::Vsync;

/// Without a refresh for this long, the display is off or gone.
pub const SILENCE_NS: u64 = 1_000_000_000;
/// A picture that was finished later than this before a refresh came too late
/// for it: the display's driver has to hand it on first.  When this is wrong
/// once, a picture is left out for nothing.  The other way round every picture
/// would come a refresh later from then on, and nobody would notice.
const MARGIN_NS: u64 = 500_000;

/// How much later than planned pictures appear, in refreshes.
pub enum Behind {
    /// Always this much.
    Fixed(u32),
    /// The desktop is in between, and has ways of its own.
    Learned(Way),
}

/// The pictures between the compositor and the display.
pub struct Traffic {
    queue: Queue,
    /// Time between two refreshes, as the display's mode says.
    period_ns: u64,
    behind: Behind,
    /// The refreshes the last pictures were planned for.
    planned: VecDeque<(u64, u64)>,
    /// Pictures that the graphics card has finished, and when.
    finished: VecDeque<(u64, u64)>,
    /// The last picture that was handed over, and the last that has appeared.
    given: u64,
    landed: u64,
    /// The display was heard of, or nothing was expected of it.
    heard_ns: u64,
    /// When the last picture was handed over.
    gave_ns: u64,
}

impl Traffic {
    pub fn new(period_ns: u64, behind: Behind, now_ns: u64) -> Self {
        Self {
            queue: Queue::default(),
            period_ns: period_ns.max(1),
            behind,
            planned: VecDeque::new(),
            finished: VecDeque::new(),
            given: 0,
            landed: 0,
            heard_ns: now_ns,
            gave_ns: now_ns,
        }
    }

    /// Refreshes by which every picture appears later than planned.
    pub fn behind(&self) -> u32 {
        match &self.behind {
            Behind::Fixed(refreshes) => *refreshes,
            Behind::Learned(way) => way.usual(),
        }
    }

    /// The refresh a picture for this one really appears at.
    fn appears_ns(&self, vsync: Vsync) -> u64 {
        vsync.time_ns + u64::from(self.behind()) * self.period_ns
    }

    /// Another picture may set out for this refresh.
    pub fn has_room(&self, under_way: u32, vsync: Vsync) -> bool {
        self.queue.has_room(under_way + self.behind(), self.appears_ns(vsync))
    }

    /// A picture is handed over.
    pub fn give(&mut self, number: u64, vsync: Vsync, now_ns: u64) {
        // The compositor may have had nothing to show for a while.
        if self.given == self.landed || now_ns.saturating_sub(self.gave_ns) > SILENCE_NS / 2 {
            self.heard_ns = self.heard_ns.max(now_ns);
        }
        self.gave_ns = now_ns;
        self.given = number;
        self.planned.push_back((number, vsync.time_ns));
        self.queue.hand_over(number, self.appears_ns(vsync));
    }

    /// The display's driver took it, in a call between these times.
    pub fn given(&mut self, number: u64, begun_ns: u64, returned_ns: u64) {
        self.queue.given(number, begun_ns, returned_ns, self.queue.last_ns());
    }

    /// The graphics card has finished a picture.
    pub fn finish(&mut self, number: u64, at_ns: u64) {
        self.finished.push_back((number, at_ns));
    }

    /// The picture that the display has to show next, if it was given one.
    pub fn awaited(&self) -> Option<u64> {
        (self.landed < self.given).then_some(self.landed + 1)
    }

    /// The last picture that was handed over.
    pub fn last_given(&self) -> u64 {
        self.given
    }

    /// Refreshes since the last one that is known of.
    fn count(&self, at_ns: u64) -> u32 {
        let last_ns = self.queue.last_ns();
        if last_ns == 0 {
            return 1;
        }
        let refreshes = (at_ns.saturating_sub(last_ns) + self.period_ns / 2) / self.period_ns;
        refreshes.clamp(1, u64::from(u32::MAX)) as u32
    }

    /// The display starts over.  Nobody says with which picture: it shows them
    /// in order, one at a refresh, as soon as they are finished.
    pub fn refresh(&mut self, at_ns: u64) {
        let count = self.count(at_ns);
        for _ in 0..count {
            let next = self.landed + 1;
            let in_time = |&(number, finished_ns): &(u64, u64)| number == next && finished_ns + MARGIN_NS <= at_ns;
            if next > self.given || !self.finished.iter().any(in_time) {
                break;
            }
            self.landed = next;
        }
        self.heard(at_ns, count);
    }

    /// The display shows this picture since then.
    pub fn show(&mut self, number: u64, at_ns: u64) {
        let count = self.count(at_ns);
        self.landed = self.landed.max(number.min(self.given));
        self.heard(at_ns, count);
    }

    /// The display has let go of everything before this picture, and doesn't say
    /// when.  It is there, but tells nothing about its refreshes.
    pub fn let_go(&mut self, number: u64, now_ns: u64) {
        self.heard_ns = now_ns;
        self.landed = self.landed.max(number.min(self.given));
        self.planned.retain(|(number, _)| *number > self.landed);
        self.finished.retain(|(number, _)| *number > self.landed);
        self.queue.forget(self.landed);
    }

    fn heard(&mut self, at_ns: u64, count: u32) {
        self.heard_ns = at_ns;
        while let Some(&(number, planned_ns)) = self.planned.front().filter(|(number, _)| *number <= self.landed) {
            self.planned.pop_front();
            if let Behind::Learned(way) = &mut self.behind {
                if number == self.landed {
                    way.took(planned_ns, at_ns, self.period_ns);
                }
            }
        }
        self.finished.retain(|(number, _)| *number > self.landed);
        self.queue.refresh(at_ns, count, self.landed);
    }

    /// The display has said nothing for too long.  One that only speaks of
    /// pictures has to be waiting for one, which it was given lately.
    pub fn is_silent(&self, now_ns: u64, only_of_pictures: bool) -> bool {
        let expected = !only_of_pictures || (self.awaited().is_some() && now_ns.saturating_sub(self.gave_ns) <= 3 * SILENCE_NS);
        expected && now_ns.saturating_sub(self.heard_ns) > SILENCE_NS
    }

    /// What there is to say since the last report.
    pub fn feedback(&mut self, way_ns: Option<u64>) -> Option<Feedback> {
        let behind = self.behind();
        self.queue.feedback(way_ns).map(|feedback| Feedback { behind, ..feedback })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: u64 = 10_000_000;

    fn vsync(index: u64) -> Vsync {
        Vsync { index, time_ns: index * PERIOD }
    }

    fn traffic(behind: Behind) -> Traffic {
        Traffic::new(PERIOD, behind, 0)
    }

    #[test]
    fn a_refresh_shows_the_next_picture_that_was_finished_in_time() {
        let mut traffic = traffic(Behind::Fixed(0));
        traffic.refresh(10 * PERIOD);
        traffic.refresh(11 * PERIOD);
        for number in 1..=2 {
            traffic.give(number, vsync(11 + number), 11 * PERIOD);
            traffic.finish(number, 11 * PERIOD + number);
        }
        assert_eq!(traffic.awaited(), Some(1));
        traffic.refresh(12 * PERIOD);
        assert_eq!(traffic.awaited(), Some(2), "one at a refresh");
        let report = traffic.feedback(None).expect("there were refreshes");
        assert_eq!((report.vsync_ns, report.late, report.mistimed, report.behind), (Some(12 * PERIOD), false, 0, 0));
        traffic.refresh(13 * PERIOD);
        assert_eq!(traffic.awaited(), None);
        // This one is finished a moment before its refresh.
        traffic.give(3, vsync(14), 13 * PERIOD);
        traffic.finish(3, 14 * PERIOD - MARGIN_NS / 2);
        traffic.refresh(14 * PERIOD);
        assert_eq!(traffic.awaited(), Some(3));
        assert!(traffic.feedback(None).expect("there were refreshes").late);
        assert!(!traffic.has_room(1, vsync(15)), "the late one is still on its way");
        traffic.refresh(15 * PERIOD);
        assert_eq!((traffic.awaited(), traffic.feedback(None).map(|f| f.mistimed)), (None, Some(1)));
        assert!(traffic.has_room(1, vsync(16)));
    }

    #[test]
    fn refreshes_that_nobody_told_of_are_counted() {
        let mut traffic = traffic(Behind::Fixed(0));
        for number in 1..=3 {
            traffic.give(number, vsync(number), 0);
            traffic.show(number, number * PERIOD + number * 1000);
        }
        assert_eq!(traffic.feedback(None).and_then(|f| f.repeated), Some(0));
        // Two pictures were left out.
        traffic.give(4, vsync(6), 3 * PERIOD);
        traffic.show(4, 6 * PERIOD);
        let report = traffic.feedback(None).expect("it was shown");
        assert_eq!((report.repeated, report.late, report.mistimed), (Some(2), false, 0));
        // A number that was never given isn't believed.
        traffic.show(9, 7 * PERIOD);
        assert_eq!((traffic.awaited(), traffic.last_given()), (None, 4));
    }

    #[test]
    fn a_desktop_that_takes_longer_makes_no_picture_late() {
        let mut traffic = traffic(Behind::Learned(Way::new()));
        let mut late = 0;
        for number in 1..=200 {
            traffic.give(number, vsync(number), (number - 1) * PERIOD);
            if number > 2 {
                traffic.show(number - 2, number * PERIOD);
            }
            let reported = traffic.feedback(None).is_some_and(|f| f.late);
            late += u32::from(number > 50 && reported);
        }
        assert_eq!((traffic.behind(), late), (2, 0));
        assert!(traffic.has_room(1, vsync(201)), "two are always on their way");
        traffic.give(201, vsync(201), 200 * PERIOD);
        assert!(!traffic.has_room(1, vsync(202)), "a refresh has to show one of them first");
        traffic.show(199, 201 * PERIOD);
        assert!(traffic.has_room(1, vsync(202)));
    }

    #[test]
    fn a_display_that_tells_nothing_about_refreshes_is_still_there() {
        let mut traffic = traffic(Behind::Fixed(0));
        let mut now = 0;
        for number in 1..=500 {
            now += PERIOD;
            traffic.give(number, vsync(number), now);
            traffic.finish(number, now);
            traffic.let_go(number, now);
            assert!(!traffic.is_silent(now + 1, true) && traffic.feedback(None).is_none());
            assert!(traffic.has_room(1, vsync(number + 1)));
        }
        assert_eq!((traffic.awaited(), traffic.planned.len(), traffic.finished.len()), (None, 0, 0));
    }

    #[test]
    fn silence_counts_only_when_something_should_be_heard() {
        let mut traffic = traffic(Behind::Fixed(0));
        assert!(!traffic.is_silent(SILENCE_NS, false));
        assert!(traffic.is_silent(SILENCE_NS + 1, false));
        assert!(!traffic.is_silent(100 * SILENCE_NS, true), "it was given nothing to speak of");
        traffic.give(1, vsync(1), 100 * SILENCE_NS);
        assert!(!traffic.is_silent(101 * SILENCE_NS, true));
        assert!(traffic.is_silent(101 * SILENCE_NS + 1, true));
        traffic.show(1, 102 * SILENCE_NS);
        assert!(!traffic.is_silent(103 * SILENCE_NS, true));
        // After a long time without pictures, two are on their way at once.
        traffic.give(2, vsync(2), 200 * SILENCE_NS);
        traffic.give(3, vsync(3), 200 * SILENCE_NS);
        traffic.show(2, 200 * SILENCE_NS);
        assert!(!traffic.is_silent(300 * SILENCE_NS, true), "nobody drew meanwhile");
        traffic.give(4, vsync(4), 300 * SILENCE_NS);
        assert!(!traffic.is_silent(300 * SILENCE_NS, true));
        assert!(traffic.is_silent(301 * SILENCE_NS + 1, true));
    }
}
