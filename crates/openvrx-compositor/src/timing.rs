//! When the display refreshes, and how early the compositor has to start.
//!
//! [`VsyncClock`] knows when every refresh is: it follows real timestamps of
//! past ones, or runs freely at the nominal rate for outputs that have none.
//! [`WakeBudget`] learns from the last refreshes how long the compositor needs,
//! so that it reads the head pose as late as it can afford.

use std::collections::VecDeque;

/// One refresh of the display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Vsync {
    /// Running number.
    pub index: u64,
    /// When, on the shared clock ([`openvrx_core::time::shared_now_ns`]).
    pub time_ns: u64,
}

/// Samples the line through the last refreshes is drawn from.
const WINDOW: usize = 64;
/// Samples in a row that contradict the clock before it starts over.
const CONTRADICTIONS: u32 = 4;
/// Part of a refresh by which a sample may be off and still belong to it.
const TOLERANCE: f64 = 0.2;
/// Part of the nominal interval by which the measured one may differ.  A Vive
/// that calls itself a 90 Hz headset runs at 89.53 Hz.
const DRIFT: f64 = 0.03;

/// Follows the refreshes of a display.
///
/// Drivers report the time of a vsync late, with noise, and sometimes not at
/// all.  The clock draws a line through the last reports and reads the coming
/// refreshes off it, so a late or missing report changes nothing.
#[derive(Debug, Clone)]
pub struct VsyncClock {
    nominal_ns: f64,
    period_ns: f64,
    /// A refresh on the line.
    anchor: Vsync,
    samples: VecDeque<Vsync>,
    contradictions: u32,
}

impl VsyncClock {
    /// A clock for a display that refreshes every `refresh_ns`.  Until the
    /// first report it runs freely from `now_ns` on, which is refresh number
    /// `index`.
    pub fn new(refresh_ns: u64, index: u64, now_ns: u64) -> Self {
        let nominal_ns = refresh_ns.max(1) as f64;
        Self {
            nominal_ns,
            period_ns: nominal_ns,
            anchor: Vsync { index, time_ns: now_ns },
            samples: VecDeque::with_capacity(WINDOW),
            contradictions: 0,
        }
    }

    /// Time between two refreshes, as measured.
    pub fn period_ns(&self) -> u64 {
        self.period_ns.round() as u64
    }

    /// True once it follows reports instead of running freely.
    #[cfg(test)]
    fn is_locked(&self) -> bool {
        self.samples.len() >= 8
    }

    /// Number of refreshes from the anchor to the one closest to `time_ns`,
    /// and how far away that one is.
    fn nearest(&self, time_ns: u64) -> (i64, f64) {
        let distance = time_ns as i64 - self.anchor.time_ns as i64;
        let steps = (distance as f64 / self.period_ns).round();
        (steps as i64, distance as f64 - steps * self.period_ns)
    }

    fn step(&self, steps: i64) -> Vsync {
        let offset = (steps as f64 * self.period_ns).round() as i64;
        Vsync { index: self.anchor.index.saturating_add_signed(steps), time_ns: self.anchor.time_ns.saturating_add_signed(offset) }
    }

    /// The first refresh after `time_ns`.
    pub fn next_after(&self, time_ns: u64) -> Vsync {
        let (steps, _) = self.nearest(time_ns);
        let nearest = self.step(steps);
        if nearest.time_ns > time_ns {
            nearest
        } else {
            self.step(steps + 1)
        }
    }

    /// The refresh after `vsync`.
    pub fn following(&self, vsync: Vsync) -> Vsync {
        self.next_after(vsync.time_ns + (self.period_ns * 0.5) as u64)
    }

    /// A refresh was reported at `time_ns`.
    pub fn observe(&mut self, time_ns: u64) {
        if self.samples.back().is_some_and(|last| time_ns <= last.time_ns) {
            return;
        }
        let (steps, error) = self.nearest(time_ns);
        let index = self.anchor.index.saturating_add_signed(steps);
        if !self.samples.is_empty() && error.abs() > self.period_ns * TOLERANCE {
            self.contradictions += 1;
            if self.contradictions < CONTRADICTIONS {
                return;
            }
            // Not noise: the display was switched to another rhythm.
            self.samples.clear();
            self.period_ns = self.nominal_ns;
        }
        self.contradictions = 0;
        if self.samples.is_empty() {
            self.anchor = Vsync { index, time_ns };
        }
        if self.samples.back().is_some_and(|last| last.index == index) {
            // Two reports of the same refresh.
            return;
        }
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(Vsync { index, time_ns });
        self.fit();
    }

