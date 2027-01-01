//! Finding the floor with a controller that is laid on it.
//!
//! Every controller is looked at, not only the one that was meant to be
//! used: one that lies on a desk lies just as still as one on the floor.
//! So only the lowest one counts, it has to be far below the head, and one
//! that lay there from the beginning has to wait while another one is still
//! in somebody's hand.  When it isn't clear, the user is asked.

use std::collections::{BTreeMap, VecDeque};

use glam::{Quat, Vec3};

use crate::length_text;
use crate::rest::{Rest, Stay, GAP};

/// How long a controller has to lie still, in seconds.
const STILL_FOR: f64 = 2.0;
/// The same for one that lay there from the beginning, while others move:
/// somebody may be about to lay down one of those.
const STILL_ALREADY: f64 = 6.0;
/// It lies still while the middles of its places stay this close together,
/// in metres.
const STILL_M: f32 = 0.004;
/// And while it turns by less than this, in radians: a ninth of a degree.
const STILL_TURN: f32 = 0.002;
/// Where the tracking trembles or drifts, this much is still enough, but only
/// for longer: the best a hand can do looks the same for two seconds.
const TREMBLING_M: f32 = 0.012;
const TREMBLING_TURN: f32 = 0.0028;
/// So long where it can only be the floor, in seconds.
const TREMBLING_FOR: f64 = 4.0;
/// And so long where it may be something else, or a hand.
const TREMBLING_UNCLEAR: f64 = 6.0;
/// A room that is lined up with the headset's turns a little with every
/// movement of the head, and all controllers in it.  Over a longer time a
/// hand turns further than this.
const WITH_ROOM_TURN: f32 = 0.005;
const WITH_ROOM_FOR: f64 = 8.0;
/// Poor tracking alone moves it about within this, in metres and radians.
const POOR_M: f32 = 0.04;
const POOR_TURN: f32 = 0.025;
/// One that seems to move about within this, in metres, but doesn't turn, is
/// tracked poorly: what a hand moves turns along.
const LOUSY_M: f32 = 0.3;
/// A height that may be off by more than this is no use, in metres.
const MOST_UNSURE: f32 = 0.02;
/// Up to here nobody notices that it is off, in metres.
const WORTH_TELLING: f32 = 0.01;
/// Tracking alone may shift one that nobody touches by this much, in metres,
/// also when the room of the base stations is lined up with another one anew.
const TOUCHED_M: f32 = 0.06;
/// As far below the headset as this it can only be the floor, in metres:
/// more than from the eyes of a tall person to a desk, and less than from
/// the eyes of somebody who sits to the floor.
const SURELY: f32 = 1.1;
/// Closer below the headset than this it lies on something else for sure: a
/// table, or a knee.
const NOT_THERE: f32 = 0.65;
/// One that lay somewhere in between from the beginning is asked about only
/// after this time, in seconds.  So is one that is tracked poorly.
const ASK_AFTER: f64 = 12.0;
/// Another controller counts as lower from here on, in metres.
const LOWER: f32 = 0.05;
/// A controller that came down this far within [`WINDOW`] is on its way to
/// the floor.
const SINKING: f32 = 0.05;
const WINDOW: f64 = 0.5;
/// Give up after this time, in seconds, but not while one is about to be
/// measured.
const PATIENCE: f64 = 25.0;
const MOST_PATIENCE: f64 = 40.0;
/// This much of the time is over for one that is about to be measured.
const ABOUT_TO: f32 = 0.3;
/// One that was seen again so short a time ago is hidden now and then, in
/// seconds.
const LATELY_LOST: f64 = 5.0;
/// Within this time at a new place measuring begins anew, in seconds.
const NEW_PLACE: f64 = 0.6;

/// A controller that lies still.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lying {
    /// Its number.
    pub device: u32,
    /// Where it is in the tracking space; `y` is the height of the floor.
    pub place: Vec3,
    /// How far below the headset it is, if that was tracked.
    pub below_head: Option<f32>,
    /// How far the height may be off, in metres, as its places moved about.
    pub unsure: f32,
}

