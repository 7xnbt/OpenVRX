//! An even clock through the arrivals of a camera's pictures.
//!
//! A camera takes its pictures evenly, but they arrive unevenly: the USB
//! bus, the driver's thread and Windows hold each up for another while, and
//! never the other way round.  Taken as they come, a head that turns with 100
//! degrees a second would see the room jump by a tenth of a degree for every
//! millisecond.  So this lays a straight line through the last arrivals and
//! says when each picture would have come without that.
//!
//! The camera's own counter isn't used: drivers leave pictures out, and
//! whether they count those isn't known, and that of some starts over at 16.
//! Which picture one is follows from when it comes.
//!
//! A driver may pause its camera for a moment, and the rhythm may go on at
//! another point after that.  So a gap where there usually is none puts the
//! line in doubt: the next few arrivals tell whether it still holds, and what
//! doesn't fit it meanwhile counts as it came.  If it doesn't hold, only its
//! period is kept, until there are enough arrivals for a line of their own.
//!
//! Arrivals that jitter by much of the time between two pictures, as those of
//! a driver that looks for them now and then, are left to [`Steps`].

use std::collections::VecDeque;

use self::steps::Steps;

mod steps;

/// So many arrivals are looked at, the longest first: the longer, the evener;
/// but a camera may change its rate with the light.  The longest that still
/// fits the newest arrivals counts.
const LONGER: [usize; 2] = [128, 64];
const SHORTEST: usize = 32;
/// So few arrivals are enough to begin with, and to begin anew so many of the
/// last ones are kept.
const FEWEST: usize = 8;
const AFRESH: usize = 20;
/// The newest arrivals, by which a window is judged.
const NEWEST: usize = 12;
/// A picture may come late by this part of a period, and early by the rest,
/// and is still taken for the one it is.
const LATE: f64 = 0.8;
/// The arrivals are even if half of them are within this part of a period.
const EVEN: f64 = 0.09;
/// Two pictures that seem to be one, twice within so many pictures, mean that
/// the rate has changed.
const CLASHES: usize = 6;
/// After a break this long (nanoseconds) everything starts over.
const BREAK_NS: u64 = 400_000_000;
/// A gap longer than this many periods puts the line in doubt; a shorter one
/// is a picture that was held up.
const GAP: f64 = 1.75;
/// Only if there is at most one in so many pictures, and there were so many.
const SELDOM: usize = 40;
/// After it so many arrivals tell whether the rhythm goes on as before.
const DOUBTED: usize = 3;
/// So many in a row that are off tell the same without a gap.
const ASTRAY: usize = 5;
/// Off is what differs by more than this part of a period, and by more than
/// so many times the spread.
const OFF: [f64; 2] = [0.1, 4.0];
/// By how much (nanoseconds) the newest arrivals may be off on average, on
/// top of what their spread explains.
const OFF_NS: f64 = 300_000.0;

/// A line through arrivals: when the picture with a number comes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    /// Nanoseconds between two pictures.
    period: f64,
    /// When picture 0 comes, in nanoseconds since [`ArrivalClock::base_ns`].
    start: f64,
    /// Half of the arrivals are this close to it, in nanoseconds.
    spread: f64,
}

impl Line {
    fn at(&self, number: i64) -> f64 {
        self.start + self.period * number as f64
    }

    /// Which picture came at this time.
    fn number(&self, at: f64) -> i64 {
        ((at - self.start) / self.period + 1.0 - LATE).floor() as i64
    }

    /// When the picture that came at this time would come, if it may be early
    /// as well as late.
    fn nearest(&self, at: f64) -> f64 {
        self.at(((at - self.start) / self.period).round() as i64)
    }

    /// From when on an arrival doesn't fit it, early or late.
    fn tolerance(&self) -> f64 {
        (self.period * OFF[0]).max(self.spread * OFF[1])
    }

    /// Whether a picture that came at this time fits it, whichever it is.
    fn fits(&self, at: f64) -> bool {
        (at - self.nearest(at)).abs() <= self.tolerance()
    }

    /// With the period `period` through the middle of these arrivals.
    fn with_period(period: f64, arrivals: &[(i64, f64)]) -> Self {
        let line = Self { period, start: 0.0, spread: 0.0 };
        let (start, spread) = line.off(arrivals);
        Self { start, spread, ..line }
    }

