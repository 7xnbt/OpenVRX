//! How still something lies, judged by places that tremble.
//!
//! Tracking is never quite still: a controller that nobody touches seems to
//! shake by some millimetres, is somewhere else for a moment, drifts, or is
//! lost where something hides it.  So the places of a short time are put
//! together, and what counts is how far apart the middles of such stretches
//! are.  Trembling cancels out in them.  The swaying of a hand, which is as
//! small but slow, doesn't.
//!
//! Where the tracking is poor a place alone can't tell the two apart.  But a
//! hand sways about its wrist, its elbow and its shoulder, so what it holds
//! turns along, by a degree for every centimetre or so, and the rotation is
//! known much better than the place: it comes from the gyroscope.

use std::collections::VecDeque;

use glam::{Quat, Vec3};

/// Places are put together for this long at least, and at most, in seconds.
const STRETCH: f64 = 0.25;
const LONGEST: f64 = 1.0;
/// So few places tell nothing.
const FEWEST: usize = 5;
/// Places are put together until their middle is as good as this, in metres
/// along each axis.
const GOOD: f32 = 0.0012;
/// Something that is lost for longer than this may have been moved meanwhile,
/// in seconds.
pub(crate) const GAP: f64 = 1.0;
/// Without a new place for this long it was lost for a moment, in seconds.
const HIDDEN: f64 = 0.1;
/// Stretches are forgotten after this time, in seconds.
const KEPT: f64 = 9.0;
/// So much does a place differ from the middle where the tracking is poor, in
/// metres.
const SHAKY: f32 = 0.004;

/// The places within a short time, put together.
struct Stretch {
    from: f64,
    to: f64,
    /// Their middle.
    place: Vec3,
    /// The middle of the rotations.
    turn: Quat,
    /// How far half of them are from it at most.
    scatter: f32,
    /// How long nothing was seen meanwhile, in seconds.
    hidden: f64,
}

/// How something has lain at one place.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Stay {
    /// For how long.
    pub seconds: f64,
    /// Where.
    pub place: Vec3,
    /// How far the height of `place` may be off, as far as that can be told
    /// from the places alone.
    pub unsure: f32,
    /// How far it turned meanwhile, in radians.
    pub turned: f32,
    /// It is seen badly.
    pub shaky: bool,
}

/// Follows something that is tracked.
#[derive(Default)]
pub(crate) struct Rest {
    stretches: VecDeque<Stretch>,
    /// The places since the last stretch, the rotations, and when they
    /// began.
    places: Vec<Vec3>,
    turns: Vec<Quat>,
    began: f64,
    /// How many of them are new.
    fresh: usize,
    hidden: f64,
    last: Option<(f64, Vec3)>,
}

impl Rest {
    /// It is seen here.  Returns where it was all in all within the last
    /// moment, whenever one is complete.
    pub fn push(&mut self, place: Vec3, turn: Quat, now: f64) -> Option<Vec3> {
        let away = self.last.map_or(f64::INFINITY, |(last, _)| now - last);
        if away > GAP {
            *self = Self { began: now, ..Self::default() };
        } else if away > HIDDEN {
            self.hidden += away;
        }
        // The same place again may be the same measurement, asked for twice.
        self.fresh += usize::from(self.last.is_none_or(|(_, last)| last != place));
        self.last = Some((now, place));
        self.places.push(place);
        self.turns.push(turn);
        let lasted = now - self.began;
        if lasted < STRETCH || self.places.len() < FEWEST {
            return None;
        }
        let middle = middle(&self.places);
        let scatter = median(self.places.iter().map(|place| place.distance(middle)).collect());
        // For places that scatter evenly in all directions, the middle of
        // `n` is off by 0.8 / sqrt(n) of this along each axis.
        if scatter * 0.8 > GOOD * (self.fresh as f32).sqrt() && lasted < LONGEST {
            return None;
        }
        let turn = middle_turn(&self.turns);
        self.stretches.push_back(Stretch { from: self.began, to: now, place: middle, turn, scatter, hidden: self.hidden });
        while self.stretches.front().is_some_and(|stretch| now - stretch.to > KEPT) {
            self.stretches.pop_front();
        }
        self.places.clear();
        self.turns.clear();
        (self.began, self.fresh, self.hidden) = (now, 0, 0.0);
        Some(middle)
    }

    /// It hasn't been seen for so long that it may be anywhere.
    pub fn is_lost(&self, now: f64) -> bool {
        self.last.is_none_or(|(last, _)| now - last > GAP)
    }