impl Lying {
    /// What to ask the user when it isn't clear that this is the floor.
    pub fn question(&self) -> String {
        if let Some(off) = self.off_text() {
            return format!("It can't be seen well there, so the height may be {off} off. Is the controller on the floor?");
        }
        match self.below_head {
            // It wasn't quite still, or another one may be lower.
            Some(below) if self.is_low() => {
                format!("It lies {} below the headset. Is it on the floor, and not on something else?", length_text(below))
            }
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

    /// It is as far below the headset as the floor.
    pub(crate) fn is_low(&self) -> bool {
        self.below_head.is_some_and(|below| below >= SURELY)
    }

    /// How far off the height may be, if that is worth telling.
    pub(crate) fn off_text(&self) -> Option<String> {
        (self.unsure > WORTH_TELLING).then(|| format!("{:.0} cm", self.unsure * 100.0))
    }
}

/// Why no floor was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloorFlaw {
    /// No controller lay still.
    NothingStill,
    /// One may have, but it is tracked too poorly to tell how high it is.
    PoorlyTracked,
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
            FloorFlaw::PoorlyTracked => {
                "The controller isn't tracked well enough there. Put it on the floor where the base stations or cameras \
                 can see it, and measure again."
                    .into()
            }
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
    rest: Rest,
    /// How it stays within [`STILL_M`], [`TREMBLING_M`] and [`POOR_M`].
    still: Stay,
    trembling: Stay,
    poor: Stay,
    /// When it was seen again after it had been lost.
    back: Option<f64>,
    /// Where it was in the beginning.
    first: Option<Vec3>,
    /// It was moved, or appeared, after the search had begun.
    moved: bool,
    /// Its heights within the last [`WINDOW`].
    heights: VecDeque<(f64, f32)>,
    /// How far measuring it is, from 0 to 1.
    part: f32,
}

impl Followed {
    fn new(moved: bool) -> Self {
        let none = Stay::default();
        Self {
            rest: Rest::default(),
            still: none,
            trembling: none,
            poor: none,
            back: None,
            first: None,
            moved,
            heights: VecDeque::new(),
            part: 0.0,
        }
    }

    fn follow(&mut self, place: Vec3, turn: Quat, now: f64) {
        if self.rest.is_lost(now) {
            self.back = self.rest.place().map(|_| now);
            (self.still, self.trembling, self.poor) = Default::default();
        }
        if let Some(place) = self.rest.push(place, turn, now) {
            self.moved |= self.first.get_or_insert(place).distance(place) > TOUCHED_M;
            (self.still, self.trembling, self.poor) = (self.rest.stay(STILL_M), self.rest.stay(TREMBLING_M), self.rest.stay(POOR_M));
        }
        self.heights.push_back((now, place.y));
        while self.heights.front().is_some_and(|(at, _)| now - at > WINDOW) {
            self.heights.pop_front();
        }
    }

    /// Also while it can't be seen: then it was on its way down.
    fn is_sinking(&self) -> bool {
        self.heights.front().zip(self.heights.back()).is_some_and(|((_, before), (_, after))| before - after > SINKING)
    }

    /// How it has lain still, if it has: for `needed` seconds, or so long
    /// where it trembles.
    fn rested(&self, needed: f64, trembling: f64) -> Option<Stay> {
        let (still, trembles) = (self.still, self.trembling);
        // Where it is seen badly, a short time proves nothing.
        let quickly = still.seconds >= needed && !still.shaky && still.turned <= STILL_TURN;
        let turned = if trembles.seconds >= WITH_ROOM_FOR && !trembles.shaky { WITH_ROOM_TURN } else { TREMBLING_TURN };
        let slowly = trembles.seconds >= trembling && trembles.turned <= turned;
        quickly.then_some(still).or(slowly.then_some(trembles))
    }