    /// Through these arrivals, without those that are far off.
    fn through(arrivals: &[(i64, f64)]) -> Option<Self> {
        let first = Self::least_squares(arrivals.iter())?;
        let (middle, spread) = first.off(arrivals);
        let near = |(number, at): &&(i64, f64)| (at - first.at(*number) - middle).abs() <= spread * 2.0 + OFF_NS;
        let line = Self::least_squares(arrivals.iter().filter(near))?;
        Some(Self { spread: line.off(arrivals).1, ..line })
    }

    fn least_squares<'a>(arrivals: impl Iterator<Item = &'a (i64, f64)> + Clone) -> Option<Self> {
        let count = arrivals.clone().count() as f64;
        let (sum_n, sum_t) = arrivals.clone().fold((0.0, 0.0), |(n, t), (number, at)| (n + *number as f64, t + at));
        let (mean_n, mean_t) = (sum_n / count, sum_t / count);
        let (mut across, mut along) = (0.0, 0.0);
        for (number, at) in arrivals {
            let n = *number as f64 - mean_n;
            across += n * (at - mean_t);
            along += n * n;
        }
        let period = across / along;
        (period.is_finite() && period > 0.0).then_some(Self { period, start: mean_t - period * mean_n, spread: 0.0 })
    }

    /// How far the arrivals are off it: the median, and the median distance
    /// from that.
    fn off(&self, arrivals: &[(i64, f64)]) -> (f64, f64) {
        let mut off: Vec<f64> = arrivals.iter().map(|(number, at)| at - self.at(*number)).collect();
        let middle = median(&mut off);
        off.iter_mut().for_each(|off| *off = (*off - middle).abs());
        (middle, median(&mut off))
    }
}

/// Whether nearly all pictures are an even number apart: then the period is
/// really twice as long.
fn halved(arrivals: &[(i64, f64)]) -> bool {
    let odd = arrivals.windows(2).filter(|pair| (pair[1].0 - pair[0].0) % 2 != 0).count();
    odd * 8 < arrivals.len()
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f64::total_cmp).1
}

/// See the module.
#[derive(Default)]
pub(super) struct ArrivalClock {
    /// The first arrival; the others are counted from there, so that their
    /// fractions keep their precision.
    base_ns: u64,
    /// The pictures' numbers and arrivals, oldest first.
    arrivals: VecDeque<(i64, f64)>,
    line: Option<Line>,
    /// How many pictures ago two seemed to be the same one.
    clashed: usize,
    /// The last arrival.
    last: Option<f64>,
    /// The arrivals since a gap after which the line may not hold any more.
    doubted: Vec<f64>,
    /// The period from before the rhythm went on at another point.
    period: Option<f64>,
    /// How often that happened.
    jumps: u32,
    steps: Steps,
}

impl ArrivalClock {
    /// A picture arrived.  Returns when it would have come if all had been
    /// held up for the same while; `None` while the camera isn't even.
    pub fn arrived(&mut self, at_ns: u64) -> Option<u64> {
        let last = self.last.map(|at| self.base_ns + at as u64);
        if last.is_none_or(|last| at_ns <= last || at_ns - last > BREAK_NS) {
            *self = Self { base_ns: at_ns, clashed: CLASHES, jumps: self.jumps, ..Self::default() };
        }
        let at = (at_ns - self.base_ns) as f64;
        let gap = at - self.last.replace(at).unwrap_or(at);
        // Nobody else is needed once there is a line through many.
        self.steps.arrived(at, self.arrivals.len() < LONGER[1]);
        if let Some(line) = self.steps.line() {
            (self.line, self.period, self.clashed) = (None, None, CLASHES);
            self.doubted.clear();
            self.arrivals.clear();
            self.arrivals.push_back((0, at));
            return Some(self.base_ns + line.nearest(at).max(0.0) as u64);
        }
        let even = match self.line {
            Some(line) if !self.doubted.is_empty() || self.is_unusual(gap, &line) => self.doubt(at, &line),
            _ => self.count(at),
        };
        even.map(|even| self.base_ns + even.max(0.0) as u64)
    }

    /// Whether there is a gap before a picture although this camera leaves
    /// out hardly any.
    fn is_unusual(&self, gap: f64, line: &Line) -> bool {
        let gaps = || self.arrivals.iter().zip(self.arrivals.iter().skip(1)).filter(|(a, b)| b.0 - a.0 > 1).count();
        gap > line.period * GAP && self.arrivals.len() >= SELDOM && gaps() * SELDOM <= self.arrivals.len()
    }