    /// Put the line through the samples (least squares).
    fn fit(&mut self) {
        let (Some(first), Some(last)) = (self.samples.front().copied(), self.samples.back().copied()) else { return };
        if self.samples.len() < 2 {
            return;
        }
        let count = self.samples.len() as f64;
        // Relative to the first sample, so that the numbers stay small.
        let points = || self.samples.iter().map(|s| ((s.index - first.index) as f64, (s.time_ns - first.time_ns) as f64));
        let (mean_x, mean_y) = points().fold((0.0, 0.0), |(x, y), p| (x + p.0 / count, y + p.1 / count));
        let (xx, xy) = points().fold((0.0, 0.0), |(xx, xy), p| (xx + (p.0 - mean_x).powi(2), xy + (p.0 - mean_x) * (p.1 - mean_y)));
        let slope = if xx > 0.0 { xy / xx } else { self.period_ns };
        // Few samples say more about their noise than about the interval.
        let trust = (count / 16.0).min(1.0);
        let slope = self.nominal_ns + (slope - self.nominal_ns) * trust;
        self.period_ns = slope.clamp(self.nominal_ns * (1.0 - DRIFT), self.nominal_ns * (1.0 + DRIFT));
        let newest = mean_y + self.period_ns * ((last.index - first.index) as f64 - mean_x);
        self.anchor = Vsync { index: last.index, time_ns: first.time_ns + newest.max(0.0).round() as u64 };
    }
}

/// The last values of something that is measured over and over.
#[derive(Debug, Clone)]
pub struct Recent {
    values: VecDeque<u64>,
    capacity: usize,
}

impl Recent {
    /// Keeps the last `capacity` values.
    pub fn new(capacity: usize) -> Self {
        Self { values: VecDeque::with_capacity(capacity), capacity: capacity.max(1) }
    }

    /// Add a value.
    pub fn push(&mut self, value: u64) {
        if self.values.len() == self.capacity {
            self.values.pop_front();
        }
        self.values.push_back(value);
    }

    /// Number of values.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// True before the first value.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The smallest value that at least a quarter of them don't exceed, or
    /// `None` before the first one.
    pub fn lower_quarter(&self) -> Option<u64> {
        self.ranked(|count| (count - 1) / 4)
    }

    /// The value that all but a `fraction` of them stay below (0: the
    /// largest), or `None` before the first one.  At most the eight largest
    /// are skipped.
    pub fn high(&self, fraction: f32) -> Option<u64> {
        // The few largest, largest first: no allocation in the frame loop.
        let mut top = [0u64; 9];
        let skip = ((self.values.len() as f32 * fraction) as usize).min(top.len() - 1);
        for value in &self.values {
            let mut value = *value;
            for slot in &mut top[..=skip] {
                if value > *slot {
                    std::mem::swap(slot, &mut value);
                }
            }
        }
        (!self.values.is_empty()).then_some(top[skip])
    }

    /// The value in the middle, or `None` before the first one.
    pub fn middle(&self) -> Option<u64> {
        self.ranked(|count| count / 2)
    }

    /// The value at a place among them, smallest first.
    fn ranked(&self, place: impl Fn(usize) -> usize) -> Option<u64> {
        // On the stack, for the frame loop; none of those that are asked for
        // this keep more.
        let mut sorted = [0u64; SAMPLES];
        let count = self.values.len().min(SAMPLES);
        sorted.iter_mut().zip(self.values.iter().rev()).for_each(|(slot, value)| *slot = *value);
        (count > 0).then(|| *sorted[..count].select_nth_unstable(place(count)).1)
    }

    /// How many values are larger than `limit`.
    pub fn above(&self, limit: u64) -> usize {
        self.values.iter().filter(|value| **value > limit).count()
    }
}

/// When the display's driver was given a picture: the call began and ended at
/// these times, seen from the refresh the picture was meant for.  Less than 0
/// is before it, more than 0 after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Given {
    /// When the call began.
    pub begun_ns: i64,
    /// When it ended.
    pub returned_ns: i64,
    /// When the driver had said after that which refresh was the last.  The
    /// picture counts from there, so if that was after the refresh it was meant
    /// for, it may have been shown in time all the same.
    pub counted_ns: i64,
}

/// How early the compositor starts before anything was measured.
const FIRST_LEAD_NS: u64 = 4_000_000;
/// Added to the measured times for what varies: waking up, other programs.
const MARGIN_NS: u64 = 600_000;
/// The same once it is known that the display's driver wants pictures at least
/// so long before the refresh: most of the margin was there for that.
const SURE_MARGIN_NS: u64 = 300_000;
const SURE_CLOSES_NS: u64 = 1_000_000;
/// Never start later than this before the refresh.
const LEAST_LEAD_NS: u64 = 1_200_000;
/// What one missed refresh adds, and the most they add together.
const MISS_NS: u64 = 400_000;
const MOST_CAUTION_NS: u64 = 4_000_000;
/// Refreshes over which that fades away.  Where the whole way to the display is
/// measured, what makes pictures late again and again is learned by itself
/// ([`Took`], [`WakeBudget::refused`]), and this only bridges the first moment.
const FADES: u64 = 1024;
const FADES_WHEN_MEASURED: u64 = 128;

/// The most that a display's driver is believed to want a picture before its
/// refresh.
const MOST_CLOSES_NS: u64 = 3_000_000;
/// A call that waits for a refresh ends at most this long after it, and by
/// what is known of the refresh seldom earlier than this before it.
const AWAKE_NS: i64 = 2_000_000;
const TOO_SOON_NS: i64 = 200_000;
/// One that ended at least this long before it surely didn't wait for it.
const NOT_WAITED_NS: i64 = 500_000;
/// Refreshes over which it is forgotten that a driver wanted that: some minutes.
/// Until it is seen again, pictures get ever closer to being late.
const CLOSES_FADES: u64 = 32_768;
/// So many late pictures in a row that a driver kept waiting show that it does
/// wait after all.
const SURELY_WAITS: u32 = 4;