    /// It may lie still, and the tracking alone moves it, or somebody holds
    /// it well.  A hand that hangs down isn't `low`.
    fn rested_poorly(&self, low: bool) -> Option<Stay> {
        let may = |stay: &Stay| {
            (stay.shaky || low) && stay.seconds >= TREMBLING_UNCLEAR && stay.turned <= POOR_TURN && stay.unsure <= MOST_UNSURE
        };
        [self.trembling, self.poor].into_iter().find(may)
    }

    /// It doesn't lie still, or didn't when it was lost, as far as that can
    /// be told by now.
    fn is_in_a_hand(&self) -> bool {
        self.rested(STILL_FOR, TREMBLING_FOR).is_none()
    }

    fn is_lower_than(&self, height: f32) -> bool {
        self.rest.place().is_some_and(|place| place.y < height - LOWER)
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
    /// Where it is, so that a jump of it doesn't count.
    worn: Rest,
    controllers: BTreeMap<u32, Followed>,
    /// What to say if nothing comes of it.
    flaw: FloorFlaw,
}

impl FloorSearch {
    /// Begin.  With `only`, the others are looked at but not used.
    pub fn new(only: Option<u32>) -> Self {
        Self { start: None, only, head: None, worn: Rest::default(), controllers: BTreeMap::new(), flaw: FloorFlaw::NothingStill }
    }

    /// Look at the controllers that are tracked, by number, place and
    /// rotation, and at how high the headset is.  Places that are only
    /// guessed, as for one that is out of range, must not be among them.
    /// `now` is in seconds.
    pub fn follow(&mut self, controllers: &[(u32, Vec3, Quat)], head: Option<f32>, now: f64) -> FloorStep {
        let start = *self.start.get_or_insert(now);
        if let Some(worn) = head.filter(|h| h.is_finite()).and_then(|h| self.worn.push(Vec3::Y * h, Quat::IDENTITY, now)) {
            self.head = Some(self.head.map_or(worn.y, |head| head.max(worn.y)));
        }
        let head = self.head.or_else(|| self.worn.place().map(|worn| worn.y));
        for (device, place, turn) in controllers.iter().filter(|(_, place, turn)| place.is_finite() && turn.is_finite()) {
            self.controllers.entry(*device).or_insert_with(|| Followed::new(now - start > GAP)).follow(*place, *turn, now);
        }
        let waited = now - start;
        let (late, at_last) = (waited > ASK_AFTER, waited > PATIENCE);
        let mut parts: Vec<(u32, f32)> = Vec::new();
        for (device, followed) in self.controllers.iter().filter(|(device, _)| self.only.is_none_or(|only| only == **device)) {
            let others = || self.controllers.iter().filter(|(other, _)| *other != device).map(|(_, other)| other);
            let (still, trembling) = (followed.still, followed.trembling);
            if followed.rest.is_lost(now) || trembling.seconds == 0.0 {
                continue;
            }
            let height = trembling.place.y;
            let below = head.map(|head| head - height);
            let low = below.is_some_and(|below| below >= SURELY);
            let taken_along = !followed.moved && others().any(|other| !other.rest.is_lost(now) && other.is_in_a_hand());
            let (needed, needed_trembling) = match (taken_along, low) {
                (true, _) => (STILL_ALREADY, STILL_ALREADY),
                (false, true) => (STILL_FOR, TREMBLING_FOR),
                (false, false) => (STILL_FOR, TREMBLING_UNCLEAR),
            };
            let rested = followed.rested(needed, needed_trembling);
            if let Some(below) = below.filter(|below| *below < NOT_THERE) {
                if rested.is_some() {
                    self.flaw = FloorFlaw::TooHigh(below);
                }
                continue;
            }
            if others().any(|other| !other.rest.is_lost(now) && other.is_lower_than(height)) {
                if rested.is_some() && self.only.is_some() {
                    self.flaw = FloorFlaw::AnotherIsLower;
                }
                continue;
            }
            // One that was lower when it was lost, or on its way down, may
            // lie on the floor where nothing sees it.  So may any that was
            // in a hand, unless this is the one that was laid down.
            let hidden = |other: &Followed| other.is_lower_than(height) || other.is_sinking() || (!followed.moved && other.is_in_a_hand());
            let surely = low && !others().any(|other| other.rest.is_lost(now) && hidden(other));
            // One that has been on a table all the time is no progress.
            if surely || followed.moved {
                let lately = followed.rest.lately(now);
                let quickly = if still.shaky { 0.0 } else { (still.seconds + lately) / needed };
                parts.push((*device, quickly.max((trembling.seconds + lately) / needed_trembling).min(1.0) as f32));
            }
            if others().any(|other| !other.rest.is_lost(now) && other.is_sinking()) {
                continue;
            }
            let Some(stay) = rested.or_else(|| followed.rested_poorly(low).filter(|_| late)) else { continue };
            let lying = Lying { device: *device, place: stay.place, below_head: below, unsure: stay.unsure };
            if surely && rested.is_some() {
                return FloorStep::Found(lying);
            }
            if followed.moved || late {
                return FloorStep::Ask(lying);
            }
        }
        let best = self.progress(&parts);
        if waited > MOST_PATIENCE || (at_last && best < ABOUT_TO) {
            return FloorStep::Failed(self.what_was_wrong(head, now));
        }
        FloorStep::Waiting(best)
    }

