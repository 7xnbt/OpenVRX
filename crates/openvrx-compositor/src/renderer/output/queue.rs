//! What is known about a panel's refreshes and the pictures on their way to it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

use openvrx_core::time::shared_now_ns;
use windows::Win32::Graphics::Direct3D11::ID3D11Fence;

use super::Feedback;
use crate::renderer::wait::{Precedence, Signal};
use crate::timing::Recent;

/// Longer than any time between two refreshes.
const MOST_PERIOD_NS: u64 = 50_000_000;
/// Refreshes that tell how long it is from one to the next.  Where a thread
/// notices them and is held up once, two of the times between them are wrong.
const PERIODS: usize = 9;

/// The refreshes, and the pictures that wait for theirs.
pub struct Queue {
    last_ns: u64,
    /// Times between the last ones, and the one in the middle; 0 before the
    /// second refresh.
    periods: Recent,
    period_ns: u64,
    /// There was a refresh since the last report.
    news: bool,
    /// The pictures that haven't been on the display yet: the number, and the
    /// refresh each is meant for.
    waiting: VecDeque<(u64, u64)>,
    late: bool,
    /// The display has shown one of these pictures.
    began: bool,
    /// Refreshes since the last report that showed the picture of the one
    /// before again.
    repeated: u32,
    /// Pictures since the last report that came onto the display at another
    /// refresh than theirs.
    mistimed: u32,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            last_ns: 0,
            periods: Recent::new(PERIODS),
            period_ns: 0,
            news: false,
            waiting: VecDeque::new(),
            late: false,
            began: false,
            repeated: 0,
            mistimed: 0,
        }
    }
}

impl Queue {
    /// The display starts over, for the `count`th time since the last call.
    /// `landed` is the last picture it has got.
    pub fn refresh(&mut self, now_ns: u64, count: u32, landed: u64) {
        if self.last_ns != 0 {
            self.periods.push((now_ns.saturating_sub(self.last_ns) / u64::from(count.max(1))).min(MOST_PERIOD_NS));
            self.period_ns = self.periods.middle().unwrap_or(0);
        }
        self.last_ns = now_ns;
        self.news = true;
        let mut newest = None;
        while let Some((_, planned_ns)) = self.waiting.front().copied().filter(|(number, _)| *number <= landed) {
            self.waiting.pop_front();
            newest = Some(planned_ns);
        }
        let is_new = newest.is_some();
        // If nobody looked for a while, it may have been any of the refreshes
        // since then.
        let first_ns = now_ns.saturating_sub(u64::from(count.saturating_sub(1)) * self.period_ns);
        let half = self.period_ns / 2;
        let elsewhere = newest.is_some_and(|planned| planned + half < first_ns || planned > now_ns + half);
        self.mistimed += u32::from(elsewhere && self.period_ns != 0);
        if self.began {
            self.repeated += count.saturating_sub(u32::from(is_new));
        }
        self.began |= is_new;
        // Not ready at the refresh it was drawn for.
        self.late |= self.waiting.front().is_some_and(|(_, planned_ns)| *planned_ns < now_ns + half);
    }

    /// The last refresh, 0 before the first one.
    pub fn last_ns(&self) -> u64 {
        self.last_ns
    }

    /// Another picture may set out for the refresh at `planned_ns` when `most`
    /// can be on their way at the same time.
    ///
    /// Behind a late one it would be late as well, and so would the next.  Then
    /// it is left out, and the one after it is on time again.  That can't be
    /// told from the number of pictures: the late one may have arrived a moment
    /// before this is asked.
    pub fn has_room(&self, most: u32, planned_ns: u64) -> bool {
        let before = self.waiting.len() as u64;
        // Each of those before it takes a refresh.
        let soonest_ns = self.last_ns + (before + 1) * self.period_ns;
        // With none before it, nothing gets better by leaving it out.
        before == 0 || (before < u64::from(most) && soonest_ns <= planned_ns + self.period_ns / 2)
    }

    /// This picture is the next one the display should get.  One before it
    /// would never be seen if this came first.
    pub fn is_next(&self, number: u64) -> bool {
        self.waiting.front().is_none_or(|(first, _)| *first >= number)
    }

