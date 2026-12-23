//! Finding the floor with a controller that is laid on it.
//!
//! Every controller is looked at, not only the one that was meant to be
//! used: one that lies on a desk lies just as still as one on the floor.
//! So only the lowest one counts, it has to be far below the head, and one
//! that lay there from the beginning has to wait while another one is still
//! in somebody's hand.  When it isn't clear, the user is asked.

use std::collections::{BTreeMap, VecDeque};

use glam::Vec3;
use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

use crate::{length_text, FloorCalibrator};

/// How long a controller has to lie still, in seconds.
const STILL_FOR: f32 = 2.0;
/// The same for one that lay there from the beginning, while others move:
/// somebody may be about to lay down one of those.
const STILL_ALREADY: f64 = 6.0;
/// It lies still while it stays within this many metres.
const STILL_M: f32 = 0.004;
/// Tracking alone may shift one that nobody touches by this much, in metres.
const TOUCHED_M: f32 = 0.03;
/// A controller that moved this lately is in somebody's hand, in seconds.
const AWAKE: f64 = 1.0;
/// As far below the headset as this it can only be the floor, in metres:
/// more than from the eyes of a tall person to a desk, and less than from
/// the eyes of somebody who sits to the floor.
const SURELY: f32 = 1.1;
/// Closer below the headset than this it lies on something else for sure: a
/// table, or a knee.
const NOT_THERE: f32 = 0.65;
/// One that lay somewhere in between from the beginning is asked about only
/// after this time, in seconds.
const ASK_AFTER: f64 = 12.0;
/// Another controller counts as lower from here on, in metres.
const LOWER: f32 = 0.05;
/// A controller that came down this far within [`WINDOW`] is on its way to
/// the floor.
const SINKING: f32 = 0.05;
const WINDOW: f64 = 0.5;
/// Give up after this time, in seconds.
const PATIENCE: f64 = 25.0;

/// A controller that lies still.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lying {
    /// Its number.
    pub device: u32,
    /// Where it is in the tracking space; `y` is the height of the floor.
    pub place: Vec3,
    /// How far below the headset it is, if that was tracked.
    pub below_head: Option<f32>,
}

impl Lying {
    /// What to ask the user when it isn't clear that this is the floor.
    pub fn question(&self) -> String {
        match self.below_head {
            Some(below) => format!("It lies only {} below the headset. Is it on the floor, and not on a table?", length_text(below)),
            None => "The headset isn't tracked, so the height can't be compared. Is the controller on the floor?".into(),
        }
    }

    /// How high the floor is, in words that somebody can check.
    pub fn result(&self) -> String {
        match self.below_head {
            Some(below) => format!("It is {} below the headset.", length_text(below)),
            None => "The headset wasn't tracked, so check the height in a game.".into(),
        }
    }
}

/// Why no floor was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloorFlaw {
    /// No controller lay still.
    NothingStill,
    /// Another controller is lower than the one that was to be used.
    AnotherIsLower,
    /// It lies on something, only this far below the headset.
    TooHigh(f32),
}

impl FloorFlaw {
    /// What is wrong and what to do, for the user.
    pub fn advice(&self) -> String {
        match self {
            FloorFlaw::NothingStill => "No controller lay still. Put one on the floor and leave it there.".into(),
            FloorFlaw::AnotherIsLower => "Another controller is lower than this one, so this one isn't on the floor. Put it there and measure again.".into(),
            FloorFlaw::TooHigh(below) => format!(
                "The controller lies only {} below the headset, so that isn't the floor. Put it on the floor, wear the headset, and measure again.",
                length_text(*below)
            ),
        }
    }
}

/// How the search is going.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloorStep {
    /// From 0 to 1.
    Waiting(f32),
    /// This is the floor.
    Found(Lying),
    /// Perhaps it is: ask the user ([`Lying::question`]).
    Ask(Lying),
    /// It didn't work.
    Failed(FloorFlaw),
}

/// A controller that is looked at.
struct Followed {
    /// Where it lies, and since when.
    place: Vec3,
    since: f64,
    /// Where it was in the beginning.
    first: Vec3,
    /// It was moved, or appeared, after the search had begun.
    moved: bool,
    calibrator: FloorCalibrator,
    /// Its heights within the last [`WINDOW`].
    heights: VecDeque<(f64, f32)>,
}

impl Followed {
    fn new(place: Vec3, now: f64, moved: bool) -> Self {
        Self { place, since: now, first: place, moved, calibrator: FloorCalibrator::new(256, STILL_FOR), heights: VecDeque::new() }
    }