/// Refreshes the compositor learns from, about two seconds, and the part of
/// them that may take longer than it plans for.
const SAMPLES: usize = 180;
const SELDOM: f32 = 0.01;
/// What takes longer once in a stretch of so many refreshes, and does so in most
/// of the last few stretches, isn't skipped: it comes back about every second.
const STRETCH: usize = 128;
const STRETCHES: usize = 3;

/// So many of the last pictures ([`SAMPLES`]) that take longer than a refresh
/// has room for are no hitches any more.
const TOO_LONG: usize = 6;
/// Refreshes in a row that have to fit easily before pictures are started
/// within one refresh again.
const CALM: u32 = 90;

/// What comes back about every second.
#[derive(Debug, Clone)]
struct Again {
    /// The largest value in each of the last stretches, and in the present one,
    /// which has so many values yet.
    largest: Recent,
    largest_now: u64,
    count: usize,
}

impl Again {
    fn new() -> Self {
        Self { largest: Recent::new(STRETCHES), largest_now: 0, count: 0 }
    }

    fn push(&mut self, value: u64) {
        self.largest_now = self.largest_now.max(value);
        self.count += 1;
        if self.count == STRETCH {
            self.largest.push(std::mem::take(&mut self.largest_now));
            self.count = 0;
        }
    }

    /// The largest value that most stretches reach.
    fn largest(&self) -> Option<u64> {
        self.largest.middle().filter(|_| self.largest.len() == STRETCHES)
    }
}

/// How long one part of the work took the last times.
#[derive(Debug, Clone)]
struct Took {
    last: Recent,
    again: Again,
    /// What nearly all of them stay below.
    high: Option<u64>,
}

impl Took {
    fn new() -> Self {
        Self { last: Recent::new(SAMPLES), again: Again::new(), high: None }
    }

    fn push(&mut self, ns: u64) {
        self.push_with_room(ns, u64::MAX);
    }

    /// The same for something that no start is early enough for when it takes
    /// longer than `room`: planning for that would only make every head pose
    /// older.
    fn push_with_room(&mut self, ns: u64, room: u64) {
        self.last.push(ns);
        self.again.push(if ns <= room { ns } else { 0 });
        self.high = self.last.high(SELDOM).max(self.again.largest());
    }
}

/// How long before a refresh the compositor has to start.
///
/// The later it starts, the newer the head pose; but a picture that is late
/// by a microsecond is shown a whole refresh later.  So it starts as early as
/// nearly all of the last refreshes needed, a little earlier after a miss, and
/// gets bolder again when all goes well.
///
/// Some displays' drivers want a picture a while before the refresh.  They
/// don't say so, but it shows: a picture that they had in time comes too late.
/// Some of them keep the one who brings it waiting until the refresh, others
/// just take it and show it at the one after.
///
/// If the card is so busy that the way to the display doesn't fit into a
/// refresh, starting right after the last one isn't enough: every picture
/// would come too late, take the place of the next, and be seen twice.  Then
/// pictures are started more than one refresh ahead, so that two are on their
/// way at the same time, and there is still a new one for each refresh.
///
/// Two are allowed only as long as they are really started that early.  With a
/// later start, the picture before is on the display already.  If it isn't, it
/// is late, and then the next one has to be left out: otherwise every picture
/// from there on would wait for the one before and be shown a refresh too late.
#[derive(Debug, Clone)]
pub struct WakeBudget {
    cpu: Took,
    gpu: Took,
    way: Took,
    caution_ns: u64,
    /// The two longest times before a refresh at which the display's driver
    /// had a picture and still showed it late, longest first: from the end of
    /// calls that ended before the refresh, and from the beginning of those that
    /// waited for it.
    taken_ns: [u64; 2],
    waited_ns: [u64; 2],
    /// Calls that waited although the driver had the picture longer before the
    /// refresh than `taken_ns` says it has to, since one that didn't wait.
    waited: u32,
    /// A picture was late since the last refresh.
    late: bool,
    /// 1 for each refresh with a late picture while more was needed than a
    /// refresh has room for, 0 for the others.
    in_vain: Again,
    /// The longest that pictures may be started before their refresh.
    most_ns: u64,
    /// Pictures the output can have on their way at the same time.
    deepest: u32,
    /// Pictures are started more than one refresh ahead if they need that.
    early: bool,
    /// Refreshes in a row that would have fitted into one easily.
    calm: u32,
}

impl WakeBudget {
    /// Nothing was measured yet.  The output can have `deepest` pictures on
    /// their way at the same time.
    pub fn new(deepest: u32) -> Self {
        Self {
            cpu: Took::new(),
            gpu: Took::new(),
            way: Took::new(),
            caution_ns: 0,
            taken_ns: [0; 2],
            waited_ns: [0; 2],
            waited: 0,
            late: false,
            in_vain: Again::new(),
            most_ns: u64::MAX,
            deepest,
            early: false,
            calm: 0,
        }
    }

