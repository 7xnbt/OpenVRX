//! What is known about a panel's refreshes and the pictures on their way to it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use openvrx_core::time::shared_now_ns;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::ID3D11Fence;

use super::Feedback;
#[cfg(windows)]
use crate::renderer::wait::{Precedence, Signal};
use crate::timing::{Given, Recent};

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
    /// The pictures that haven't been on the display yet.
    waiting: VecDeque<Waiting>,
    late: bool,
    /// The display has shown one of these pictures.
    began: bool,
    /// Refreshes since the last report that showed the picture of the one
    /// before again.
    repeated: u32,
    /// Pictures since the last report that came onto the display at another
    /// refresh than theirs.
    mistimed: u32,
    /// The longest call since the last report that gave the driver a picture,
    /// 0 for none.
    call_ns: u64,
    /// When the driver was given the last picture that came too late, since the
    /// last report.
    late_given: Option<Given>,
}

/// A picture on its way.
#[derive(Clone, Copy)]
struct Waiting {
    number: u64,
    /// The refresh it is meant for.
    planned_ns: u64,
    /// When the display's driver was given it, if the output says so.
    given: Option<Given>,
    /// It was reported as late: it may miss more than one refresh.
    told: bool,
}

impl Waiting {
    /// It is late.  True the first time.
    fn is_news(&mut self) -> bool {
        !std::mem::replace(&mut self.told, true)
    }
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
            call_ns: 0,
            late_given: None,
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
        while let Some(picture) = self.waiting.front().copied().filter(|picture| picture.number <= landed) {
            self.waiting.pop_front();
            newest = Some(picture);
        }
        let is_new = newest.is_some();
        // If nobody looked for a while, it may have been any of the refreshes
        // since then.
        let first_ns = now_ns.saturating_sub(u64::from(count.saturating_sub(1)) * self.period_ns);
        let half = self.period_ns / 2;
        let too_late = newest.filter(|picture| picture.planned_ns + half < first_ns);
        let too_early = newest.is_some_and(|picture| picture.planned_ns > now_ns + half);
        if self.period_ns != 0 {
            self.mistimed += u32::from(too_late.is_some() || too_early);
            self.late_given = too_late.and_then(|picture| picture.given).or(self.late_given);
        }
        if self.began {
            self.repeated += count.saturating_sub(u32::from(is_new));
        }
        self.began |= is_new;
        // Not ready at the refresh it was drawn for.
        self.late |= self.waiting.front_mut().is_some_and(|picture| picture.planned_ns < now_ns + half && picture.is_news());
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
    #[cfg(any(windows, test))]
    pub fn is_next(&self, number: u64) -> bool {
        self.waiting.front().is_none_or(|first| first.number >= number)
    }

    /// The display may get this picture at `now_ns`, to show it at the next
    /// refresh.  It is the next one, and it isn't meant for a later refresh:
    /// after one was left out, the next can be ready a whole refresh too early.
    #[cfg(any(windows, test))]
    pub fn is_due(&self, number: u64, now_ns: u64) -> bool {
        let too_early = |planned_ns: u64| planned_ns > now_ns.max(self.last_ns + self.period_ns) + self.period_ns / 2;
        // Before the second refresh nobody knows when the next one is.
        self.is_next(number) && (self.period_ns == 0 || !self.waiting.iter().any(|picture| picture.number == number && too_early(picture.planned_ns)))
    }

    /// A picture sets out for the refresh at `planned_ns`.
    pub fn hand_over(&mut self, number: u64, planned_ns: u64) {
        // Its refresh has been already: it is shown at the next one.
        let told = planned_ns < self.last_ns + self.period_ns / 4;
        self.late |= told;
        self.waiting.push_back(Waiting { number, planned_ns, given: None, told });
    }

    /// The display's driver was given this picture, in a call that began and
    /// ended at these times, and at `counted_ns` it had said which refresh was
    /// the last.
    pub fn given(&mut self, number: u64, begun_ns: u64, returned_ns: u64, counted_ns: u64) {
        self.call_ns = self.call_ns.max(returned_ns.saturating_sub(begun_ns));
        if let Some(picture) = self.waiting.iter_mut().find(|picture| picture.number == number) {
            let after = |at_ns: u64| at_ns as i64 - picture.planned_ns as i64;
            picture.given = Some(Given { begun_ns: after(begun_ns), returned_ns: after(returned_ns), counted_ns: after(counted_ns) });
        }
    }