    fn follow(&mut self, place: Vec3, now: f64) {
        if self.place.distance(place) > STILL_M {
            let (first, heights) = (self.first, std::mem::take(&mut self.heights));
            let moved = self.moved || first.distance(place) > TOUCHED_M;
            *self = Self { first, heights, ..Self::new(place, now, moved) };
        }
        self.calibrator.push(&Pose { position: place, ..Pose::identity_valid() }, Timestamp::from_ns((now * 1e9) as u64));
        self.heights.push_back((now, place.y));
        while self.heights.front().is_some_and(|(at, _)| now - at > WINDOW) {
            self.heights.pop_front();
        }
    }

    fn is_sinking(&self) -> bool {
        self.heights.front().is_some_and(|(_, before)| before - self.place.y > SINKING)
    }
}

/// The search.
pub struct FloorSearch {
    start: Option<f64>,
    /// Only this one may be used.
    only: Option<u32>,
    /// How high the headset was at most: somebody who lays down a controller
    /// bends down with it.
    head: Option<f32>,
    controllers: BTreeMap<u32, Followed>,
    /// What to say if nothing comes of it.
    flaw: FloorFlaw,
}

impl FloorSearch {
    /// Begin.  With `only`, the others are looked at but not used.
    pub fn new(only: Option<u32>) -> Self {
        Self { start: None, only, head: None, controllers: BTreeMap::new(), flaw: FloorFlaw::NothingStill }
    }

    /// Look at the controllers that are tracked, by number and place, and at
    /// how high the headset is.  `now` is in seconds.
    pub fn follow(&mut self, controllers: &[(u32, Vec3)], head: Option<f32>, now: f64) -> FloorStep {
        let start = *self.start.get_or_insert(now);
        self.head = [self.head, head.filter(|h| h.is_finite())].into_iter().flatten().reduce(f32::max);
        // One that is lost for a moment begins again.
        self.controllers.retain(|id, _| controllers.iter().any(|(device, _)| device == id));
        for (device, place) in controllers.iter().filter(|(_, place)| place.is_finite()) {
            self.controllers.entry(*device).or_insert_with(|| Followed::new(*place, now, now > start)).follow(*place, now);
        }
        let mut best = 0.0_f32;
        for (device, followed) in self.controllers.iter().filter(|(device, _)| self.only.is_none_or(|only| only == **device)) {
            let others = || self.controllers.iter().filter(|(other, _)| *other != device).map(|(_, other)| other);
            let rested = now - followed.since;
            let taken_along = !followed.moved && others().any(|other| now - other.since < AWAKE);
            let needed = if taken_along { STILL_ALREADY } else { f64::from(STILL_FOR) };
            let ready = rested >= needed && followed.calibrator.is_complete();
            let below = self.head.map(|head| head - followed.place.y);
            if let Some(below) = below.filter(|below| *below < NOT_THERE) {
                if ready {
                    self.flaw = FloorFlaw::TooHigh(below);
                }
                continue;
            }
            if others().any(|other| other.place.y < followed.place.y - LOWER) {
                if ready && self.only.is_some() {
                    self.flaw = FloorFlaw::AnotherIsLower;
                }
                continue;
            }
            let surely = below.is_some_and(|below| below >= SURELY);
            // One that has been on a table all the time is no progress.
            if surely || followed.moved {
                best = best.max((rested / needed) as f32);
            }
            let Some((height, _)) = followed.calibrator.estimate().filter(|_| ready && !others().any(Followed::is_sinking)) else { continue };
            let lying = Lying { device: *device, place: Vec3::new(followed.place.x, height, followed.place.z), below_head: below };
            if surely {
                return FloorStep::Found(lying);
            }
            if followed.moved || now - start > ASK_AFTER {
                return FloorStep::Ask(lying);
            }
        }
        if now - start > PATIENCE {
            return FloorStep::Failed(self.flaw);
        }
        FloorStep::Waiting(best.min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYES: f32 = 1.6;

    /// Follow controllers for `seconds`, whose heights are told by `heights`
    /// for a time, and return the end of the search and when that was.
    fn run(mut search: FloorSearch, head: impl Fn(f64) -> Option<f32>, heights: impl Fn(f64) -> Vec<f32>) -> (FloorStep, f64) {
        for i in 0..3000 {
            let now = f64::from(i) * 0.01;
            let places: Vec<(u32, Vec3)> = heights(now).into_iter().zip(1..).map(|(y, id)| (id, Vec3::new(id as f32, y, 0.0))).collect();
            match search.follow(&places, head(now), 100.0 + now) {
                FloorStep::Waiting(part) => assert!((0.0..=1.0).contains(&part)),
                step => return (step, now),
            }
        }
        panic!("it never ends");
    }

    /// Held in a hand.
    fn held(now: f64) -> f32 {
        1.05 + (now * 9.0).sin() as f32 * 0.01
    }

    /// Held until `from`, and on the floor a second later.
    fn laid_down(now: f64, from: f64, floor: f32) -> f32 {
        if now < from {
            held(now)
        } else {
            1.05 + (floor - 1.05) * (now - from).min(1.0) as f32
        }
    }

    #[test]
    fn a_controller_on_a_desk_is_not_the_floor() {
        // One is on a desk all the time; the other is laid on the floor
        // after a good while.
        for from in [1.0, 4.0, 9.0] {
            let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![0.75, laid_down(now, from, -0.05)]);
            let FloorStep::Found(lying) = step else { panic!("{step:?} after {at}") };
            assert!(lying.device == 2 && (lying.place.y + 0.05).abs() < 1e-3, "{lying:?}");
            assert!((lying.below_head.unwrap() - 1.65).abs() < 1e-3 && (from + 2.9..from + 3.3).contains(&at), "after {at}");
            assert!(lying.result().contains("1.65 m"));
        }
        // On a low table it could be the floor, but the other one is on its
        // way down.
        let (step, _) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![0.4, laid_down(now, 3.0, 0.0)]);
        assert!(matches!(step, FloorStep::Found(Lying { device: 2, .. })), "{step:?}");
    }