    /// The display may get this picture at `now_ns`, to show it at the next
    /// refresh.  It is the next one, and it isn't meant for a later refresh:
    /// after one was left out, the next can be ready a whole refresh too early.
    pub fn is_due(&self, number: u64, now_ns: u64) -> bool {
        let too_early = |planned_ns: u64| planned_ns > now_ns.max(self.last_ns + self.period_ns) + self.period_ns / 2;
        // Before the second refresh nobody knows when the next one is.
        self.is_next(number) && (self.period_ns == 0 || !self.waiting.iter().any(|(waiting, planned)| *waiting == number && too_early(*planned)))
    }

    /// A picture sets out for the refresh at `planned_ns`.
    pub fn hand_over(&mut self, number: u64, planned_ns: u64) {
        // Its refresh has been already: it is shown at the next one.
        if planned_ns < self.last_ns + self.period_ns / 4 {
            self.late = true;
        }
        self.waiting.push_back((number, planned_ns));
    }

    /// What there is to say since the last report.  `way_ns`: how long the
    /// slowest picture took until it could be shown.
    pub fn feedback(&mut self, way_ns: Option<u64>) -> Option<Feedback> {
        std::mem::take(&mut self.news).then(|| Feedback {
            vsync_ns: Some(self.last_ns),
            late: std::mem::take(&mut self.late),
            behind: 0,
            way_ns,
            repeated: Some(std::mem::take(&mut self.repeated)),
            mistimed: std::mem::take(&mut self.mistimed),
        })
    }
}

/// The longest time something took since anybody asked.
#[derive(Clone, Default)]
pub struct Longest(Arc<AtomicU64>);

impl Longest {
    /// It took this long.
    pub fn note(&self, ns: u64) {
        self.0.fetch_max(ns.max(1), Ordering::Relaxed);
    }

    /// The longest since the last call, if there was any.
    pub fn take(&self) -> Option<u64> {
        Some(self.0.swap(0, Ordering::Relaxed)).filter(|ns| *ns != 0)
    }
}

/// Measures how long the graphics card takes until pictures are ready.  It
/// has a thread, which ends when this is dropped.
pub struct Stopwatch {
    handed: Sender<(u64, u64)>,
    longest: Longest,
}

impl Stopwatch {
    /// For pictures whose numbers this fence reaches when they are ready.
    pub fn new(fence: ID3D11Fence) -> std::io::Result<Self> {
        let (handed, pictures) = channel::<(u64, u64)>();
        let longest = Longest::default();
        let noted = longest.clone();
        std::thread::Builder::new().name("headset-pictures".into()).spawn(move || {
            let _precedence = Precedence::take();
            let done = match Signal::new() {
                Ok(done) => done,
                Err(error) => return tracing::warn!("nobody can tell when pictures are ready ({error}); some may come late"),
            };
            for (number, handed_ns) in pictures {
                // SAFETY: plain COM calls; the event exists as long as this
                // thread, which waits until the fence has used it or won't.
                let reached = unsafe {
                    if let Err(error) = fence.SetEventOnCompletion(number, done.handle()) {
                        return tracing::warn!("nobody can tell when pictures are ready any more: {error}");
                    }
                    done.wait(Some(Duration::from_secs(1)));
                    fence.GetCompletedValue()
                };
                // One that isn't ready by now tells nothing about the others.
                if reached >= number {
                    noted.note(shared_now_ns().saturating_sub(handed_ns));
                }
            }
        })?;
        Ok(Self { handed, longest })
    }

    /// The picture with this number is on its way to the card.
    pub fn start(&self, number: u64) {
        // The thread has said why if it has ended; pictures go on without it.
        let _ = self.handed.send((number, shared_now_ns()));
    }