    /// The compositor's thread needed this long, from the time it wanted to
    /// wake up until it had handed over the picture.
    pub fn cpu_took(&mut self, ns: u64) {
        self.cpu.push(ns);
        let fades = if self.way.last.is_empty() { FADES } else { FADES_WHEN_MEASURED };
        self.caution_ns -= self.caution_ns / fades;
        for ns in self.taken_ns.iter_mut().chain(&mut self.waited_ns) {
            *ns -= ns.div_ceil(CLOSES_FADES);
        }
    }

    /// Its GPU work took this long.  Only counts for outputs that don't say
    /// more ([`way_took`](Self::way_took)).
    pub fn gpu_took(&mut self, ns: u64) {
        self.gpu.push(ns);
    }

    /// From handing a picture over until the display could have shown it.
    ///
    /// That is longer than the compositor's own work on the graphics card,
    /// often several times: the work waits behind that of the running
    /// program, and some displays need another copy and a call to their
    /// driver.  Without counting that, pictures miss their refresh whenever
    /// the card is busy, and the one before is shown twice.
    pub fn way_took(&mut self, ns: u64) {
        let rest = self.cpu.last.middle().unwrap_or(0) + self.closes_ns();
        self.way.push_with_room(ns, self.most_ns.saturating_sub(rest));
    }

    /// A picture came too late.
    pub fn missed(&mut self) {
        self.caution_ns = (self.caution_ns + MISS_NS).min(MOST_CAUTION_NS);
        self.late = true;
    }

    /// A picture came too late for its refresh although the display's driver
    /// was given it before.
    ///
    /// So the driver takes pictures only until some time before a refresh, and
    /// that is at least as long as it had this one.  Where the call ended before
    /// the refresh, that is since its end: it is part of the way to the display
    /// ([`way_took`](Self::way_took)).  Any other call has waited for a refresh,
    /// and nobody knows since when the driver had the picture, only that it was
    /// too late when the call began.  A call that ends anywhere else was held up
    /// by something.
    pub fn refused(&mut self, given: Given, refresh_ns: u64) {
        let returned_ns = given.returned_ns + TOO_SOON_NS;
        let (longest, ns) = if given.returned_ns <= -NOT_WAITED_NS && given.counted_ns < -TOO_SOON_NS {
            (&mut self.taken_ns, given.returned_ns.unsigned_abs())
        } else if given.begun_ns < 0 && returned_ns >= 0 && returned_ns % refresh_ns.max(1) as i64 <= AWAKE_NS + TOO_SOON_NS {
            (&mut self.waited_ns, given.begun_ns.unsigned_abs())
        } else {
            return;
        };
        if ns > MOST_CLOSES_NS {
            return;
        }
        let [first, second] = *longest;
        *longest = [first.max(ns), second.max(ns.min(first))];
        if given.returned_ns <= -NOT_WAITED_NS {
            self.waited = 0;
        } else if ns > self.taken_ns[1] {
            self.waited += 1;
            if self.waited >= SURELY_WAITS {
                // Those that didn't wait were late by chance.
                self.taken_ns = [0; 2];
            }
        }
    }

    /// How long before a refresh the display's driver wants a picture.  What
    /// was seen only once may have been chance.
    pub fn closes_ns(&self) -> u64 {
        // A driver that takes late pictures without waiting never waits, so its
        // calls that ended after a refresh were only slow, unless there are many.
        match self.taken_ns[1] {
            0 => self.waited_ns[1],
            ns => ns,
        }
    }

    /// The same with the margin for everything: never more than the usual one
    /// on top of it, and never less the longer it is.
    fn closes_with_margin_ns(&self) -> u64 {
        let closes_ns = self.closes_ns();
        (closes_ns + MARGIN_NS).min(SURE_CLOSES_NS + SURE_MARGIN_NS).max(closes_ns + SURE_MARGIN_NS)
    }

    /// The longest time before a refresh that leaves the pictures one after
    /// the other.
    fn room_in_one(refresh_ns: u64) -> u64 {
        (refresh_ns / 10 * 9).max(LEAST_LEAD_NS)
    }

    /// What the last refreshes took, but for a few, and a margin.  `None` while
    /// too little is known.
    fn took(&self) -> Option<u64> {
        // A hitch every few seconds is cheaper than an old head pose in all
        // the other pictures.  More than that is seen: every picture that is
        // late doubles what the eyes follow.
        let cpu = self.cpu.high.filter(|_| self.cpu.last.len() >= 10)?;
        let card = self.way.high.or(self.gpu.high);
        Some(cpu + card.unwrap_or(0) + self.closes_with_margin_ns())
    }