    /// How far it is, when these controllers have come so far.  A tremble
    /// takes nothing back; only a new place does.
    fn progress(&mut self, parts: &[(u32, f32)]) -> f32 {
        for (device, followed) in &mut self.controllers {
            let part = parts.iter().find(|(other, _)| other == device).map_or(0.0, |(_, part)| *part);
            let stays = part > 0.0 && followed.trembling.seconds > NEW_PLACE;
            followed.part = if stays { followed.part.max(part) } else { part };
        }
        self.controllers.values().map(|followed| followed.part).fold(0.0, f32::max)
    }

    /// Why nothing came of it.
    fn what_was_wrong(&self, head: Option<f32>, now: f64) -> FloorFlaw {
        let is_shaky = |lousy: Stay| lousy.shaky && lousy.seconds >= STILL_FOR && lousy.turned <= POOR_TURN;
        let is_poor = |followed: &Followed| {
            let too_high = head.zip(followed.rest.place()).is_some_and(|(head, place)| head - place.y < NOT_THERE);
            let often_lost = followed.rest.is_lost(now) || followed.back.is_some_and(|back| now - back < LATELY_LOST);
            often_lost || (!too_high && is_shaky(followed.rest.stay(LOUSY_M)))
        };
        let mut used = self.controllers.iter().filter(|(device, _)| self.only.is_none_or(|only| only == **device));
        if self.flaw == FloorFlaw::NothingStill && used.any(|(_, followed)| is_poor(followed)) {
            return FloorFlaw::PoorlyTracked;
        }
        self.flaw
    }
}

#[cfg(test)]
pub(crate) mod traces;

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::traces::{Hand, Seen, Tracking};
    use super::*;

    const EYES: f32 = 1.6;

    /// Follow controllers whose heights are told by `heights` for a time,
    /// NaN for one that is hidden, and return the end of the search and when
    /// that was.
    fn run(mut search: FloorSearch, head: impl Fn(f64) -> Option<f32>, heights: impl Fn(f64) -> Vec<f32>) -> (FloorStep, f64) {
        for i in 0..3000 {
            let now = f64::from(i) * 0.01;
            let place = |(y, id): (f32, u32)| (id, Vec3::new(id as f32, y, 0.0), Quat::IDENTITY);
            let places: Vec<(u32, Vec3, Quat)> = heights(now).into_iter().zip(1..).map(place).collect();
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
        // For a moment the headset seemed to be much higher.
        let jumps = |now: f64| Some(if (0.5..0.55).contains(&now) { 2.4 } else { EYES });
        let (step, _) = run(FloorSearch::new(None), jumps, |now| vec![laid_down(now, 0.0, 0.74)]);
        assert!(matches!(step, FloorStep::Ask(_)), "{step:?}");
        // It lay there all the time: only when nothing better comes.
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![0.74, held(now)]);
        assert!(matches!(step, FloorStep::Ask(Lying { device: 1, .. })) && at > 11.0, "{step:?} after {at}");
        // The same for one that was hidden in the beginning.
        let hidden = |now: f64| if now < 0.5 { f32::NAN } else { 0.74 };
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![hidden(now), held(now)]);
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