    /// How long the slowest one took since the last call.
    pub fn take(&self) -> Option<u64> {
        self.longest.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use crate::renderer::schedule::Schedule;

    const MS: u64 = 1_000_000;

    #[test]
    fn pictures_at_another_refresh_than_theirs_are_counted() {
        let mut queue = Queue::default();
        let mistimed = |queue: &mut Queue| queue.feedback(None).expect("there was a refresh").mistimed;
        queue.refresh(90 * MS, 1, 0);
        queue.refresh(100 * MS, 1, 0);
        queue.hand_over(1, 110 * MS);
        queue.hand_over(2, 120 * MS);
        queue.refresh(110 * MS, 1, 0);
        assert_eq!(mistimed(&mut queue), 0, "it isn't on the display yet");
        // Both appear, each a refresh late.
        queue.refresh(120 * MS, 1, 1);
        assert_eq!(mistimed(&mut queue), 1);
        queue.refresh(130 * MS, 1, 2);
        assert_eq!(mistimed(&mut queue), 1);
        // One a refresh early.
        queue.hand_over(3, 150 * MS);
        queue.refresh(140 * MS, 1, 3);
        assert_eq!(mistimed(&mut queue), 1);
        // Refreshes are never quite when they were expected.
        queue.hand_over(4, 151 * MS);
        queue.refresh(150 * MS, 1, 4);
        assert_eq!(mistimed(&mut queue), 0);
        // Nobody looked at three refreshes; it was at one of them.
        queue.hand_over(5, 170 * MS);
        queue.refresh(180 * MS, 3, 5);
        assert_eq!(mistimed(&mut queue), 0);
    }

    #[test]
    fn a_picture_that_is_ready_too_early_waits_for_its_refresh() {
        let mut queue = Queue::default();
        queue.refresh(90 * MS, 1, 0);
        queue.refresh(100 * MS, 1, 0);
        // The one for 110 was left out.
        queue.hand_over(1, 120 * MS);
        assert!(queue.is_next(1) && !queue.is_due(1, 105 * MS));
        queue.refresh(110 * MS, 1, 0);
        assert!(queue.is_due(1, 110 * MS));
        // Those behind it wait for it, however late they are.
        queue.hand_over(2, 130 * MS);
        assert!(!queue.is_due(2, 200 * MS));
        // A display that says nothing for a while mustn't keep any back.
        assert!(queue.is_due(1, 125 * MS));
    }

    /// Whether the last picture was late, and refreshes that showed an old one.
    fn told(queue: &mut Queue) -> (bool, u32) {
        let feedback = queue.feedback(None).expect("there was a refresh");
        (feedback.late, feedback.repeated.expect("the panel tells"))
    }

    #[test]
    fn late_pictures_and_repeated_ones_are_noticed() {
        let mut queue = Queue::default();
        assert!(queue.has_room(1, 100 * MS) && queue.feedback(None).is_none());
        queue.refresh(100 * MS, 1, 0);
        assert_eq!(told(&mut queue), (false, 0), "there was nothing to repeat yet");
        queue.hand_over(1, 110 * MS);
        assert!(!queue.has_room(1, 120 * MS) && queue.has_room(2, 120 * MS));
        // Finished in time.
        queue.refresh(110 * MS, 1, 1);
        assert!(queue.has_room(1, 120 * MS));
        let expected = Feedback { vsync_ns: Some(110 * MS), way_ns: Some(3), repeated: Some(0), ..Feedback::default() };
        assert_eq!(queue.feedback(Some(3)), Some(expected));
        assert_eq!(queue.feedback(None), None);
        // Meant for the next but one, so the next may pass without it, but the
        // display shows the old one again.
        queue.hand_over(2, 130 * MS);
        queue.refresh(120 * MS, 1, 1);
        assert_eq!(told(&mut queue), (false, 1));
        // The card is too slow.
        queue.refresh(130 * MS, 1, 1);
        assert_eq!(told(&mut queue), (true, 1));
        assert!(!queue.has_room(1, 140 * MS));
        queue.refresh(140 * MS, 1, 2);
        assert_eq!((queue.has_room(1, 150 * MS), told(&mut queue)), (true, (false, 0)));
        // Nobody looked at two refreshes in between; one of the three had it.
        queue.hand_over(3, 150 * MS);
        queue.refresh(170 * MS, 3, 3);
        assert_eq!(told(&mut queue), (false, 2));
    }

    #[test]
    fn a_picture_that_comes_after_its_refresh_is_late() {
        let mut queue = Queue::default();
        queue.refresh(100 * MS, 1, 0);
        queue.refresh(110 * MS, 1, 0);
        // A little after the refresh it was for, which was not quite when it
        // was expected.
        queue.hand_over(1, 111 * MS);
        queue.refresh(120 * MS, 1, 1);
        assert_eq!(told(&mut queue), (true, 0));
        assert!(queue.has_room(1, 130 * MS));
        queue.hand_over(2, 130 * MS);
        queue.refresh(130 * MS, 1, 2);
        assert_eq!(told(&mut queue), (false, 0), "it counts once");
    }

    #[test]
    fn two_pictures_under_way_are_shown_one_after_the_other() {
        let mut queue = Queue::default();
        queue.refresh(100 * MS, 1, 0);
        queue.hand_over(1, 110 * MS);
        queue.hand_over(2, 120 * MS);
        assert!(!queue.has_room(2, 130 * MS));
        // The second one is ready early.  It mustn't take the first one's
        // place.
        assert!(queue.is_next(1) && !queue.is_next(2));
        queue.refresh(110 * MS, 1, 1);
        assert!(queue.is_next(2) && queue.has_room(2, 130 * MS));
        queue.refresh(120 * MS, 1, 2);
        assert_eq!(told(&mut queue), (false, 0));
    }

    #[test]
    fn behind_a_late_picture_is_no_room() {
        let mut queue = Queue::default();
        queue.refresh(90 * MS, 1, 0);
        queue.refresh(100 * MS, 1, 0);
        queue.hand_over(1, 110 * MS);
        queue.hand_over(2, 120 * MS);
        queue.refresh(110 * MS, 1, 0);
        // The first one is on the display a refresh late.  So is the second
        // one, and a third one would be.
        queue.refresh(120 * MS, 1, 1);
        assert!(!queue.has_room(2, 130 * MS));
        assert!(queue.has_room(2, 140 * MS));
        // With none in front it may always set out, however late it is.
        queue.refresh(130 * MS, 1, 2);
        assert!(queue.has_room(1, 90 * MS));
    }

    /// Windows' interface for headsets doesn't tell when a refresh was, only a
    /// thread that waits for it, and that can be held up.
    #[test]
    fn a_refresh_that_is_noticed_late_keeps_no_picture_back() {
        for refresh in [16_666_667, REFRESH, 8_333_333, 6_944_444] {
            for held_up in (0..refresh * 9 / 20).step_by(100_000) {
                let mut queue = Queue::default();
                (1..10).for_each(|n| queue.refresh(n * refresh, 1, 0));
                queue.refresh(10 * refresh + held_up, 1, 0);
                queue.hand_over(1, 12 * refresh);
                assert!(!queue.is_due(1, 10 * refresh + held_up), "{refresh}, {held_up}: it isn't its turn yet");
                queue.refresh(11 * refresh, 1, 0);
                assert!(queue.is_due(1, 11 * refresh), "{refresh}, {held_up}");
                assert!(queue.has_room(2, 13 * refresh), "{refresh}, {held_up}");
            }
        }
    }

    /// A panel and a graphics card that needs `way_ns` for a picture, in a time
    /// of their own.
    struct Bench {
        schedule: Schedule,
        queue: Queue,
        refresh_ns: u64,
        now_ns: u64,
        /// The next refresh.
        next_ns: u64,
        number: u64,
        /// Pictures the card works on, and when it is done with each.
        drawn: VecDeque<(u64, u64)>,
        given: u64,
        /// Processor time before the loop asks whether there is room.
        cpu_ns: u64,
    }

    /// What a stretch of refreshes was like.
    #[derive(Debug)]
    struct Stretch {
        /// Refreshes that showed an old picture.
        repeated: u32,
        /// Pictures at another refresh than theirs.
        mistimed: u32,
        /// How far ahead the last picture was begun.
        lead_ns: u64,
    }

    const REFRESH: u64 = 11_169_515;

    impl Bench {
        fn new(deepest: u32) -> Self {
            Self::at(deepest, REFRESH)
        }

        fn at(deepest: u32, refresh_ns: u64) -> Self {
            let now_ns = 1_000 * MS;
            let mut schedule = Schedule::new(now_ns);
            schedule.move_to(deepest);
            schedule.set_refresh(refresh_ns);
            Self { schedule, queue: Queue::default(), refresh_ns, now_ns, next_ns: now_ns + refresh_ns, number: 0, drawn: VecDeque::new(), given: 0, cpu_ns: 400_000 }
        }

        /// The panel gets the picture that is ready and next, as it does from
        /// the outputs' threads.
        fn give(&mut self, by_ns: u64) {
            let Some((number, done_ns)) = self.drawn.front().copied() else { return };
            if done_ns <= by_ns && self.queue.is_due(number, by_ns) {
                self.drawn.pop_front();
                self.given = number;
            }
        }

        fn pass_until(&mut self, time_ns: u64) {
            while self.next_ns <= time_ns {
                self.give(self.next_ns);
                self.queue.refresh(self.next_ns, 1, self.given);
                self.next_ns += self.refresh_ns;
            }
            self.give(time_ns);
            self.now_ns = time_ns;
        }

        /// Draw for so many refreshes.  Returns how many of them showed an old
        /// picture, and how far ahead the last one was begun.
        fn run(&mut self, refreshes: u64, way_ns: u64) -> (u32, u64) {
            let stretch = self.run_with(refreshes, |_| way_ns);
            (stretch.repeated, stretch.lead_ns)
        }

        /// The same with a way of its own for each picture.
        fn run_with(&mut self, refreshes: u64, way: impl Fn(u64) -> u64) -> Stretch {
            let (end_ns, mut repeated, mut mistimed, mut lead_ns) = (self.now_ns + refreshes * self.refresh_ns, 0, 0, 0);
            while self.now_ns < end_ns {
                let turn = self.schedule.next(self.now_ns);
                self.pass_until(turn.start_ns.max(self.now_ns));
                lead_ns = turn.vsync.time_ns - self.now_ns;
                // The outputs only ask when the picture is nearly drawn.
                self.pass_until(self.now_ns + self.cpu_ns);
                let has_room = self.queue.has_room(self.schedule.pictures_under_way(), turn.vsync.time_ns);
                self.schedule.budget().cpu_took(self.cpu_ns);
                if has_room {
                    self.number += 1;
                    let way_ns = way(self.number);
                    self.queue.hand_over(self.number, turn.vsync.time_ns);
                    self.drawn.push_back((self.number, self.now_ns + way_ns));
                    // As the outputs do, but known a little early.
                    self.schedule.budget().way_took(way_ns);
                }
                if let Some(feedback) = self.queue.feedback(None) {
                    self.schedule.observe(feedback.vsync_ns.expect("the panel tells"));
                    repeated += feedback.repeated.expect("the panel tells");
                    mistimed += feedback.mistimed;
                    if feedback.late {
                        self.schedule.budget().missed();
                    }
                }
            }
            Stretch { repeated, mistimed, lead_ns }
        }
    }

    /// With one picture at a time, a card that needs as long as a refresh for
    /// it shows every one of them twice, for as long as it is busy.
    #[test]
    fn every_refresh_has_a_new_picture_also_when_the_way_is_longer_than_one() {
        for way_ns in [10 * MS, 11 * MS, 14 * MS, 18 * MS] {
            let (one, _) = Bench::new(1).run(900, way_ns);
            assert!(one > 400, "{way_ns}: {one} of 900, so this shows nothing");
            let mut bench = Bench::new(2);
            bench.run(200, 2 * MS);
            bench.run(200, way_ns);
            assert_eq!(bench.run(900, way_ns).0, 0, "{way_ns}");
            assert_eq!(bench.schedule.pictures_under_way(), 2);
        }
    }

    #[test]
    fn a_card_that_has_time_again_gets_the_newest_head_poses() {
        let mut bench = Bench::new(2);
        let (_, usual_ns) = bench.run(400, 2 * MS);
        assert!(usual_ns < 4 * MS, "{usual_ns}");
        // The change costs a few pictures, not more.
        let (repeated, busy_ns) = bench.run(400, 14 * MS);
        assert!(repeated <= 20 && busy_ns > 14 * MS, "{repeated}, {busy_ns}");
        // Five seconds later nothing is left of it.
        let (repeated, after_ns) = bench.run(450, 2 * MS);
        assert!(repeated <= 2, "{repeated}");
        assert_eq!((bench.schedule.pictures_under_way(), after_ns.abs_diff(usual_ns) < MS / 5), (1, true), "{after_ns} instead of {usual_ns}");
    }

    /// Right after the card had much to do, one picture is late.  The next ones
    /// must not all wait for the one before from then on.
    #[test]
    fn a_hitch_after_a_busy_time_delays_no_more_than_a_few_pictures() {
        for hz in [60, 72, 90, 120, 144] {
            let refresh = 1_000_000_000 / hz;
            for way_ns in [MS, 2 * MS, 3_500_000, 5 * MS] {
                for after in [20, 60, 100, 150, 200, 260] {
                    let mut bench = Bench::at(2, refresh);
                    bench.run(200, MS);
                    bench.run(200, refresh * 13 / 10);
                    assert_eq!(bench.schedule.pictures_under_way(), 2);
                    bench.run(after, way_ns);
                    let hitch = bench.number + 1;
                    let around = bench.run_with(20, |number| if number == hitch { refresh * 12 / 10 } else { way_ns });
                    assert!(around.mistimed <= 3 && around.repeated <= 3, "{hz} Hz, {way_ns}, {after}: {around:?}");
                    // By then the busy time is forgotten.
                    let later = bench.run_with(400, |_| way_ns);
                    assert!(later.mistimed <= 1 && later.repeated <= 1, "{hz} Hz, {way_ns}, {after}: {later:?}");
                }
            }
        }
    }

    /// The same while every picture is begun early, a moment before the refresh
    /// at which the one before last arrives.
    #[test]
    fn a_hitch_while_pictures_are_begun_early_delays_no_more_than_a_few() {
        for hz in [60, 72, 90, 120, 144] {
            let refresh = 1_000_000_000 / hz;
            for cpu_ns in [400_000, 800_000, 1_200_000, 1_700_000] {
                for part in 70..100 {
                    let mut bench = Bench::at(2, refresh);
                    bench.cpu_ns = cpu_ns;
                    bench.run(200, refresh * 11 / 10);
                    let way_ns = refresh * part / 100;
                    bench.run(230, way_ns);
                    let hitch = bench.number + 1;
                    let after = bench.run_with(60, |number| if number == hitch { refresh * 16 / 10 } else { way_ns });
                    assert!(after.mistimed <= 3 && after.repeated <= 3, "{hz} Hz, {cpu_ns}, {part} %: {after:?}");
                }
            }
        }
    }

    /// Most pictures take a moment, but so many need longer than a refresh that
    /// all are begun early.  When the loop was held up and none is under way,
    /// the next is ready a refresh before its own.
    #[test]
    fn quick_pictures_among_slow_ones_are_not_shown_too_early() {
        for hz in [90, 120, 144] {
            let refresh = 1_000_000_000 / hz;
            let mut bench = Bench::at(2, refresh);
            let uneven = |number: u64| if number.is_multiple_of(20) { refresh * 13 / 10 } else { MS };
            bench.run_with(400, uneven);
            assert_eq!(bench.schedule.pictures_under_way(), 2);
            for part in 0..10 {
                bench.pass_until(bench.now_ns + refresh * (25 + part) / 10);
                let after = bench.run_with(100, uneven);
                assert!(after.mistimed <= 2 && after.repeated <= 5, "{hz} Hz, {part}: {after:?}");
            }
        }
    }

    #[test]
    fn a_thread_notices_when_the_graphics_card_is_done() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("Windows has a software device");
        let fence = gpu.create_shared_fence().expect("a fence");
        let watch = Stopwatch::new(fence.fence.clone()).expect("a thread");
        watch.start(1);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(watch.take(), None, "nothing is drawn yet");
        // SAFETY: plain COM calls on the thread that has the context.
        unsafe {
            gpu.context.Signal(&fence.fence, 1).expect("a signal");
            gpu.context.Flush();
        }
        let start = std::time::Instant::now();
        let took = loop {
            if let Some(took) = watch.take() {
                break took;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "it never notices");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(took >= 20 * MS, "{took}");
        assert_eq!(watch.take(), None, "it counts once");
    }
}