    /// Decide whether pictures may start more than one refresh ahead.  Once
    /// per refresh.
    pub fn settle(&mut self, refresh_ns: u64) {
        self.most_ns = refresh_ns * u64::from(self.deepest > 1) + Self::room_in_one(refresh_ns);
        let fits = self.took().is_none_or(|took| took <= Self::room_in_one(refresh_ns));
        self.in_vain.push(u64::from(std::mem::take(&mut self.late) && !fits));
        if !self.early {
            let cpu = self.cpu.last.middle().unwrap_or(0);
            let room = Self::room_in_one(refresh_ns).saturating_sub(cpu + self.closes_ns());
            let too_long = self.way.last.above(room) >= TOO_LONG;
            // Fewer are late every second all the same, if the driver wants them
            // so early that not all fit.
            let late_again = self.closes_ns() > 0 && !fits && self.in_vain.largest() == Some(1);
            self.early = self.deepest > 1 && (too_long || late_again);
            self.calm = 0;
            return;
        }
        // Caution doesn't count here: it says that a picture was late, not that
        // the next ones need longer.  Beginning needs several pictures that are
        // longer than this without a margin, or late ones while it doesn't fit,
        // so it doesn't go back and forth.
        self.calm = if fits { self.calm + 1 } else { 0 };
        self.early = self.calm < CALM;
    }

    /// Pictures that may be on their way to the display at the same time.
    pub fn pictures_under_way(&self, refresh_ns: u64) -> u32 {
        if self.lead_ns(refresh_ns) > refresh_ns {
            2
        } else {
            1
        }
    }

    /// How long before the refresh to start.
    pub fn lead_ns(&self, refresh_ns: u64) -> u64 {
        let room = Self::room_in_one(refresh_ns);
        let needs = self.took().unwrap_or(FIRST_LEAD_NS) + self.caution_ns;
        if self.early && needs > room {
            // Never right after a refresh: whether the picture before has made
            // it to the display is only known a moment later.
            needs.clamp(refresh_ns + refresh_ns / 20, refresh_ns + room)
        } else {
            needs.clamp(LEAST_LEAD_NS, room)
        }
    }

    /// With less time than this before a refresh, a picture would most likely
    /// come too late for it.
    pub fn least_ns(&self, refresh_ns: u64) -> u64 {
        let usual = self.cpu.last.middle().zip(self.way.last.middle()).map_or(0, |(cpu, way)| cpu + way + self.closes_ns());
        let lead = self.lead_ns(refresh_ns);
        // Half of the time that is planned is often enough.
        (lead / 2).max(usual).min(lead)
    }
}

