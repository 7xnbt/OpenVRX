//! The rhythm of pictures that arrive in steps.
//!
//! A driver that looks for pictures every so many milliseconds hands them
//! over up to that much late, any part of it as likely as the other.  With
//! steps nearly as long as the time between two pictures, a few arrivals say
//! nothing about that time, and those next to each other can't be told
//! apart.  Many can: folded to the right length, a hundred of them still
//! gather on one side of the circle.  So this looks for the length at which
//! they do so most, among those at which no two pictures would be one.
//!
//! What such a line says is off by a fraction of a millisecond instead of up
//! to a whole step.  Where even a hundred arrivals show nothing, because the
//! steps are as long as the time between pictures, there is no line.

use std::collections::VecDeque;
use std::f64::consts::TAU;

use super::Line;

/// So many arrivals are looked at, and at least so many.
const MOST: usize = 128;
const LEAST: usize = 64;
/// How often (pictures) a rhythm is looked for.
const EVERY: usize = 16;
/// The time between two pictures is this part of the average time between
/// arrivals: some pictures are left out.
const PERIODS: [f64; 2] = [0.55, 1.05];
/// How much the arrivals gather, from 0 (all around the circle) to 1 (in one
/// spot).
const GATHERED: f64 = 0.3;
/// More than this isn't the camera, but the steps themselves.
const STEPS: f64 = 0.97;
/// Arrivals that gather more than this are even enough without all this, and
/// more than the second once there is a line.
const EVEN: [f64; 2] = [0.75, 0.85];
/// So many of a hundred may seem to be the same picture as the one before.
const SAME: usize = 8;

/// See the module.
#[derive(Default)]
pub(super) struct Steps {
    arrivals: VecDeque<f64>,
    line: Option<Line>,
    /// Pictures since a rhythm was looked for.
    since: usize,
}

impl Steps {
    /// A picture arrived.  `look`: whether a rhythm is wanted.
    pub fn arrived(&mut self, at: f64, look: bool) {
        self.arrivals.push_back(at);
        if self.arrivals.len() > MOST {
            self.arrivals.pop_front();
        }
        self.since += 1;
        let arrivals = &*self.arrivals.make_contiguous();
        self.line = self.line.and_then(|line| followed(line, arrivals));
        if self.line.is_none() && look && arrivals.len() >= LEAST && self.since >= EVERY {
            self.since = 0;
            self.line = rhythm(arrivals).and_then(|line| followed(line, arrivals));
        }
    }

    pub fn line(&self) -> Option<&Line> {
        self.line.as_ref()
    }
}

/// Which picture came at this time: the nearest, as it may be early as well
/// as late against the middle of the step.
fn number(line: &Line, at: f64) -> i64 {
    ((at - line.start) / line.period).round() as i64
}

/// How many of the arrivals would be the same picture as the one before.
fn same(line: &Line, arrivals: &[f64]) -> usize {
    arrivals.windows(2).filter(|pair| number(line, pair[0]) >= number(line, pair[1])).count()
}

/// How much the arrivals gather when they are folded to this many a
/// nanosecond, and where on the circle, in radians.
fn gathered(arrivals: &[f64], often: f64) -> (f64, f64) {
    let first = arrivals[0];
    let (sin, cos) = arrivals.iter().fold((0.0, 0.0), |(sin, cos), at| {
        let (s, c) = ((at - first) * often * TAU).sin_cos();
        (sin + s, cos + c)
    });
    (sin.hypot(cos) / arrivals.len() as f64, sin.atan2(cos))
}

/// The same line through the newest arrivals; `None` if they don't fit it
/// any more.
fn followed(line: Line, arrivals: &[f64]) -> Option<Line> {
    let numbered: Vec<(i64, f64)> = arrivals.iter().map(|at| (number(&line, *at), *at)).collect();
    let line = Line::least_squares(numbered.iter())?;
    // The average, not the median: steps may leave only two ways to be late.
    let spread = numbered.iter().map(|(number, at)| (at - line.at(*number)).abs()).sum::<f64>() / numbered.len() as f64;
    // Every part of a circle alike is a quarter of it.
    let fits = spread < line.period * 0.22 && same(&line, arrivals) * 100 <= arrivals.len() * SAME;
    // The newest ones tell first when the camera's rate changes.
    let newest = &numbered[numbered.len().saturating_sub(16)..];
    let middle = newest.iter().map(|(number, at)| at - line.at(*number)).sum::<f64>() / newest.len() as f64;
    let steps = gathered(arrivals, 1.0 / line.period).0 < EVEN[1];
    (fits && steps && middle.abs() < line.period * 0.2).then_some(Line { spread, ..line })
}

/// The line on which the arrivals gather most.
fn rhythm(arrivals: &[f64]) -> Option<Line> {
    let long = arrivals.last()? - arrivals.first()?;
    let average = long / (arrivals.len() - 1) as f64;
    // Fine enough to see each gathering near its top.
    let fine = 0.2 / long;
    let [least, most] = [1.0 / (average * PERIODS[1]), 1.0 / (average * PERIODS[0])];
    let tried = ((most - least) / fine) as usize + 1;
    let all: Vec<(f64, f64, f64)> = (0..tried)
        .map(|i| {
            let often = least + i as f64 * fine;
            let (much, at) = gathered(arrivals, often);
            (often, much, at)
        })
        .collect();
    let steps: Vec<f64> = all.iter().filter(|(_, much, _)| *much > STEPS).map(|(often, ..)| *often).collect();
    let top = |i: usize| (i == 0 || all[i - 1].1 <= all[i].1) && (i + 1 == all.len() || all[i + 1].1 <= all[i].1);
    let tops = all.iter().enumerate().filter(|(i, (often, much, _))| {
        *much > GATHERED && top(*i) && steps.iter().all(|step| (step - often).abs() * long > 1.5)
    });
    let lines = tops.map(|(_, (often, much, at))| {
        let period = 1.0 / often;
        (*much, Line { period, start: arrivals[0] + at / TAU * period, spread: 0.0 })
    });
    // Arrivals on a grid gather just as much at other lengths.  With longer
    // ones, some would be the same picture; with shorter ones, more would
    // have been left out.
    let possible: Vec<(f64, Line)> = lines.filter(|(_, line)| same(line, arrivals) * 100 <= arrivals.len() * SAME).collect();
    if possible.iter().any(|(much, _)| *much > EVEN[0]) {
        return None;
    }
    let most = possible.iter().map(|(much, _)| *much).fold(0.0, f64::max);
    possible.into_iter().find(|(much, _)| *much > most * 0.8).map(|(_, line)| line)
}