    /// Pictures up to this one are done with, and nobody knows when they were
    /// shown.
    #[cfg(target_os = "linux")]
    pub fn forget(&mut self, number: u64) {
        self.waiting.retain(|picture| picture.number > number);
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
            call_ns: Some(std::mem::take(&mut self.call_ns)).filter(|ns| *ns != 0),
            late_given: self.late_given.take(),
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
#[cfg(windows)]
pub struct Stopwatch {
    handed: Sender<(u64, u64)>,
    longest: Longest,
}

#[cfg(windows)]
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
    use std::sync::LazyLock;

    use super::*;
    #[cfg(windows)]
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
        /// The most that comes on top of that, each time another part of it.
        uneven_ns: u64,
        /// Processor time as a real log says it, instead of these two.
        spread: Option<Spread>,
        /// The driver takes a picture for a refresh only until so long before
        /// it.  One that comes later is shown at the refresh after.
        closes_ns: u64,
        /// What it does with one that comes later.
        driver: Driver,
        /// How long the call for a picture takes if it doesn't wait.
        call_ns: Box<dyn Fn(u64) -> u64>,
        /// The picture that is too late for the next refresh, and when the
        /// driver has it.
        inside: Option<(u64, u64)>,
        /// How far the reported times of refreshes are off at most.
        jitter_ns: u64,
        /// Late pictures whose call ended before the refresh teach nothing, as it
        /// was before the 29th of December 2026.
        deaf: bool,
        /// What was said about late pictures.
        late_given: Vec<Given>,
        /// How far ahead each picture was begun.
        leads: Vec<u64>,
        /// When a picture was handed over, and how long they took until the
        /// driver had them: the longest since anybody asked.
        handed_ns: VecDeque<(u64, u64)>,
        way_ns: Option<u64>,
        /// Refreshes at which pictures were late.
        late: Vec<u64>,
    }