    /// What really happens to a controller.
    #[derive(Clone, Copy)]
    enum Does {
        /// It lies at this height.
        Lies(f32),
        /// It is held this high by a hand that sways by so much, in metres.
        Held(f32, f32),
        /// It is laid down at this time, at this height.
        Laid(f64, f32),
    }

    /// How a search ended, when, how far the meter fell back meanwhile, and
    /// how much too high the first controller seemed to be then.
    struct Ended {
        step: FloorStep,
        at: f64,
        fell: f32,
        off: f32,
    }

    /// Follow controllers the way the tracking shows them, so many times a
    /// second.
    fn watch(controllers: &[(Does, Tracking)], rate: f64, seed: u64) -> Ended {
        let mut seen: Vec<(Does, Seen, Hand)> = (1..)
            .zip(controllers)
            .map(|(n, (does, tracking))| {
                let sway = if let Does::Held(_, sway) = does { *sway } else { 0.01 };
                (*does, Seen::new(tracking.clone(), seed * 31 + n), Hand::new(sway, seed * 17 + n))
            })
            .collect();
        let (mut search, mut most, mut fell) = (FloorSearch::new(None), 0.0_f32, 0.0_f32);
        for i in 0..(60.0 * rate) as u32 {
            let now = f64::from(i) / rate;
            let mut places = Vec::new();
            for (id, (does, seen, hand)) in (1..).zip(&mut seen) {
                let at = |height: f32| Vec3::new(id as f32 * 0.5, height, -0.5);
                let truly = match *does {
                    Does::Lies(height) => (at(height), Quat::IDENTITY),
                    Does::Held(height, _) => hand.at(at(height), now),
                    Does::Laid(from, height) => {
                        let part = ((now - from) / 0.8).clamp(0.0, 1.0) as f32;
                        let held = hand.at(at(1.05), now);
                        (held.0.lerp(at(height), part), held.1.slerp(Quat::from_rotation_x(1.2), part))
                    }
                };
                places.extend(seen.at(truly, now).map(|(place, turn)| (id, place, turn)));
            }
            match search.follow(&places, Some(EYES), 100.0 + now) {
                FloorStep::Waiting(part) => (most, fell) = (most.max(part), fell.max(most - part)),
                step => return Ended { step, at: now, fell, off: seen[0].1.off(now) },
            }
        }
        panic!("it never ends");
    }

    /// For the rates of the dashboard and of the desktop app, and some hands
    /// and noises that differ.
    fn often(controllers: &[(Does, Tracking)], check: impl Fn(Ended)) {
        for rate in [90.0, 30.0] {
            (1..=8).for_each(|seed| check(watch(controllers, rate, seed)));
        }
    }

    /// White noise of so many millimetres, and a little of the rotation.
    fn noise(millimetres: f32) -> Tracking {
        Tracking { noise: millimetres / 1000.0, turning: millimetres * 0.0003, ..Tracking::default() }
    }

    #[test]
    fn trembling_and_outliers_are_no_movement() {
        let trembles = [
            noise(1.0),
            noise(2.0),
            noise(3.0),
            Tracking { outliers: 0.02, ..noise(1.0) },
            Tracking { outliers: 0.1, ..noise(3.0) },
            Tracking { wobble: 0.002, ..noise(2.0) },
            Tracking { room: 0.0005, ..noise(1.0) },
        ];
        for tracking in trembles {
            often(&[(Does::Laid(1.0, 0.0), tracking.clone())], |ended| {
                let FloorStep::Found(lying) = ended.step else { panic!("{:?} after {} with {tracking:?}", ended.step, ended.at) };
                assert!(lying.place.y.abs() < 0.005 && lying.unsure < WORTH_TELLING, "{lying:?} with {tracking:?}");
                assert!(ended.at < 12.0 && ended.fell < 0.35, "after {}, the meter fell by {} with {tracking:?}", ended.at, ended.fell);
            });
        }
    }