    /// Another picture came since a gap that put the line in doubt.
    fn doubt(&mut self, at: f64, line: &Line) -> Option<f64> {
        self.doubted.push(at);
        if self.doubted.len() < DOUBTED {
            return line.fits(at).then(|| line.nearest(at));
        }
        let since = std::mem::take(&mut self.doubted);
        let now = Self::numbered(&since, line.period);
        if line.fits(Line::with_period(line.period, &now).start) {
            // They belong to it after all.
            return since.into_iter().map(|at| self.count(at)).last()?;
        }
        self.jump(now, line.period)
    }

    /// Number a few arrivals in a row that are this far apart, or a multiple
    /// of it.
    fn numbered(arrivals: &[f64], period: f64) -> Vec<(i64, f64)> {
        arrivals.iter().map(|at| (((at - arrivals[0]) / period).round() as i64, *at)).collect()
    }

    /// The rhythm goes on at another point, since these arrivals.
    fn jump(&mut self, since: Vec<(i64, f64)>, period: f64) -> Option<f64> {
        let line = Line::with_period(period, &since);
        let even = since.last().map(|(number, _)| line.at(*number));
        self.arrivals = since.into();
        (self.line, self.period, self.clashed) = (Some(line), Some(period), CLASHES);
        // What it has seen doesn't belong together any more.
        self.steps = Steps::default();
        self.jumps += 1;
        even
    }

    /// Number a picture and lay the line anew.  Returns when it would have
    /// come.
    fn count(&mut self, at: f64) -> Option<f64> {
        let last = self.arrivals.back().map_or(-1, |(number, _)| *number);
        let number = match &self.line {
            Some(line) => line.number(at),
            None => last + 1,
        };
        self.clashed = self.clashed.saturating_add(1);
        if number <= last && std::mem::take(&mut self.clashed) < CLASHES {
            // Twice in a row: there are more pictures than there were.
            self.line = None;
            self.arrivals.drain(..self.arrivals.len() - 1);
        }
        let number = if number <= last && !self.give_back(at) { last + 1 } else { number.max(last) };
        self.arrivals.push_back((number, at));
        while self.arrivals.len() > LONGER[0] {
            self.arrivals.pop_front();
        }
        if let Some(line) = self.line.filter(|_| self.period.is_none() && self.arrivals.len() > SHORTEST) {
            let newest: Vec<f64> = self.arrivals.iter().skip(self.arrivals.len() - ASTRAY).map(|(_, at)| *at).collect();
            let now = Self::numbered(&newest, line.period);
            let is_even = Line::with_period(line.period, &now).spread < line.period * EVEN;
            if is_even && !newest.iter().any(|at| line.fits(*at)) {
                return self.jump(now, line.period);
            }
        }
        self.line = self.fitting().or_else(|| self.afresh());
        let (line, (number, _)) = (self.line?, self.arrivals.back()?);
        let even = line.at(*number);
        // What is this far off was taken for another picture, and nothing
        // comes early.
        (-line.tolerance()..line.period * LATE).contains(&(at - even)).then_some(even)
    }

    /// How often the rhythm went on at another point.
    pub fn jumps(&self) -> u32 {
        self.jumps
    }

    /// Nanoseconds between two pictures, and how far half of the arrivals are
    /// off, once that is known.
    pub fn rhythm(&self) -> Option<(f64, f64)> {
        self.steps.line().or(self.line.as_ref()).map(|line| (line.period, line.spread))
    }

    /// A picture at `at` seems to be the one the last is counted as.  If that
    /// one came so late that it was taken for this, count it as the one
    /// before, or forget it if there is no room for it.  Otherwise this one is
    /// early, and nothing changes: returns false.
    fn give_back(&mut self, at: f64) -> bool {
        let (Some(line), Some((number, last_at))) = (self.line, self.arrivals.back().copied()) else { return false };
        let last_late = last_at - line.at(number - 1);
        let this_early = line.at(number + 1) - at;
        if this_early < last_late {
            return false;
        }
        let before = self.arrivals.len().checked_sub(2).map(|at| self.arrivals[at].0);
        self.arrivals.pop_back();
        if before.is_none_or(|before| before < number - 1) {
            self.arrivals.push_back((number - 1, last_at));
        }
        true
    }