    /// What a display's driver does with a picture that comes too late for the
    /// next refresh.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Driver {
        /// The call for it ends at the refresh.
        Waits,
        /// The call for it takes as long as any other.
        Returns,
    }

    const DRIVERS: [Driver; 2] = [Driver::Waits, Driver::Returns];

    /// A repeatable number between 0 and 1.
    fn even(n: u64) -> f64 {
        let mixed = (n ^ (n >> 31)).wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        ((mixed ^ (mixed >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 40) as f64 / (1u64 << 24) as f64
    }

    /// Milliseconds in the middle, and what 95 % stay below.
    #[derive(Debug, Clone, Copy)]
    struct Spread(f64, f64);

    impl Spread {
        /// The time for number `n`, as uneven as real ones, with now and then one
        /// far above the others.
        fn of(self, n: u64) -> u64 {
            let normal = (-2.0 * even(n * 2 + 77).max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * even(n * 2 + 78)).cos();
            (self.0 * ((self.1 / self.0).ln() / 1.645 * normal).exp() * 1e6) as u64
        }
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
            Self { schedule, queue: Queue::default(), refresh_ns, now_ns, next_ns: now_ns + refresh_ns, number: 0, drawn: VecDeque::new(), given: 0, cpu_ns: 400_000, uneven_ns: 0, closes_ns: 0, driver: Driver::Waits, call_ns: Box::new(|_| 0), spread: None, inside: None, jitter_ns: 0, deaf: false, late_given: Vec::new(), leads: Vec::new(), handed_ns: VecDeque::new(), way_ns: None, late: Vec::new() }
        }

        /// The panel gets the picture that is ready and next, as it does from
        /// the outputs' threads.
        fn give(&mut self, by_ns: u64) {
            let Some((number, done_ns)) = self.drawn.front().copied().filter(|_| self.inside.is_none()) else { return };
            if done_ns > by_ns || !self.queue.is_due(number, by_ns) {
                return;
            }
            self.drawn.pop_front();
            // It was its turn since the last refresh at the latest.
            let at_ns = done_ns.max(self.next_ns - self.refresh_ns);
            let mut ended_ns = at_ns + (self.call_ns)(number);
            if self.driver == Driver::Waits && at_ns + self.closes_ns > self.next_ns {
                ended_ns = ended_ns.max(self.next_ns);
            }
            let late = match self.driver {
                Driver::Waits => at_ns + self.closes_ns > self.next_ns || ended_ns > self.next_ns,
                Driver::Returns => ended_ns + self.closes_ns > self.next_ns,
            };
            if late {
                self.inside = Some((number, ended_ns.max(self.next_ns)));
            } else {
                self.given = number;
            }
            self.queue.given(number, at_ns, ended_ns, ended_ns + 10_000);
            // Waiting for its turn doesn't count.
            let ready_ns = if at_ns == done_ns { ended_ns } else { done_ns };
            while let Some((_, handed_ns)) = self.handed_ns.front().copied().filter(|(handed, _)| *handed <= number) {
                self.handed_ns.pop_front();
                self.way_ns = self.way_ns.max(Some(ready_ns.saturating_sub(handed_ns)));
            }
        }

        fn pass_until(&mut self, time_ns: u64) {
            while self.next_ns <= time_ns {
                self.give(self.next_ns);
                let next_ns = self.next_ns;
                let had_before = |inside: &mut (u64, u64)| inside.1 < next_ns;
                self.given = self.inside.take_if(had_before).map_or(self.given, |(number, _)| number);
                let off_ns = (self.jitter_ns as f64 * 2.0 * (even(next_ns / self.refresh_ns) - 0.5)) as i64;
                self.queue.refresh(next_ns.saturating_add_signed(off_ns), 1, self.given);
                self.given = self.inside.take_if(|(_, has_it_ns)| *has_it_ns <= next_ns).map_or(self.given, |(number, _)| number);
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
                self.leads.push(lead_ns);
                // The outputs only ask when the picture is nearly drawn.
                let usual_ns = self.cpu_ns + (self.uneven_ns as f64 * even(turn.vsync.index).powi(3)) as u64;
                let cpu_ns = self.spread.map_or(usual_ns, |spread| spread.of(turn.vsync.index));
                self.pass_until(self.now_ns + cpu_ns);
                let has_room = self.queue.has_room(self.schedule.pictures_under_way(), turn.vsync.time_ns);
                self.schedule.budget().cpu_took(cpu_ns);
                if has_room {
                    self.number += 1;
                    let way_ns = way(self.number);
                    self.queue.hand_over(self.number, turn.vsync.time_ns);
                    self.drawn.push_back((self.number, self.now_ns + way_ns));
                    self.handed_ns.push_back((self.number, self.now_ns));
                }
                let way_ns = self.way_ns.take();
                if let Some(feedback) = self.queue.feedback(way_ns) {
                    if let Some(way_ns) = feedback.way_ns {
                        self.schedule.budget().way_took(way_ns);
                    }
                    self.schedule.observe(feedback.vsync_ns.expect("the panel tells"));
                    repeated += feedback.repeated.expect("the panel tells");
                    mistimed += feedback.mistimed;
                    if let Some(given) = feedback.late_given {
                        self.late_given.push(given);
                        if !self.deaf || given.returned_ns >= -200_000 {
                            self.schedule.budget().refused(given, self.refresh_ns);
                        }
                    }
                    if feedback.late {
                        self.schedule.budget().missed();
                        self.late.push(turn.vsync.index);
                    }
                }
            }
            Stretch { repeated, mistimed, lead_ns }
        }
    }

    /// The way to the display when the card has little to do.
    fn light(number: u64) -> u64 {
        uneven(450_000, 500_000, number)
    }

    /// A way of at least `least_ns`, and at most so much more.
    fn uneven(least_ns: u64, more_ns: u64, number: u64) -> u64 {
        least_ns + (more_ns as f64 * even(number + 1_000_000).powi(3)) as u64
    }

    /// Between 2 and 20 ms for a few pictures, about so many in half a minute at
    /// 89.53 Hz, and nothing for the others.
    fn hitches(in_half_a_minute: f64, number: u64) -> u64 {
        if even(number * 7 + 3) < in_half_a_minute / 2686.0 {
            2 * MS + (18e6 * even(number * 13 + 5)) as u64
        } else {
            0
        }
    }

    impl Bench {
        /// The processor's part is uneven, and the driver takes pictures until so
        /// long before a refresh.
        fn uneven(refresh_ns: u64, closes_ns: u64) -> Self {
            Self { uneven_ns: 500_000, closes_ns, ..Self::at(2, refresh_ns) }
        }

        /// The same with one of the two kinds of drivers.
        fn with(refresh_ns: u64, closes_ns: u64, driver: Driver) -> Self {
            let call_ns = if driver == Driver::Returns { 200_000 } else { 0 };
            Self { driver, call_ns: Box::new(move |_| call_ns), ..Self::uneven(refresh_ns, closes_ns) }
        }

        /// Refreshes with an old picture in half a minute, and how far ahead
        /// pictures are begun, in the middle.  Watches so many of them.
        fn half_minutes(&mut self, count: u64, way: impl Fn(u64) -> u64) -> (f64, u64) {
            const EVERY: u64 = 15;
            let (mut repeated, mut leads) = (0, Vec::new());
            for _ in 0..count * 30_000_000_000 / self.refresh_ns / EVERY {
                let stretch = self.run_with(EVERY, &way);
                repeated += stretch.repeated;
                leads.push(stretch.lead_ns);
            }
            leads.sort_unstable();
            (f64::from(repeated) / count as f64, leads[leads.len() / 2])
        }
    }

    const REFRESHES: [u64; 6] = [16_666_667, 13_888_889, 12_500_000, REFRESH, 8_333_333, 6_944_444];
    /// How long before a refresh the driver takes no more pictures for it, in
    /// the tests where it does that.
    const CLOSES: u64 = 1_800_000;

    /// Check these cases at the same time.
    fn each<T: Send>(cases: impl IntoIterator<Item = T>, check: impl Fn(T) + Sync) {
        std::thread::scope(|scope| {
            for case in cases {
                let check = &check;
                scope.spawn(move || check(case));
            }
        });
    }

    #[test]
    fn a_driver_that_wants_pictures_early_costs_neither_old_ones_nor_old_head_poses() {
        each(REFRESHES, |refresh| {
            for driver in DRIVERS {
                let mut bench = Bench::with(refresh, CLOSES, driver);
                bench.run_with(900, light);
                let (repeated, lead_ns) = bench.half_minutes(2, light);
                assert!(repeated <= 2.0 && lead_ns <= 4_500_000, "{refresh}, {driver:?}: {repeated}, {lead_ns}");
            }
            let mut bench = Bench::uneven(refresh, 0);
            bench.run_with(900, light);
            let (repeated, lead_ns) = bench.half_minutes(1, light);
            assert!(repeated == 0.0 && lead_ns <= 2_600_000, "{refresh}: {repeated}, {lead_ns}");
        });
    }

    #[test]
    fn hitches_that_nothing_helps_against_make_no_head_pose_older() {
        each([(2.0, 4.0), (4.0, 6.0), (8.0, 11.0)], |(count, most)| {
            let mut bench = Bench::uneven(REFRESH, 0);
            let way = |number| light(number) + hitches(count, number);
            bench.half_minutes(1, way);
            let (repeated, lead_ns) = bench.half_minutes(8, way);
            // Without any it is 2.4 ms.
            assert!(repeated > 1.0 && repeated <= most && lead_ns <= 2_900_000, "{count}: {repeated}, {lead_ns}");
        });
    }

    #[test]
    fn what_delays_a_picture_every_second_does_not_make_it_late_every_time() {
        each([REFRESH, 6_944_444], |refresh| {
            for every in [60, 96, 150] {
                for (closes_ns, by_ns, driver) in [(CLOSES, 2 * MS, Driver::Waits), (CLOSES, 2 * MS, Driver::Returns), (0, 2_500_000, Driver::Waits)] {
                    let mut bench = Bench::with(refresh, closes_ns, driver);
                    let way = |number: u64| light(number) + if number.is_multiple_of(every) { by_ns } else { 0 };
                    bench.run_with(900, way);
                    let (repeated, lead_ns) = bench.half_minutes(1, way);
                    assert!(repeated <= 5.0 && lead_ns <= 6 * MS, "{refresh}, {every}, {closes_ns}, {driver:?}: {repeated}, {lead_ns}");
                }
            }
        });
    }

    /// No start would be early enough for them, so the others don't pay.
    #[test]
    fn what_holds_pictures_up_for_two_refreshes_makes_no_other_head_pose_older() {
        each([(0, Driver::Waits), (CLOSES, Driver::Waits), (CLOSES, Driver::Returns)], |(closes_ns, driver)| {
            let mut bench = Bench::with(REFRESH, closes_ns, driver);
            let way = |number: u64| light(number) + if number.is_multiple_of(180) { 22 * MS } else { 0 };
            bench.run_with(900, way);
            let (_, lead_ns) = bench.half_minutes(2, way);
            assert!(lead_ns <= 4_500_000, "{closes_ns}, {driver:?}: {lead_ns}");
        });
    }

    /// If the driver wants pictures early, some ways fit into a refresh only
    /// without that.  Those pictures have to be begun a refresh earlier.
    #[test]
    fn no_way_to_a_driver_that_wants_pictures_early_makes_many_late() {
        each([13_888_889, REFRESH, 8_333_333, 6_944_444].into_iter().flat_map(|refresh| DRIVERS.map(|driver| (refresh, driver))), |(refresh, driver)| {
            for part in (42..=90).step_by(4) {
                let mut bench = Bench::with(refresh, CLOSES, driver);
                let way = |number| uneven(refresh * part / 100, 500_000, number);
                bench.run_with(900, way);
                let (repeated, lead_ns) = bench.half_minutes(1, way);
                assert!(repeated <= 6.0 && lead_ns < 2 * refresh, "{refresh}, {driver:?}, {part} %: {repeated}, {lead_ns}");
            }
        });
    }

    #[test]
    fn nothing_of_a_heavy_scene_is_left_after_ten_seconds() {
        const TEN_SECONDS: u64 = 895;
        each([(0, Driver::Waits), (CLOSES, Driver::Waits), (CLOSES, Driver::Returns)], |(closes_ns, driver)| {
            for (least_ns, more_ns) in [(10 * MS, 3 * MS), (7 * MS, 3 * MS), (4 * MS, 2 * MS), (3 * MS, 9 * MS)] {
                let mut bench = Bench::with(REFRESH, closes_ns, driver);
                bench.run_with(900, light);
                let (_, usual_ns) = bench.half_minutes(1, light);
                bench.half_minutes(1, |number| uneven(least_ns, more_ns, number) + hitches(6.0, number));
                bench.run_with(TEN_SECONDS, light);
                let (repeated, lead_ns) = bench.half_minutes(1, light);
                assert!(repeated <= 5.0 && lead_ns < usual_ns + 600_000, "{closes_ns}, {driver:?}, {least_ns}: {repeated}, {lead_ns} instead of {usual_ns}");
            }
        });
        // Nor of a rough time: a late picture now and then costs as much as ever.
        let mut bench = Bench::uneven(REFRESH, 0);
        bench.half_minutes(3, |number| light(number) + if number.is_multiple_of(400) { 15 * MS } else { 0 });
        let (_, lead_ns) = bench.half_minutes(3, |number| light(number) + if number.is_multiple_of(1343) { 15 * MS } else { 0 });
        assert!(lead_ns <= 2_600_000, "{lead_ns}");
    }

    #[test]
    fn a_late_picture_counts_once_however_late_it_is() {
        for by_ns in [3 * MS, 8 * MS, 15 * MS, 30 * MS] {
            let mut bench = Bench::uneven(REFRESH, 0);
            let way = |number: u64| light(number) + if number % 1000 == 900 { by_ns } else { 0 };
            bench.run_with(800, way);
            bench.late.clear();
            bench.run_with(5_000, way);
            assert_eq!(bench.late.len(), 5, "{by_ns}: {:?}", bench.late);
        }
        // One that sets out after its refresh, and misses the next as well.
        let mut queue = Queue::default();
        queue.refresh(90 * MS, 1, 0);
        queue.refresh(100 * MS, 1, 0);
        queue.hand_over(1, 101 * MS);
        assert!(queue.feedback(None).is_some_and(|told| told.late));
        queue.refresh(110 * MS, 1, 0);
        assert!(queue.feedback(None).is_some_and(|told| !told.late));
    }

    #[test]
    fn a_picture_the_driver_had_in_time_but_showed_late_is_reported() {
        let mut queue = Queue::default();
        queue.refresh(90 * MS, 1, 0);
        queue.refresh(100 * MS, 1, 0);
        queue.feedback(None);
        queue.hand_over(1, 110 * MS);
        queue.given(1, 109 * MS, 110 * MS, 111 * MS);
        queue.refresh(110 * MS, 1, 0);
        let told = queue.feedback(None).expect("there was a refresh");
        assert_eq!((told.call_ns, told.late_given, told.late), (Some(MS), None, true));
        queue.refresh(120 * MS, 1, 1);
        let told = queue.feedback(None).expect("there was a refresh");
        let ms = MS as i64;
        assert_eq!((told.call_ns, told.late_given, told.late), (None, Some(Given { begun_ns: -ms, returned_ns: 0, counted_ns: ms }), false));
        // One that came after its refresh, and one in time.
        queue.hand_over(2, 130 * MS);
        queue.refresh(130 * MS, 1, 1);
        queue.given(2, 132 * MS, 132 * MS + 300, 132 * MS + 400);
        queue.refresh(140 * MS, 1, 2);
        assert_eq!(queue.feedback(None).and_then(|told| told.late_given), Some(Given { begun_ns: 2 * ms, returned_ns: 2 * ms + 300, counted_ns: 2 * ms + 400 }));
        queue.hand_over(3, 150 * MS);
        queue.given(3, 145 * MS, 145 * MS + 300, 145 * MS + 400);
        queue.refresh(150 * MS, 1, 3);
        assert_eq!(queue.feedback(None).and_then(|told| told.late_given), None);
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

    /// What a line in a real log said about half a minute, in milliseconds: of a
    /// headset whose driver takes late pictures without waiting.  Spreads are
    /// the middle and what 95 % stay below, the others least, middle and most.
    #[derive(Debug)]
    struct Line {
        refreshes: u64,
        compositor: Spread,
        way: Spread,
        longest_way: f64,
        longest_call: f64,
        lead: f64,
        late: u32,
        /// Those that the driver got only after their refresh.
        unready: u32,
        given: [f64; 3],
        /// Before the refresh if less than 0.
        returned: [f64; 3],
    }

    #[rustfmt::skip]
    const LOG: [Line; 15] = [
        Line { refreshes: 1020, compositor: Spread(0.8, 1.5), way: Spread(1.5, 2.2), longest_way: 8.4, longest_call: 0.6, lead: 6.1, late: 7, unready: 1, given: [0.9, 1.5, 1.6], returned: [-1.4, -1.0, -0.7] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.5), way: Spread(1.3, 1.8), longest_way: 9.3, longest_call: 3.8, lead: 5.8, late: 10, unready: 3, given: [1.2, 1.4, 2.6], returned: [-1.4, -1.1, 1.1] },
        Line { refreshes: 2685, compositor: Spread(0.6, 1.3), way: Spread(1.3, 1.7), longest_way: 5.4, longest_call: 0.5, lead: 5.2, late: 12, unready: 2, given: [1.3, 1.5, 1.6], returned: [-1.4, -1.3, -1.1] },
        Line { refreshes: 2685, compositor: Spread(0.6, 1.3), way: Spread(1.3, 1.7), longest_way: 3.7, longest_call: 0.6, lead: 5.3, late: 15, unready: 0, given: [1.2, 1.4, 1.8], returned: [-1.4, -1.2, -0.9] },
        Line { refreshes: 2685, compositor: Spread(0.8, 1.6), way: Spread(1.4, 2.0), longest_way: 3.2, longest_call: 0.7, lead: 5.6, late: 18, unready: 0, given: [0.8, 1.4, 1.7], returned: [-1.5, -1.2, -0.5] },
        Line { refreshes: 2685, compositor: Spread(0.8, 1.6), way: Spread(1.3, 1.9), longest_way: 3.0, longest_call: 0.6, lead: 5.5, late: 15, unready: 0, given: [1.0, 1.6, 1.8], returned: [-1.5, -1.3, -0.7] },
        Line { refreshes: 2685, compositor: Spread(0.8, 1.6), way: Spread(1.3, 1.8), longest_way: 3.9, longest_call: 1.0, lead: 5.3, late: 18, unready: 0, given: [0.1, 1.4, 1.7], returned: [-1.4, -1.2, 0.2] },
        Line { refreshes: 2685, compositor: Spread(0.8, 1.6), way: Spread(1.4, 1.9), longest_way: 2.8, longest_call: 0.7, lead: 5.6, late: 15, unready: 0, given: [1.2, 1.5, 1.6], returned: [-1.4, -1.3, -1.0] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.5), way: Spread(1.3, 1.8), longest_way: 5.5, longest_call: 2.3, lead: 5.4, late: 14, unready: 1, given: [0.9, 1.5, 1.8], returned: [-1.4, -1.2, -0.6] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.4), way: Spread(1.3, 1.7), longest_way: 3.4, longest_call: 2.2, lead: 5.2, late: 14, unready: 0, given: [1.0, 1.5, 3.5], returned: [-1.5, -1.2, -0.9] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.5), way: Spread(1.3, 1.8), longest_way: 6.6, longest_call: 0.5, lead: 5.5, late: 11, unready: 1, given: [0.3, 1.4, 1.8], returned: [-1.5, -0.8, -0.1] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.5), way: Spread(1.3, 1.7), longest_way: 2.2, longest_call: 1.3, lead: 5.4, late: 10, unready: 0, given: [1.0, 1.4, 1.6], returned: [-1.4, -1.1, -0.8] },
        Line { refreshes: 2685, compositor: Spread(0.8, 1.6), way: Spread(1.4, 2.0), longest_way: 4.2, longest_call: 1.3, lead: 5.5, late: 9, unready: 0, given: [1.2, 1.5, 1.6], returned: [-1.4, -1.3, -1.0] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.4), way: Spread(1.3, 1.7), longest_way: 2.8, longest_call: 0.7, lead: 5.2, late: 11, unready: 0, given: [1.2, 1.4, 1.7], returned: [-1.5, -1.2, -0.9] },
        Line { refreshes: 2685, compositor: Spread(0.7, 1.4), way: Spread(1.3, 1.7), longest_way: 3.1, longest_call: 1.0, lead: 5.3, late: 10, unready: 0, given: [1.2, 1.6, 1.8], returned: [-1.5, -1.3, -0.9] },
    ];

    /// The deadline of that headset's driver: the log's late pictures that were
    /// ready had been in its hands for 1.4 to 1.5 ms at most in every line.
    const LOG_CLOSES: u64 = 1_550_000;
    /// Refreshes in half a minute.
    const HALF_A_MINUTE: u64 = 30_000_000_000 / REFRESH;
    const HALF_MINUTES: u64 = 5;

    /// How half minutes with a line's times went.
    #[derive(Debug)]
    struct Played {
        /// Per half minute.
        late: f64,
        lead_ms: f64,
        /// Of those that the driver had before their refresh, in the middle.
        given_ms: f64,
        returned_ms: f64,
        /// The earliest of them.
        first_ms: f64,
        before: usize,
    }

    /// Play half minutes with the times of a line, on a display whose driver
    /// has this deadline.
    fn play(line: &Line, closes_ns: u64, deaf: bool) -> Played {
        let (longest_call, longest_way, unready) = ((line.longest_call * 1e6) as u64, (line.longest_way * 1e6) as u64, u64::from(line.unready));
        let call = move |number: u64| if number % HALF_A_MINUTE == 1700 { longest_call } else { Spread(0.2, 0.3).of(number + 500_000) };
        // The way in the log ends when the driver has the picture.
        let way_of = line.way;
        let way = move |number: u64| {
            let hitch = unready > 0 && number % (HALF_A_MINUTE / unready.max(1)) == 400;
            (if hitch { longest_way } else { way_of.of(number + 900_000) }).saturating_sub(call(number))
        };
        let mut bench = Bench { spread: Some(line.compositor), closes_ns, driver: Driver::Returns, call_ns: Box::new(call), deaf, ..Bench::new(2) };
        bench.run_with(HALF_A_MINUTE, way);
        bench.late.clear();
        bench.late_given.clear();
        bench.leads.clear();
        bench.run_with(HALF_MINUTES * HALF_A_MINUTE, way);
        bench.leads.sort_unstable();
        let ms = |ns: i64| ns as f64 / 1e6;
        let middle = |of: fn(&Given) -> i64| {
            let mut times: Vec<i64> = bench.late_given.iter().filter(|given| given.begun_ns < 0).map(of).collect();
            times.sort_unstable();
            (times.first().map_or(0.0, |first| ms(*first)), times.get(times.len() / 2).map_or(0.0, |middle| ms(*middle)), times.len())
        };
        let ((_, given_ms, _), (first_ms, returned_ms, before)) = (middle(|given| -given.begun_ns), middle(|given| given.returned_ns));
        Played { late: bench.late.len() as f64 / HALF_MINUTES as f64, lead_ms: ms(bench.leads[bench.leads.len() / 2] as i64), given_ms, returned_ms, first_ms, before }
    }

    /// The lines played as it was before, as it is now, and on a display without a
    /// deadline.  Two tests look at them.  On a few threads only: the tests next to
    /// these need the processor in time.
    static PLAYED: LazyLock<Vec<[Played; 3]>> = LazyLock::new(|| {
        std::thread::scope(|scope| {
            let all = |line: &Line| [(LOG_CLOSES, true), (LOG_CLOSES, false), (0, false)].map(|(closes_ns, deaf)| play(line, closes_ns, deaf));
            let parts: Vec<_> = LOG.chunks(4).map(|lines| scope.spawn(move || lines.iter().map(all).collect::<Vec<_>>())).collect();
            parts.into_iter().flat_map(|part| part.join().expect("they can be played")).collect()
        })
    });

    /// Every one of these lines is what a driver with a deadline makes of the
    /// compositor's and the graphics card's usual times, and what was learned from
    /// late pictures then didn't help.
    #[test]
    fn a_deadline_explains_every_line_of_the_log_and_nothing_else_does() {
        for (number, (line, [played, _, without])) in LOG.iter().zip(PLAYED.iter()).enumerate() {
            let what = format!("line {number}: {line:.2?}\nplayed: {played:.2?}\nwithout a deadline: {without:.2?}");
            // As many late pictures as one half minute may have by chance.
            let expected = played.late * line.refreshes as f64 / HALF_A_MINUTE as f64;
            assert!((expected - f64::from(line.late)).abs() <= 3.0 * expected.sqrt(), "{what}");
            assert!((played.lead_ms - line.lead).abs() < 0.4, "{what}");
            assert!((played.given_ms - line.given[1]).abs() < 0.2, "{what}");
            // The middle of ten pictures is a rough thing.
            assert!((played.returned_ms - line.returned[1]).abs() < 0.6, "{what}");
            // The end of the earliest call is the deadline, in all of them.
            let closes_ms = LOG_CLOSES as f64 / 1e6;
            for first_ms in [played.first_ms, line.returned[0]] {
                assert!((-closes_ms..-closes_ms + 0.2).contains(&first_ms), "{what}");
            }
            // Those that were given earlier had a slow call, and those that came
            // back after the refresh as well.
            assert!(line.given[2] <= closes_ms + line.longest_call && line.returned[2] <= line.longest_call, "{what}");
            // Without a deadline only hitches are late, and no call for a late
            // picture ends before the refresh.
            assert!(without.late * 2.0 < played.late && (without.before == 0 || without.first_ms >= 0.0), "{what}");
        }
    }

    #[test]
    fn a_deadline_like_that_of_the_log_is_learned() {
        for (number, (line, [before, now, without])) in LOG.iter().zip(PLAYED.iter()).enumerate() {
            let what = format!("line {number}: {before:.2?}\nnow: {now:.2?}\nwithout a deadline: {without:.2?}");
            assert!(before.late > 8.0, "{what}");
            assert!(now.late <= without.late + 2.0 && (line.unready > 0 || now.late <= 3.0), "{what}");
            assert!(now.lead_ms < before.lead_ms + 1.0, "{what}");
        }
    }

    /// Whatever happens there: calls that are held up, hitches, and refreshes that
    /// are reported too early or too late.
    #[test]
    fn a_display_without_a_deadline_gets_no_picture_begun_earlier_than_before() {
        each(REFRESHES.into_iter().flat_map(|refresh| DRIVERS.map(|driver| (refresh, driver))), |(refresh, driver)| {
            for way_ns in [MS, refresh * 6 / 10, refresh * 11 / 10] {
                let run = |deaf| {
                    let call = |number: u64| if even(number * 5 + 1) < 0.01 { (6e6 * even(number * 3 + 2)) as u64 } else { 200_000 };
                    let mut bench = Bench { driver, deaf, jitter_ns: 300_000, call_ns: Box::new(call), ..Bench::uneven(refresh, 0) };
                    bench.run_with(3_000, |number| uneven(way_ns, 500_000, number) + hitches(40.0, number));
                    assert!(bench.late_given.len() > 5, "{refresh}, {driver:?}, {way_ns}: nothing was late, so this shows nothing");
                    bench.leads
                };
                let (before, now) = (run(true), run(false));
                assert!(before == now, "{refresh}, {driver:?}, {way_ns}: begun at another time than before");
            }
        });
    }

    /// Two pictures that were late for another reason must not hide the deadline
    /// of a driver that waits.
    #[test]
    fn two_pictures_late_by_chance_do_not_hide_what_a_waiting_driver_wants() {
        let mut bench = Bench::with(REFRESH, CLOSES, Driver::Waits);
        bench.run_with(900, light);
        bench.half_minutes(1, light);
        for _ in 0..2 {
            bench.schedule.budget().refused(Given { begun_ns: -2_500_000, returned_ns: -2_400_000, counted_ns: -2_390_000 }, REFRESH);
        }
        // What they made it believe has faded after three minutes.
        let old: Vec<_> = (0..12).map(|_| bench.half_minutes(1, light).0).collect();
        assert!(old.iter().all(|repeated| *repeated <= 6.0), "{old:?}");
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
    #[cfg(windows)]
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
