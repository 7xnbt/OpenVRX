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

    /// The smallest one, or `None` before the first.
    pub fn low(&self) -> Option<u64> {
        self.values.iter().min().copied()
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
}

/// How early the compositor starts before anything was measured.
const FIRST_LEAD_NS: u64 = 4_000_000;
/// Added to the measured times for what varies: waking up, other programs.
const MARGIN_NS: u64 = 600_000;
/// Never start later than this before the refresh.
const LEAST_LEAD_NS: u64 = 1_200_000;
/// What one missed refresh adds, and the most they add together.
const MISS_NS: u64 = 400_000;
const MOST_CAUTION_NS: u64 = 4_000_000;

/// How long before a refresh the compositor has to start.
///
/// The later it starts, the newer the head pose; but a picture that is late
/// by a microsecond is shown a whole refresh later.  So it starts as early as
/// nearly all of the last refreshes needed, a little earlier after a miss, and
/// gets bolder again when all goes well.
#[derive(Debug, Clone)]
pub struct WakeBudget {
    cpu: Recent,
    gpu: Recent,
    caution_ns: u64,
}

impl Default for WakeBudget {
    fn default() -> Self {
        Self { cpu: Recent::new(90), gpu: Recent::new(90), caution_ns: 0 }
    }
}

impl WakeBudget {
    /// The compositor's thread needed this long, from the time it wanted to
    /// wake up until it had handed over the picture.
    pub fn cpu_took(&mut self, ns: u64) {
        self.cpu.push(ns);
        self.caution_ns -= self.caution_ns / 256;
    }

    /// Its GPU work took this long.
    pub fn gpu_took(&mut self, ns: u64) {
        self.gpu.push(ns);
    }

    /// A picture came too late.
    pub fn missed(&mut self) {
        self.caution_ns = (self.caution_ns + MISS_NS).min(MOST_CAUTION_NS);
    }

    /// How long before the refresh to start.
    pub fn lead_ns(&self, refresh_ns: u64) -> u64 {
        let most = (refresh_ns / 10 * 7).max(LEAST_LEAD_NS);
        if self.cpu.len() < 10 {
            return (FIRST_LEAD_NS + self.caution_ns).clamp(LEAST_LEAD_NS, most);
        }
        // Two late pictures in a second are cheaper than an old head pose in
        // all the others.
        let usual = self.cpu.high(0.03).unwrap_or(0) + self.gpu.high(0.03).unwrap_or(0);
        (usual + MARGIN_NS + self.caution_ns).clamp(LEAST_LEAD_NS, most)
    }
}

/// Time between two frames of a program that may draw `cap` frames per
/// second (0: as many as the display shows), in whole refreshes and never
/// faster than allowed.
pub fn frame_period_ns(refresh_ns: u64, cap: f32) -> u64 {
    if !cap.is_finite() || cap <= 0.0 {
        return refresh_ns;
    }
    let wanted = 1e9 / f64::from(cap);
    let refreshes = ((wanted / refresh_ns.max(1) as f64) - 1e-3).ceil().clamp(1.0, 1000.0);
    refreshes as u64 * refresh_ns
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
        assert_eq!(recent.high(0.0), None);
        for n in 0..200u64 {
            recent.push((n * 37) % 100);
        }
        // Only the last fifty count.
        let mut sorted: Vec<u64> = (150..200u64).map(|n| (n * 37) % 100).collect();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(recent.high(0.0), Some(sorted[0]));
        assert_eq!(recent.high(0.04), Some(sorted[2]));
        assert_eq!(recent.high(0.1), Some(sorted[5]));
    }

    #[test]
    fn the_compositor_starts_as_late_as_it_can() {
        let refresh = 11_111_111;
        let mut budget = WakeBudget::default();
        assert_eq!(budget.lead_ns(refresh), FIRST_LEAD_NS);
        for n in 0..90 {
            // One refresh in a hundred is slow.
            budget.cpu_took(if n == 50 { 6 * MS } else { 500_000 });
            budget.gpu_took(400_000);
        }
        assert_eq!(budget.lead_ns(refresh), 900_000 + MARGIN_NS);
        budget.missed();
        assert_eq!(budget.lead_ns(refresh), 900_000 + MARGIN_NS + MISS_NS);
        for _ in 0..2_000 {
            budget.cpu_took(500_000);
        }
        assert!(budget.lead_ns(refresh) < 900_000 + MARGIN_NS + MISS_NS / 2);
        // It never takes the whole refresh, however long it needs.
        for _ in 0..90 {
            budget.cpu_took(50 * MS);
        }
        assert_eq!(budget.lead_ns(refresh), refresh / 10 * 7);
    }

    #[test]
    fn caps_are_whole_refreshes_and_never_exceeded() {
        let refresh = 1_000_000_000 / 90;
        assert_eq!(frame_period_ns(refresh, 0.0), refresh);
        assert_eq!(frame_period_ns(refresh, 90.0), refresh);
        assert_eq!(frame_period_ns(refresh, 120.0), refresh);
        assert_eq!(frame_period_ns(refresh, 89.0), 2 * refresh);
        assert_eq!(frame_period_ns(refresh, 45.0), 2 * refresh);
        assert_eq!(frame_period_ns(refresh, 40.0), 3 * refresh);
        assert_eq!(frame_period_ns(refresh, f32::NAN), refresh);
        assert_eq!(frame_period_ns(refresh, 1e-20), 1000 * refresh);
    }
}