    /// The line through the longest window that the newest arrivals agree
    /// with.
    fn fitting(&mut self) -> Option<Line> {
        self.line?;
        let arrivals = &*self.arrivals.make_contiguous();
        if arrivals.len() >= SHORTEST {
            self.period = None;
        }
        if let Some(period) = self.period {
            let line = Line::with_period(period, arrivals);
            return (line.spread < period * EVEN).then_some(line);
        }
        let last = |count: usize| &arrivals[arrivals.len().saturating_sub(count)..];
        // How much they jitter, whatever the rate did before.
        let short = Line::through(last(SHORTEST))?;
        let agrees = |line: &Line| {
            let (off, _) = line.off(last(NEWEST));
            // Nothing arrives before its time, but several in a row may be
            // held up.
            line.spread < short.spread * 1.5 + OFF_NS && (-OFF_NS - short.spread * 1.5..OFF_NS + short.spread * 3.0).contains(&off)
        };
        let long = LONGER.into_iter().filter(|window| *window / 2 < arrivals.len());
        let line = long.filter_map(|window| Line::through(last(window))).find(agrees).unwrap_or(short);
        (line.spread < line.period * EVEN && !halved(last(SHORTEST))).then_some(line)
    }

    /// Number the last arrivals anew.
    fn afresh(&mut self) -> Option<Line> {
        self.period = None;
        while self.arrivals.len() > AFRESH {
            self.arrivals.pop_front();
        }
        if self.arrivals.len() < FEWEST {
            return None;
        }
        let times: Vec<f64> = self.arrivals.iter().map(|(_, at)| *at).collect();
        let mut apart: Vec<f64> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let usual = median(&mut apart);
        // Half of it, for a camera that leaves out every other picture most
        // of the time, but not always.
        for period in [usual, usual / 2.0] {
            // From one to the next along those that weren't held up.
            let (mut number, mut on_time) = (0, times[0]);
            let mut numbered = vec![(0, times[0])];
            for at in &times[1..] {
                let steps = (((at - on_time) / period + 1.0 - LATE).floor()).max(1.0);
                let late = at - on_time - steps * period;
                on_time = if late > 0.0 { at - late * 0.8 } else { *at };
                number += steps as i64;
                numbered.push((number, *at));
            }
            let Some(mut line) = Line::through(&numbered) else { continue };
            // With a line the numbers are clearer.
            for _ in 0..2 {
                numbered.iter_mut().for_each(|(number, at)| *number = line.number(*at));
                let Some(better) = Line::through(&numbered) else { break };
                line = better;
            }
            if numbered.windows(2).all(|pair| pair[0].0 < pair[1].0) && !halved(&numbered) && line.spread < line.period * EVEN {
                self.arrivals = numbered.into();
                return Some(line);
            }
        }
        None
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Numbers that look random and are the same every time.
    pub struct Dice(pub u64);

    impl Dice {
        /// From 0 to 1.
        pub fn roll(&mut self) -> f64 {
            // SplitMix64: numbers in a row have nothing to do with each other.
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((mixed ^ (mixed >> 31)) >> 33) as f64 / (1u64 << 31) as f64
        }

        /// How long USB and Windows hold a picture up, in nanoseconds:
        /// usually up to two milliseconds, now and then up to twelve.
        pub fn held_up(&mut self) -> u64 {
            let usual = self.roll() * self.roll() * 4e6;
            (usual + if self.roll() < 0.06 { self.roll() * 10e6 } else { 0.0 }) as u64
        }
    }

    /// Send pictures taken at these times through a clock, and return how far
    /// (milliseconds) each is off from the average, without the first ones.
    fn off(taken: impl Iterator<Item = f64>, seed: u64) -> (Vec<f64>, Vec<f64>) {
        let (mut clock, mut dice) = (ArrivalClock::default(), Dice(seed));
        let (mut even, mut raw) = (Vec::new(), Vec::new());
        for taken in taken {
            let arrives = taken as u64 + 40_000_000 + dice.held_up();
            let at = clock.arrived(arrives).unwrap_or(arrives);
            even.push((at as f64 - taken) / 1e6);
            raw.push((arrives as f64 - taken) / 1e6);
        }
        let without_mean = |values: &[f64]| {
            let late = &values[60..];
            let mean = late.iter().sum::<f64>() / late.len() as f64;
            late.iter().map(|value| (value - mean).abs()).collect()
        };
        (without_mean(&even), without_mean(&raw))
    }

    fn worst(values: &[f64]) -> f64 {
        values.iter().copied().fold(0.0, f64::max)
    }

    fn average(values: &[f64]) -> f64 {
        values.iter().sum::<f64>() / values.len() as f64
    }

    #[test]
    fn jittering_arrivals_become_even() {
        for seed in 1..20 {
            let (even, raw) = off((0..1500).map(|n| 5e9 + n as f64 * 1e9 / 46.6), seed);
            assert!(worst(&raw) > 5.0, "the arrivals jitter: {}", worst(&raw));
            assert!(worst(&even) < 1.5 && average(&even) < 0.3, "seed {seed}: {} {}", worst(&even), average(&even));
        }
    }

    #[test]
    fn pictures_that_were_left_out_dont_matter() {
        for seed in 1..20 {
            let mut left_out = Dice(seed + 100);
            // About every fourth, and sometimes several.
            let taken: Vec<f64> = (0..2000).filter(|_| left_out.roll() > 0.23).map(|n| 5e9 + n as f64 * 1e9 / 60.0).collect();
            let (even, _) = off(taken.into_iter(), seed);
            assert!(worst(&even) < 1.5 && average(&even) < 0.3, "seed {seed}: {} {}", worst(&even), average(&even));
        }
        // Every other one, then all.
        let taken = (0..200).map(|n| n * 2).chain(400..700).map(|n| 5e9 + n as f64 * 1e9 / 60.0);
        let (even, _) = off(taken, 7);
        // What is told of the first half second after that isn't even yet.
        assert!(worst(&even[170..]) < 1.5, "{}", worst(&even[170..]));
    }

    #[test]
    fn arrivals_in_coarse_steps_become_even_too() {
        for (hz, left_out, step) in [(46.6, 0.0, 8.0), (46.6, 0.0, 11.1), (46.6, 0.0, 15.6), (59.5, 0.23, 8.0), (59.5, 0.23, 11.1)] {
            let (mut clock, mut dice) = (ArrivalClock::default(), Dice(3));
            let (mut even, mut raw, mut last) = (Vec::new(), Vec::new(), 0);
            for n in 0..2000 {
                let taken = 5e9 + f64::from(n) * 1e9 / hz;
                let step = (step * 1e6) as u64;
                let arrives = (taken as u64 + 40_000_000 + dice.held_up()).div_ceil(step) * step;
                if dice.roll() < left_out || arrives <= last {
                    continue;
                }
                last = arrives;
                let at = clock.arrived(arrives).unwrap_or(arrives);
                even.push((at as f64 - taken) / 1e6);
                raw.push((arrives as f64 - taken) / 1e6);
            }
            // How far nine of ten are off from the usual, once there is a
            // line.  One that is held up on top of that may be taken for the
            // next.
            let off = |values: &[f64]| {
                let mut late = values[200..].to_vec();
                let usual = median(&mut late);
                late.iter_mut().for_each(|value| *value = (*value - usual).abs());
                late.sort_unstable_by(f64::total_cmp);
                late[late.len() * 9 / 10]
            };
            println!("{hz} Hz in steps of {step} ms: nine of ten within {:.2} ms, as they come {:.2} ms", off(&even), off(&raw));
            assert!(off(&raw) > 3.0 && off(&even) < 1.5, "{hz} Hz in steps of {step} ms: {} {}", off(&even), off(&raw));
        }
    }

    #[test]
    fn it_follows_a_camera_whose_rate_changes() {
        // By four percent and back, every twenty seconds.
        let mut at = 5e9;
        let taken: Vec<f64> = (0..3000)
            .map(|_| {
                at += 1e9 / 46.0 * (1.0 + 0.04 * (at / 20e9 * std::f64::consts::TAU).sin());
                at
            })
            .collect();
        let (even, _) = off(taken.into_iter(), 3);
        assert!(average(&even) < 1.5 && worst(&even) < 5.0, "{} {}", average(&even), worst(&even));
        // At once, as when the light goes on.
        let taken = (0..300).map(|n| 5e9 + n as f64 * 33.3e6).chain((1..400).map(|n| 5e9 + 299.0 * 33.3e6 + n as f64 * 16.7e6));
        let (even, _) = off(taken, 5);
        assert!(worst(&even[300..]) < 1.0, "{}", worst(&even[300..]));
    }

    #[test]
    fn a_camera_without_a_rhythm_gets_none() {
        let (mut clock, mut dice, mut at) = (ArrivalClock::default(), Dice(3), 5_000_000_000u64);
        let mut even = 0;
        for _ in 0..300 {
            at += (dice.roll() * 60e6) as u64 + 1;
            even += u32::from(clock.arrived(at).is_some_and(|even| even.abs_diff(at) > 15_000_000));
        }
        assert_eq!(even, 0, "what it says is never far from what came");
    }

    /// The driver pauses the camera about one and two seconds after the start,
    /// and its rhythm goes on somewhere else.  Returns how far (milliseconds)
    /// the pictures after a pause are off, each at its place: even and as they
    /// came.
    fn pauses(shift: f64, left_out: f64) -> [Vec<Vec<f64>>; 2] {
        let period = 1e9 / 46.6;
        let mut off = [vec![Vec::new(); 100], vec![Vec::new(); 100]];
        for seed in 1..40 {
            let (mut clock, mut dice, mut gone) = (ArrivalClock::default(), Dice(seed), Dice(seed + 100));
            let (mut at, mut since) = (5e9, None);
            for n in 0..500 {
                if n == 50 || n == 97 || n == 250 {
                    at += period * (2.0 + shift);
                    since = Some(0);
                }
                at += period;
                if gone.roll() < left_out {
                    continue;
                }
                let arrives = at as u64 + 40_000_000 + dice.held_up();
                let even = clock.arrived(arrives).unwrap_or(arrives);
                let Some(since) = since.as_mut().filter(|since| **since < 100) else { continue };
                for (all, came) in off.iter_mut().zip([even, arrives]) {
                    // Usually they are late by 1.3 ms.
                    all[*since].push(((came as f64 - at) / 1e6 - 41.3).abs());
                }
                *since += 1;
            }
        }
        off
    }

    #[test]
    fn a_pause_after_which_the_rhythm_is_another_does_no_harm() {
        for shift in [0.0, 0.1, 0.2, 0.35, 0.5, 0.65, 0.8, 0.9] {
            let [even, raw] = pauses(shift, 0.0);
            let of = |all: &[Vec<f64>]| {
                let all = all.concat();
                (average(&all), worst(&all))
            };
            for pictures in [0..3, 3..10, 10..30, 30..100] {
                let (even, raw) = (of(&even[pictures.clone()]), of(&raw[pictures.clone()]));
                println!("shift {shift}, pictures {pictures:?}: even {even:.2?}, raw {raw:.2?}");
                // Less than a tenth isn't told from arrivals that are held
                // up; the line only comes closer.
                let most = if (0.15..0.85).contains(&shift) { raw.0 * 1.2 + 0.1 } else { 2.2 };
                assert!(even.0 < most && even.1 < raw.1 + 2.0, "shift {shift}, pictures {pictures:?}: {even:?} {raw:?}");
            }
        }
        // Where pictures are left out all the time, a pause doesn't stand
        // out, so it takes a little longer.
        for shift in [0.0, 0.2, 0.5, 0.8] {
            let [even, raw] = pauses(shift, 0.23);
            let (even, raw) = (even[8..].concat(), raw[8..].concat());
            println!("shift {shift}, with pictures left out: even {:.2} {:.2}, raw {:.2} {:.2}", average(&even), worst(&even), average(&raw), worst(&raw));
            assert!(average(&even) < average(&raw), "shift {shift}: {} {}", average(&even), average(&raw));
        }
    }

    #[test]
    fn it_starts_over_after_a_break() {
        let mut clock = ArrivalClock::default();
        for n in 0..50u64 {
            clock.arrived(1_000_000_000 + n * 20_000_000);
        }
        let (period, spread) = clock.rhythm().unwrap();
        assert!((period - 20e6).abs() < 1.0 && spread < 1.0, "{period} {spread}");
        assert_eq!(clock.arrived(9_000_000_000), None);
        assert_eq!(clock.arrived(8_000_000_000), None, "nor is a clock that goes backwards a problem");
    }
}