    #[test]
    fn a_room_that_turns_with_the_head_is_measured_or_asked_about() {
        for (room, off) in [(0.001, 0.01), (0.002, 0.01), (0.003, 0.01), (0.005, MOST_UNSURE)] {
            let found = Cell::new(0);
            often(&[(Does::Laid(1.0, 0.0), Tracking { room, ..noise(1.0) })], |ended| {
                found.set(found.get() + u32::from(matches!(ended.step, FloorStep::Found(_))));
                let (FloorStep::Found(lying) | FloorStep::Ask(lying)) = ended.step else { panic!("{:?} with {room}", ended.step) };
                assert!(lying.place.y.abs() < off && ended.at < 20.0, "{lying:?} after {} with {room}", ended.at);
                // It isn't asked about for being too high.
                assert!(!lying.question().contains("only"), "{}", lying.question());
            });
            // A little of it is no reason to ask.
            assert!(room > 0.001 || found.get() > 10, "found {} times of 16", found.get());
        }
    }

    #[test]
    fn a_short_gap_or_a_drift_does_not_begin_anew() {
        let gaps = Tracking { gaps: Some((1.0, 0.1, 0.9)), ..noise(1.0) };
        let drift = Tracking { drift: Some((1.5, 4.5)), ..noise(1.0) };
        for tracking in [gaps, drift] {
            often(&[(Does::Laid(1.0, 0.0), tracking.clone())], |ended| {
                let FloorStep::Found(lying) = ended.step else { panic!("{:?} after {} with {tracking:?}", ended.step, ended.at) };
                assert!((lying.place.y - ended.off).abs() < 0.006, "{lying:?}, {} off", ended.off);
            });
        }
    }

    #[test]
    fn a_jump_of_the_room_is_measured_anew_and_there_is_time_for_it() {
        for (laid, jumps) in [(1.0, 3.0), (21.0, 23.5)] {
            let tracking = Tracking { jump: Some((jumps, 0.04)), ..noise(1.0) };
            often(&[(Does::Laid(laid, 0.0), tracking)], |ended| {
                let FloorStep::Found(lying) = ended.step else { panic!("{:?} after {}", ended.step, ended.at) };
                assert!((lying.place.y - 0.04).abs() < 0.005 && ended.at > jumps + 1.8, "{lying:?} after {}", ended.at);
            });
        }
        // It doesn't count as moved by somebody: that one is on a desk.
        let jumps = Tracking { jump: Some((3.0, 0.04)), ..noise(1.0) };
        often(&[(Does::Lies(0.75), jumps.clone()), (Does::Held(1.1, 0.02), jumps)], |ended| {
            let asked = matches!(ended.step, FloorStep::Ask(Lying { device: 1, .. }));
            assert!(asked && ended.at >= ASK_AFTER, "{:?} after {}", ended.step, ended.at);
        });
    }

    #[test]
    fn a_hand_is_never_taken_for_the_floor() {
        for sway in [0.005, 0.01, 0.02] {
            let gaps = Tracking { outliers: 0.03, gaps: Some((1.5, 0.1, 0.6)), ..noise(3.0) };
            for tracking in [noise(0.5), noise(2.0), noise(5.0), gaps] {
                // Close to the floor somebody may be asked, but not at once.
                often(&[(Does::Held(0.3, sway), tracking.clone())], |ended| {
                    let fine = matches!(ended.step, FloorStep::Ask(_) | FloorStep::Failed(_)) && ended.at >= ASK_AFTER;
                    assert!(fine, "{:?} after {}, {sway} with {tracking:?}", ended.step, ended.at);
                });
            }
        }
        // A hand that sways much isn't even asked about.
        often(&[(Does::Held(0.3, 0.02), noise(2.0))], |ended| {
            assert_eq!(ended.step, FloorStep::Failed(FloorFlaw::NothingStill));
        });
        // One that hangs down in a hand isn't asked about while it is seen
        // well.
        often(&[(Does::Held(0.8, 0.01), noise(1.0))], |ended| {
            assert_eq!(ended.step, FloorStep::Failed(FloorFlaw::NothingStill));
        });
        // Nor is the tracking to blame while somebody waves it about.
        often(&[(Does::Held(0.6, 0.15), noise(0.5))], |ended| {
            assert_eq!(ended.step, FloorStep::Failed(FloorFlaw::NothingStill));
        });
    }