/// Time between two frames of a program with a limit of `cap` frames per
/// second (0: none), in whole refreshes: what the settings say about it.
pub fn frame_period_ns(refresh_ns: u64, cap: f32) -> u64 {
    let hz = (1e9 / refresh_ns.max(1) as f64) as f32;
    u64::from(openvrx_config::frame_limit::refreshes_per_frame(cap, hz)) * refresh_ns
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    /// A repeatable disturbance between -1 and 1.
    fn noise(n: u64) -> f64 {
        let x = (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f64 / (1u64 << 24) as f64;
        x * 2.0 - 1.0
    }

    #[test]
    fn a_clock_without_reports_runs_freely() {
        let clock = VsyncClock::new(10 * MS, 7, 1_000 * MS);
        assert_eq!(clock.next_after(1_000 * MS), Vsync { index: 8, time_ns: 1_010 * MS });
        assert_eq!(clock.next_after(1_000 * MS - 1), Vsync { index: 7, time_ns: 1_000 * MS });
        assert_eq!(clock.next_after(1_095 * MS), Vsync { index: 17, time_ns: 1_100 * MS });
        let vsync = clock.next_after(1_003 * MS);
        assert_eq!(clock.following(vsync), Vsync { index: 9, time_ns: 1_020 * MS });
        assert!(!clock.is_locked());
    }

    #[test]
    fn the_clock_finds_the_real_interval_and_phase() {
        // Called 90 Hz, but 89.53; reported with up to 0.3 ms of noise.
        let real = 1e9 / 89.53;
        let mut clock = VsyncClock::new(1_000_000_000 / 90, 0, 5_000 * MS);
        let at = |n: u64| 5_003.0 * 1e6 + n as f64 * real;
        for n in 0..200 {
            clock.observe((at(n) + noise(n) * 0.3e6) as u64);
        }
        assert!(clock.is_locked());
        assert!((clock.period_ns() as f64 - real).abs() < 8_000.0, "{}", clock.period_ns());
        for ahead in [200, 201, 210] {
            let vsync = clock.next_after((at(ahead) - 2e6) as u64);
            assert!((vsync.time_ns as f64 - at(ahead)).abs() < 0.2e6, "{ahead}: {} ns off", vsync.time_ns as f64 - at(ahead));
        }
    }

    #[test]
    fn missing_and_absurd_reports_change_nothing() {
        let mut clock = VsyncClock::new(10 * MS, 0, 0);
        for n in 0..30 {
            clock.observe(1_000 * MS + n * 10 * MS);
        }
        // Twenty refreshes without a word, one report in between, one twice
        // and one from the past.
        clock.observe(1_300 * MS + 4 * MS);
        clock.observe(1_500 * MS);
        clock.observe(1_500 * MS);
        clock.observe(1_200 * MS);
        let next = clock.next_after(1_505 * MS);
        assert_eq!(next.time_ns, 1_510 * MS);
        // Every refresh kept its number: 1000 ms was refresh 100.
        assert_eq!(next.index, 151);
    }

    #[test]
    fn another_rhythm_is_followed_after_a_few_refreshes() {
        let mut clock = VsyncClock::new(10 * MS, 0, 0);
        for n in 1..40 {
            clock.observe(n * 10 * MS);
        }
        // The display was switched off and on: half a refresh later now.
        for n in 41..60 {
            clock.observe(n * 10 * MS + 5 * MS);
        }
        assert_eq!(clock.next_after(600 * MS).time_ns, 605 * MS);
        // Numbers only go up.
        assert!(clock.next_after(600 * MS).index >= 60);
    }

    #[test]
    fn the_largest_values_are_found() {
        let mut recent = Recent::new(50);
        assert_eq!((recent.high(0.0), recent.lower_quarter()), (None, None));
        for n in 0..200u64 {
            recent.push((n * 37) % 100);
        }
        // Only the last fifty count.
        let mut sorted: Vec<u64> = (150..200u64).map(|n| (n * 37) % 100).collect();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(recent.high(0.0), Some(sorted[0]));
        assert_eq!(recent.high(0.04), Some(sorted[2]));
        assert_eq!(recent.high(0.1), Some(sorted[5]));
        assert_eq!(recent.middle(), Some(sorted[24]));
        // 13 of the 50 are not above it.
        assert_eq!(recent.lower_quarter(), Some(sorted[50 - 13]));
        assert_eq!(recent.above(sorted[7]), sorted.iter().filter(|v| **v > sorted[7]).count());
    }

    #[test]
    fn the_compositor_starts_as_late_as_it_can() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::new(2);
        assert_eq!(budget.lead_ns(refresh), FIRST_LEAD_NS);
        for n in 0..SAMPLES {
            // One refresh in all of them is slow.
            budget.cpu_took(if n == 50 { 6 * MS } else { 500_000 });
            budget.gpu_took(400_000);
        }
        assert_eq!(budget.lead_ns(refresh), 900_000 + MARGIN_NS);
        budget.missed();
        assert_eq!(budget.lead_ns(refresh), 900_000 + MARGIN_NS + MISS_NS);
        assert_eq!(budget.pictures_under_way(refresh), 1);
        for _ in 0..4_000 {
            budget.cpu_took(500_000);
        }
        assert!(budget.lead_ns(refresh) < 900_000 + MARGIN_NS + MISS_NS / 2);
        // It never takes the whole refresh, however long it needs.
        for _ in 0..90 {
            budget.cpu_took(50 * MS);
        }
        assert_eq!(budget.lead_ns(refresh), refresh / 10 * 9);
    }

    #[test]
    fn the_whole_way_to_the_display_counts_not_only_the_drawing() {
        let refresh = 6_944_444;
        let mut budget = WakeBudget::new(2);
        for _ in 0..SAMPLES {
            budget.cpu_took(900_000);
            budget.gpu_took(400_000);
        }
        assert_eq!(budget.lead_ns(refresh), 1_300_000 + MARGIN_NS);
        // The card is busy with a game: the same drawing is ready later.
        for _ in 0..SAMPLES {
            budget.way_took(3_500_000);
        }
        assert_eq!(budget.lead_ns(refresh), 4_400_000 + MARGIN_NS, "at 144 Hz there is still room for that");
    }

    /// Let so many refreshes pass whose pictures take this long to the display.
    fn pass(budget: &mut WakeBudget, refresh: u64, count: usize, way: u64) {
        for _ in 0..count {
            budget.cpu_took(500_000);
            budget.way_took(way);
            budget.settle(refresh);
        }
    }

    #[test]
    fn a_way_that_does_not_fit_into_a_refresh_is_begun_in_the_one_before() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::new(2);
        pass(&mut budget, refresh, SAMPLES, 2 * MS);
        // A few hitches are no reason to show older head poses.
        pass(&mut budget, refresh, TOO_LONG - 1, 14 * MS);
        assert_eq!((budget.pictures_under_way(refresh), budget.lead_ns(refresh)), (1, refresh / 10 * 9));
        pass(&mut budget, refresh, 1, 14 * MS);
        assert_eq!((budget.pictures_under_way(refresh), budget.lead_ns(refresh)), (2, 14_500_000 + MARGIN_NS));
        // As soon as the last ones needed less, so do the next, and they are
        // begun one after the other.
        pass(&mut budget, refresh, SAMPLES, 2 * MS);
        assert_eq!((budget.pictures_under_way(refresh), budget.lead_ns(refresh)), (1, 2_500_000 + MARGIN_NS));
        // After a while of that, a few hitches are only hitches again.
        pass(&mut budget, refresh, CALM as usize, 2 * MS);
        pass(&mut budget, refresh, TOO_LONG - 1, 14 * MS);
        assert_eq!(budget.pictures_under_way(refresh), 1);
        // An output that takes one picture at a time isn't given two.
        let mut single = WakeBudget::new(1);
        pass(&mut single, refresh, SAMPLES, 14 * MS);
        assert_eq!((single.pictures_under_way(refresh), single.lead_ns(refresh)), (1, refresh / 10 * 9));
    }

    #[test]
    fn a_way_at_the_limit_does_not_go_back_and_forth() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::new(2);
        // Every other one is too long, the others are not.
        let mut changes = 0;
        for n in 0..20 * SAMPLES {
            let before = budget.pictures_under_way(refresh);
            pass(&mut budget, refresh, 1, if n % 2 == 0 { 9_700_000 } else { 8_500_000 });
            changes += u32::from(budget.pictures_under_way(refresh) != before);
        }
        assert_eq!((budget.pictures_under_way(refresh), changes), (2, 1));
    }

    #[test]
    fn two_pictures_are_under_way_only_if_they_are_begun_that_early() {
        for refresh in [16_666_667, 11_169_515, 8_333_333, 6_944_444] {
            let mut budget = WakeBudget::new(2);
            for way in (MS / 2..2 * refresh).step_by(100_000) {
                pass(&mut budget, refresh, SAMPLES + CALM as usize, way);
                let (lead, under_way) = (budget.lead_ns(refresh), budget.pictures_under_way(refresh));
                match under_way {
                    1 => assert!(lead <= refresh / 10 * 9, "{way}: {lead} of {refresh}"),
                    _ => assert!(lead > refresh + refresh / 25, "{way}: {lead} of {refresh}"),
                }
            }
            assert_eq!(budget.pictures_under_way(refresh), 2);
        }
    }

    #[test]
    fn a_way_that_fits_again_ends_it_also_after_a_late_picture_and_at_a_high_rate() {
        // 6.1 of 6.9 ms, which leaves little room, but enough.
        let refresh = 6_944_444;
        let mut budget = WakeBudget::new(2);
        pass(&mut budget, refresh, SAMPLES, 9 * MS);
        assert_eq!(budget.pictures_under_way(refresh), 2);
        (0..10).for_each(|_| budget.missed());
        pass(&mut budget, refresh, STRETCHES * STRETCH + CALM as usize, 5 * MS);
        assert!(!budget.early, "it never ends");
    }

    #[test]
    fn a_late_picture_is_soon_forgotten_where_the_way_is_measured() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::new(2);
        pass(&mut budget, refresh, SAMPLES, 4 * MS);
        let usual = budget.lead_ns(refresh);
        // Now and then one, with nothing in common, and a few in a row.
        for late in [1, 1, 1, 5, 1] {
            for _ in 0..late {
                budget.missed();
                pass(&mut budget, refresh, 10, 4 * MS);
            }
            pass(&mut budget, refresh, 9 * FADES_WHEN_MEASURED as usize, 4 * MS);
            assert!(budget.lead_ns(refresh) < usual + MISS_NS / 10, "{} instead of {usual}", budget.lead_ns(refresh));
        }
    }

    #[test]
    fn what_takes_long_about_every_second_is_planned_for_and_a_few_hitches_are_not() {
        let refresh = 11_111_111;
        let usual = 500_000 + MS + MARGIN_NS;
        for (every, planned) in [(60, usual + 2 * MS), (96, usual + 2 * MS), (STRETCH, usual + 2 * MS), (600, usual), (1200, usual)] {
            let mut budget = WakeBudget::new(2);
            let mut leads = Recent::new(SAMPLES);
            for n in 0..6_000 {
                pass(&mut budget, refresh, 1, if n % every == 0 { 3 * MS } else { MS });
                if n >= 1_000 && n % 29 == 0 {
                    leads.push(budget.lead_ns(refresh));
                }
            }
            assert_eq!(leads.middle(), Some(planned), "every {every}");
            // Nothing of it stays.
            pass(&mut budget, refresh, STRETCHES * STRETCH, MS);
            assert_eq!(budget.lead_ns(refresh), usual, "every {every}");
        }
    }

    /// A picture that came too late although the driver had it so long before.
    fn given(before_ns: i64, returned_ns: i64) -> Given {
        Given { begun_ns: -before_ns, returned_ns, counted_ns: returned_ns }
    }

    #[test]
    fn a_driver_that_wants_pictures_a_while_before_the_refresh_gets_them_then() {
        let refresh = 11_111_111;
        let ms = MS as i64;
        let mut budget = WakeBudget::new(2);
        pass(&mut budget, refresh, SAMPLES, MS);
        let usual = budget.lead_ns(refresh);
        // Given after the refresh, much too early to be refused, in calls that
        // were held up, and in one that ended so shortly before the refresh that
        // it may have been after it.
        for given in [given(-ms, 2 * ms), given(5 * ms, 0), given(ms, 3 * ms), given(ms, 14 * ms), given(ms, -300_000)] {
            (0..3).for_each(|_| budget.refused(given, refresh));
            assert_eq!(budget.lead_ns(refresh), usual, "{given:?}");
        }
        // Once may be chance.
        budget.refused(given(1_700_000, 100_000), refresh);
        assert_eq!(budget.lead_ns(refresh), usual);
        // The call came back a while after the refresh, or at the next one.
        budget.refused(given(1_200_000, 1_800_000), refresh);
        let less_margin = MARGIN_NS - SURE_MARGIN_NS;
        assert_eq!(budget.lead_ns(refresh), usual + 1_200_000 - less_margin);
        budget.refused(given(1_500_000, 11_200_000), refresh);
        assert_eq!(budget.lead_ns(refresh), usual + 1_500_000 - less_margin);
        assert!(budget.least_ns(refresh) >= 1_500_000 + 1_500_000, "a picture begun later would be refused");
        // It is kept for a while, but not for good.
        pass(&mut budget, refresh, 5_400, MS);
        assert!(budget.lead_ns(refresh) > usual + 1_200_000 - less_margin);
        pass(&mut budget, refresh, 5 * CLOSES_FADES as usize, MS);
        assert!(budget.lead_ns(refresh) < usual + 50_000);
    }

    #[test]
    fn a_driver_that_takes_late_pictures_without_waiting_wants_them_since_the_call_ended() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::new(2);
        pass(&mut budget, refresh, SAMPLES, MS);
        let usual = budget.lead_ns(refresh);
        // The driver's count came only after the refresh, so the picture may
        // have been in time.
        let unsure = Given { counted_ns: 50_000, ..given(1_600_000, -1_400_000) };
        (0..3).for_each(|_| budget.refused(unsure, refresh));
        // No display wants them that early.
        (0..3).for_each(|_| budget.refused(given(3_500_000, -3_300_000), refresh));
        // Once may be chance.
        budget.refused(given(1_700_000, -1_500_000), refresh);
        assert_eq!((budget.lead_ns(refresh), budget.closes_ns()), (usual, 0));
        // The time in the call is part of the way already.
        budget.refused(given(3_500_000, -1_300_000), refresh);
        assert_eq!(budget.closes_ns(), 1_300_000);
        assert_eq!(budget.lead_ns(refresh), usual + 1_300_000 - (MARGIN_NS - SURE_MARGIN_NS));
        // It never waits, so these were only slow.
        (0..3).for_each(|_| budget.refused(given(2_600_000, 1_100_000), refresh));
        assert_eq!(budget.closes_ns(), 1_300_000);
        // Nor does it say anything that a picture came later than it wants them.
        (0..9).for_each(|_| budget.refused(given(100_000, 100_000), refresh));
        assert_eq!(budget.closes_ns(), 1_300_000);
        // Another one that didn't wait, so counting starts again.
        budget.refused(given(1_400_000, -1_200_000), refresh);
        (0..3).for_each(|_| budget.refused(given(2_600_000, 1_100_000), refresh));
        assert_eq!(budget.closes_ns(), 1_300_000);
        // Too many for chance: it does wait.
        budget.refused(given(2_600_000, 1_100_000), refresh);
        assert_eq!(budget.closes_ns(), 2_600_000);
    }

    #[test]
    fn a_known_deadline_takes_the_place_of_a_part_of_the_margin() {
        let margin = |closes_ns| {
            let budget = WakeBudget { waited_ns: [closes_ns; 2], ..WakeBudget::new(2) };
            budget.closes_with_margin_ns()
        };
        // As it always was where little or nothing is known of one.
        for closes_ns in [0, 100_000, 300_000, 600_000] {
            assert_eq!(margin(closes_ns), closes_ns + MARGIN_NS);
        }
        for closes_ns in (0..MOST_CLOSES_NS).step_by(50_000) {
            assert!(margin(closes_ns) <= closes_ns + MARGIN_NS, "pictures are begun earlier than with the whole margin: {closes_ns}");
            assert!(margin(closes_ns) <= margin(closes_ns + 50_000), "a longer deadline makes them begin later: {closes_ns}");
        }
        assert_eq!(margin(SURE_CLOSES_NS), SURE_CLOSES_NS + SURE_MARGIN_NS);
        assert_eq!(margin(1_500_000), 1_500_000 + SURE_MARGIN_NS);
    }

    #[test]
    fn a_way_that_only_fits_without_what_the_driver_wants_is_begun_a_refresh_earlier() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::new(2);
        pass(&mut budget, refresh, SAMPLES, 8 * MS);
        assert_eq!(budget.pictures_under_way(refresh), 1);
        (0..2).for_each(|_| budget.refused(given(1_800_000, 0), refresh));
        pass(&mut budget, refresh, 1, 8 * MS);
        assert_eq!(budget.pictures_under_way(refresh), 2);
        // The usual one fits, the longest of every second doesn't.
        let mut budget = WakeBudget::new(2);
        for n in 0..5 * STRETCH {
            let long = n % 100 == 0;
            pass(&mut budget, refresh, 1, if long { 8 * MS } else { 7 * MS });
            if long && budget.pictures_under_way(refresh) == 1 {
                budget.missed();
                budget.refused(given(1_800_000, 0), refresh);
            }
        }
        assert_eq!(budget.pictures_under_way(refresh), 2);
    }

    #[test]
    fn caps_are_whole_refreshes() {
        let refresh = 1_000_000_000 / 90;
        for (cap, refreshes) in [(0.0, 1), (90.0, 1), (120.0, 1), (72.0, 1), (53.0, 2), (45.0, 2), (30.0, 3), (f32::NAN, 1), (1e-20, 1000)] {
            assert_eq!(frame_period_ns(refresh, cap), refreshes * refresh, "{cap}");
        }
    }
}