    /// How long its latest places haven't been put together yet, in seconds.
    pub fn lately(&self, now: f64) -> f64 {
        if self.places.is_empty() { 0.0 } else { now - self.began }
    }

    /// Where it was lately.
    pub fn place(&self) -> Option<Vec3> {
        let lately = self.stretches.back().map(|stretch| stretch.place);
        lately.or_else(|| (!self.places.is_empty()).then(|| middle(&self.places)))
    }

    /// How long it has stayed at a place as large as `across`, in metres.
    pub fn stay(&self, across: f32) -> Stay {
        let mut first = self.stretches.len();
        while first > 0 && self.stretches.range(first..).all(|later| later.place.distance(self.stretches[first - 1].place) <= across) {
            first -= 1;
        }
        let stretches = || self.stretches.range(first..);
        let turned = |s: &Stretch| stretches().map(|other| angle(s.turn, other.turn)).fold(0.0, f32::max);
        let (Some(oldest), Some(newest)) = (stretches().next(), self.stretches.back()) else { return Stay::default() };
        let of = |value: fn(&Stretch) -> f32| median(stretches().map(value).collect());
        let place = Vec3::new(of(|s| s.place.x), of(|s| s.place.y), of(|s| s.place.z));
        let (seconds, hidden) = (newest.to - oldest.from, stretches().map(|s| s.hidden).sum::<f64>());
        Stay {
            seconds,
            place,
            unsure: stretches().map(|s| (s.place.y - place.y).abs()).fold(0.0, f32::max),
            turned: stretches().map(turned).fold(0.0, f32::max),
            shaky: of(|s| s.scatter) > SHAKY || hidden > seconds * 0.25,
        }
    }
}

/// The middle of places, which a few that are far off don't move.
fn middle(places: &[Vec3]) -> Vec3 {
    let along = |axis: usize| median(places.iter().map(|place| place[axis]).collect());
    Vec3::new(along(0), along(1), along(2))
}

/// The same for rotations that are close together.
fn middle_turn(turns: &[Quat]) -> Quat {
    let Some(first) = turns.first() else { return Quat::IDENTITY };
    let from_first: Vec<Vec3> = turns.iter().map(|turn| way(*first, *turn)).collect();
    (Quat::from_scaled_axis(middle(&from_first)) * *first).normalize()
}

/// From one rotation to another, the short way round.
fn way(from: Quat, to: Quat) -> Vec3 {
    let way = to * from.inverse();
    (if way.w < 0.0 { -way } else { way }).to_scaled_axis()
}

/// How far apart two rotations are, in radians.
fn angle(a: Quat, b: Quat) -> f32 {
    2.0 * (a.inverse() * b).xyz().length().min(1.0).asin()
}

/// The value in the middle; 0 if there is none.
fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let half = values.len() / 2;
    let (_, value, _) = values.select_nth_unstable_by(half, f32::total_cmp);
    *value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floor_search::traces::Chance;

    /// When its places were put together first, if each of them is a new
    /// measurement, or is told so many times.
    fn first_stretch(times: u32, seed: u64) -> f64 {
        let (mut rest, mut chance, mut place) = (Rest::default(), Chance::new(seed), Vec3::ZERO);
        for i in 0..500 {
            let now = f64::from(i) / 90.0;
            if i % times == 0 {
                place = Vec3::from_array(std::array::from_fn(|_| chance.between(-0.008, 0.008)));
            }
            if rest.push(place, Quat::IDENTITY, now).is_some() {
                return now;
            }
        }
        panic!("never");
    }

    #[test]
    fn the_same_place_told_again_makes_nothing_surer() {
        for seed in 1..=8 {
            let (once, often) = (first_stretch(1, seed), first_stretch(6, seed));
            assert!(once < 0.5 && often > once * 2.0, "{once} and {often}");
        }
    }

    #[test]
    fn what_is_hidden_half_of_the_time_is_seen_badly() {
        for (hidden, shaky) in [(0, false), (15, false), (45, true)] {
            let mut rest = Rest::default();
            for i in (0..900).filter(|i| i % 90 >= hidden) {
                rest.push(Vec3::ZERO, Quat::IDENTITY, f64::from(i) / 90.0);
            }
            let stay = rest.stay(0.004);
            assert!(stay.shaky == shaky && stay.seconds > 8.0, "{stay:?} with {hidden}");
        }
    }
}