    #[test]
    fn one_on_a_low_table_is_not_taken_while_the_other_is_hidden_on_the_floor() {
        // Seen until it is almost there, and never again; or now and then.
        for gaps in [(3.9, 60.0, 61.0), (1.5, 0.3, 2.5)] {
            let hidden = Tracking { gaps: Some(gaps), ..noise(1.0) };
            often(&[(Does::Lies(0.4), noise(1.0)), (Does::Laid(3.0, 0.0), hidden)], |ended| {
                assert!(!matches!(ended.step, FloorStep::Found(Lying { device: 1, .. })), "{:?} after {}", ended.step, ended.at);
            });
        }
    }

    #[test]
    fn one_that_was_hidden_on_its_way_down_may_be_lower() {
        let hidden = |now: f64| if now < 2.5 { laid_down(now, 2.0, 0.0) } else { f32::NAN };
        let (step, at) = run(FloorSearch::new(None), |_| Some(EYES), |now| vec![laid_down(now, 0.0, 0.4), hidden(now)]);
        assert!(matches!(step, FloorStep::Ask(Lying { device: 1, .. })) && at < 5.0, "{step:?} after {at}");
    }

    #[test]
    fn where_it_is_seen_badly_the_user_hears_so() {
        // Never for long enough, or not at all where it lies.
        for gaps in [(0.4, 1.05, 2.0), (1.8, 60.0, 61.0)] {
            often(&[(Does::Laid(0.5, 0.0), Tracking { gaps: Some(gaps), ..noise(2.0) })], |ended| {
                assert_eq!(ended.step, FloorStep::Failed(FloorFlaw::PoorlyTracked), "after {}", ended.at);
            });
        }
        assert!(FloorFlaw::PoorlyTracked.advice().contains("base stations"));
        often(&[(Does::Laid(1.0, 0.0), Tracking { wobble: 0.05, ..noise(5.0) })], |ended| {
            assert_eq!(ended.step, FloorStep::Failed(FloorFlaw::PoorlyTracked), "after {}", ended.at);
        });
        // It is all over the place: the height is a guess, and says so.
        often(&[(Does::Laid(1.0, 0.0), Tracking { wobble: 0.015, ..noise(5.0) })], |ended| match ended.step {
            FloorStep::Ask(lying) => assert!(lying.place.y.abs() < MOST_UNSURE && lying.unsure <= MOST_UNSURE, "{lying:?}"),
            FloorStep::Found(lying) => assert!(lying.place.y.abs() < 0.01, "{lying:?}"),
            step => assert_eq!(step, FloorStep::Failed(FloorFlaw::PoorlyTracked)),
        });
        // On a desk it isn't taken, and not passed over either.  While it
        // trembles it takes longer than on the floor to be sure.
        often(&[(Does::Laid(1.0, 0.75), noise(5.0))], |ended| {
            assert!(matches!(ended.step, FloorStep::Ask(_)) && ended.at > 7.5, "{:?} after {}", ended.step, ended.at);
        });
        often(&[(Does::Laid(1.0, 0.75), Tracking { wobble: 0.008, ..noise(5.0) })], |ended| {
            assert!(matches!(ended.step, FloorStep::Ask(_)), "{:?} after {}", ended.step, ended.at);
        });
        let guess = Lying { device: 1, place: Vec3::ZERO, below_head: Some(1.6), unsure: 0.016 };
        assert!(guess.question().contains("2 cm off"), "{}", guess.question());
    }
}