    #[test]
    fn one_that_lies_on_the_floor_already_is_used() {
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |_| vec![0.75, 0.0]);
        assert!(matches!(step, FloorStep::Found(Lying { device: 2, .. })) && at < 2.2, "{step:?} after {at}");
        // The other is in the hand that has just pressed the button.
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![held(now), 0.0]);
        assert!(matches!(step, FloorStep::Found(Lying { device: 2, .. })) && (5.9..6.2).contains(&at), "{step:?} after {at}");
    }

    #[test]
    fn bending_down_with_it_does_not_matter() {
        let bent = |now: f64| Some(if now < 1.0 { EYES } else { 0.7 });
        let (step, _) = run(FloorSearch::new(None), bent, |now| vec![laid_down(now, 1.0, 0.0)]);
        assert!(matches!(step, FloorStep::Found(_)), "{step:?}");
    }

    #[test]
    fn the_user_is_asked_when_it_is_not_clear() {
        // Put on a desk after the button was pressed.
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![laid_down(now, 0.0, 0.74)]);
        let FloorStep::Ask(lying) = step else { panic!("{step:?}") };
        assert!(at < 4.0 && lying.question().contains("0.86 m (2.8 ft)"), "{} after {at}", lying.question());
        // It lay there all the time: only when nothing better comes.
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![0.74, held(now)]);
        assert!(matches!(step, FloorStep::Ask(Lying { device: 1, .. })) && at > 11.0, "{step:?} after {at}");
        // Without a headset nobody can compare.
        let (step, _) = run(FloorSearch::new(None), |_| None, |now| vec![laid_down(now, 0.0, 0.0)]);
        assert!(matches!(step, FloorStep::Ask(Lying { below_head: None, .. })), "{step:?}");
    }

    #[test]
    fn it_gives_up_and_says_why() {
        assert_eq!(run(FloorSearch::new(None), |_| Some(EYES), |_| Vec::new()).0, FloorStep::Failed(FloorFlaw::NothingStill));
        assert_eq!(run(FloorSearch::new(None), |_| Some(EYES), |now| vec![held(now)]).0, FloorStep::Failed(FloorFlaw::NothingStill));
        let (step, _) = run(FloorSearch::new(None), |_| Some(0.8), |_| vec![0.75]);
        assert!(matches!(step, FloorStep::Failed(flaw @ FloorFlaw::TooHigh(_)) if flaw.advice().contains("0.05 m")), "{step:?}");
        // The chosen one lies on something, and another one on the floor.
        let (step, _) = run(FloorSearch::new(Some(1)), |_| Some(EYES), |_| vec![0.4, 0.0]);
        assert_eq!(step, FloorStep::Failed(FloorFlaw::AnotherIsLower));
        let (step, _) = run(FloorSearch::new(Some(2)), |_| Some(EYES), |_| vec![0.4, 0.0]);
        assert!(matches!(step, FloorStep::Found(Lying { device: 2, .. })), "{step:?}");
    }
}
