//! Keeping two rooms lined up while VR runs.
//!
//! With the mount known, every pair of poses gives the space by itself.  One
//! pair is as noisy as both systems together, and either may be wrong for a
//! while, so [`Follower`] doesn't take it as it comes:
//!
//! * The first answer is taken once the pairs agreed for a moment.
//! * From then on it is blended in gently: this follows the slow drift of a
//!   headset, and averages the noise.
//! * An answer far away from the current one is ignored at first: a glitch is
//!   over soon.  When it stays, and stays the same, the headset has
//!   re-centred, and the space goes there quickly, but without a jump.
//! * While one of the two isn't tracked, the space stays as it was.  The same
//!   when one stands still while the other moves: some drivers repeat the last
//!   pose as a good one when they lose a device.  What such a pose had pulled
//!   the space away by then is taken back.
//!
//! Without a mount it only makes the pairs, for a [`Learner`](super::Learner)
//! to find one.  A better mount takes the place of the one before without a
//! jump: the space goes where that puts it as gently as it follows a drift.
//!
//! The space is corrected at the place of the headset.  It must be right
//! there; a rotation about the far away origin of the other room would throw
//! it off.

use std::collections::VecDeque;

use glam::{DQuat, DVec3};
use openvrx_core::time::Timestamp;

use super::track::{latest, Track};
use super::{Mounting, Observed, Pair, Rigid};

/// The pairs have to agree for this long before the first answer counts.
const FIRST_LOOK: f64 = 0.3;
/// How fast the space follows, as the time in which 63 % of a difference is
/// gone: usually, and when it goes to another place.
const GENTLE: f64 = 0.5;
const QUICK: f64 = 0.2;
/// Further off than this isn't drift.
const FAR_DEGREES: f64 = 8.0;
const FAR_METRES: f64 = 0.08;
/// Quick following ends when it is this close: what is left is multiplied by
/// the distance to the base stations.  With devices too noisy for that it ends
/// after a while.
const CLOSE_DEGREES: f64 = 0.2;
const CLOSE_METRES: f64 = 0.003;
const QUICK_FOR: f64 = 1.5;
/// How long an answer far away has to stay before it is believed.
const PATIENCE: f64 = 1.0;
/// A tracking gap this short is nothing to tell the user.
const GAP: f64 = 0.3;
/// More than this is a movement, less may be noise.
const MOVED_DEGREES: f64 = 0.3;
const MOVED_METRES: f64 = 0.002;
/// Moving: it moved within this time.  Standing still: it didn't within that.
const MOVING: f64 = 0.3;
const STILL: f64 = 1.0;
/// Corrections closer together than this change nothing, and a longer pause
/// than that counts as that long, so that nothing jumps after one.
const SHORTEST_STEP: f64 = 0.004;
const LONGEST_STEP: f64 = 0.05;
/// How the space was, for taking back what a stuck pose did to it.
const HISTORY_STEP: f64 = 0.1;
const HISTORY: usize = 24;
/// The head turning at this rate halves what a pair counts: a millisecond of
/// error in time is more error in place, the faster it turns.
const FAST_SPIN: f64 = 2.0;
/// Nothing is unusual that is off by less than this.
const USUAL_DEGREES: f64 = 0.1;
const USUAL_METRES: f64 = 0.002;
/// The disagreement that is shown is an average over this time.
const SHOWN: f64 = 0.5;

/// How far the two systems are off each other.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Disagreement {
    /// At the headset, in millimetres.
    pub millimetres: f64,
    /// In degrees.
    pub degrees: f64,
}

/// Which of the two isn't tracked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// The headset.
    Headset,
    /// The device that is fixed to it.
    Device,
}

/// What is known of one of the two.
#[derive(Debug, Clone, Default)]
struct Side {
    /// Its last good poses, and when the last one came.
    track: Track,
    came: Option<Timestamp>,
    /// Where it was when it last moved, and when that was.
    moved: Option<(Rigid, Timestamp)>,
}

impl Side {
    fn see(&mut self, seen: Observed, now: Timestamp) {
        let moved = self.moved.is_none_or(|(place, _)| {
            let (angle, distance) = place.apart(&seen.place);
            angle.to_degrees() > MOVED_DEGREES || distance > MOVED_METRES
        });
        if moved {
            self.moved = Some((seen.place, now));
        }
        self.track.see(&seen);
        self.came = Some(now);
    }

    fn silent_for(&self, now: Timestamp) -> f64 {
        self.came.map_or(f64::INFINITY, |at| now.diff_secs(at))
    }

    fn still_for(&self, now: Timestamp) -> f64 {
        self.moved.map_or(f64::INFINITY, |(_, at)| now.diff_secs(at))
    }
}

/// An answer that isn't believed yet.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    space: Rigid,
    since: Timestamp,
}

/// Works out the space from live poses.  See the module.
#[derive(Debug, Clone)]
pub struct Follower {
    mounting: Option<Mounting>,
    /// The latest pair, while both are tracked.
    pair: Option<Pair>,
    headset: Side,
    device: Side,
    space: Option<Rigid>,
    /// Before the first answer, or an answer far away.
    candidate: Option<Candidate>,
    /// It is on its way to another place, since then.
    quick: Option<Timestamp>,
    /// When it got to where it is, by the first answer or quickly.  At first
    /// it still takes in more, so that it isn't stuck with a chance error.
    arrived: Timestamp,
    /// One of the two repeats its pose, and what the space was before.
    stuck: Option<(Lost, Option<Rigid>)>,
    history: VecDeque<(Timestamp, Rigid)>,
    disagreement: Option<Disagreement>,
    stepped: Option<Timestamp>,
}

impl Follower {
    /// With what is known of how the device is fixed.
    pub fn new(mounting: Option<Mounting>) -> Self {
        Self {
            mounting,
            pair: None,
            headset: Side::default(),
            device: Side::default(),
            space: None,
            candidate: None,
            quick: None,
            arrived: Timestamp::ZERO,
            stuck: None,
            history: VecDeque::with_capacity(HISTORY),
            disagreement: None,
            stepped: None,
        }
    }

    /// Use this from the next pose on.
    pub fn set_mounting(&mut self, mounting: Mounting) {
        self.mounting = Some(mounting);
    }

    /// Both at the latest moment, unless one of them isn't tracked.
    pub fn pair(&self) -> Option<&Pair> {
        self.pair.as_ref()
    }

    /// From the base stations' space to the headset's.  `None` until both
    /// were seen together and the mount is known.
    pub fn space(&self) -> Option<Rigid> {
        self.space
    }

    /// How far the two are off each other, as long as both are tracked.
    pub fn disagreement(&self) -> Option<Disagreement> {
        self.disagreement
    }

    /// Whether one of the two isn't tracked, so that the space stays as it
    /// was.  With both gone it is the headset.
    pub fn lost(&self, now: Timestamp) -> Option<Lost> {
        if self.headset.silent_for(now) > GAP {
            Some(Lost::Headset)
        } else if self.device.silent_for(now) > GAP {
            Some(Lost::Device)
        } else {
            self.stuck.map(|(lost, _)| lost)
        }
    }

    /// The headset was seen.
    pub fn see_headset(&mut self, seen: Observed, now: Timestamp) {
        self.headset.see(seen, now);
        self.step(now);
    }

    /// The device that is fixed to it was seen.
    pub fn see_device(&mut self, seen: Observed, now: Timestamp) {
        self.device.see(seen, now);
        self.step(now);
    }

    /// Correct the space with the latest poses.
    fn step(&mut self, now: Timestamp) {
        let since = self.stepped.map_or(LONGEST_STEP, |at| now.diff_secs(at));
        if since < SHORTEST_STEP {
            return;
        }
        let seconds = since.min(LONGEST_STEP);
        self.stepped = Some(now);

        self.pair = None;
        let delay = self.mounting.map_or(0.0, |mounting| mounting.delay);
        let Some(pair) = latest(&self.headset.track, &self.device.track, delay) else {
            // One of them is gone for now.  What it said last doesn't count
            // as staying the same, and what comes next may be wrong at first.
            self.candidate = None;
            self.quick = None;
            self.disagreement = None;
            return;
        };
        let is_stuck = self.is_stuck(now);
        if !is_stuck {
            self.pair = Some(pair);
        }
        let Some(mounting) = self.mounting else { return };
        // Where the headset is by the device, in the base stations' space.
        let by_device = pair.device.place * mounting.mount;
        if is_stuck {
            self.take_back(by_device.translation, seconds);
            return;
        }
        let measured = pair.headset * by_device.inverse();
        if !measured.is_finite() {
            return;
        }
        let trust = 1.0 / (1.0 + (pair.spin / FAST_SPIN).powi(2));
        let Some(space) = self.space else {
            self.look_first(measured, by_device.translation, trust, now);
            return;
        };
        let (angle, metres) = (space * by_device).apart(&pair.headset);
        let degrees = angle.to_degrees();
        let trust = trust * self.usual(degrees, metres);
        self.note(Disagreement { millimetres: metres * 1000.0, degrees }, seconds);

        if degrees > FAR_DEGREES || metres > FAR_METRES {
            if self.quick.is_none() && !self.stays_for(measured, by_device.translation, trust, now, PATIENCE) {
                return;
            }
            self.quick.get_or_insert(now);
        } else {
            self.candidate = None;
            let close = degrees < CLOSE_DEGREES && metres < CLOSE_METRES;
            if self.quick.is_some_and(|since| close || now.diff_secs(since) > QUICK_FOR) {
                self.quick = None;
                self.arrived = now;
            }
        }
        let share = if self.quick.is_some() {
            share(seconds, QUICK)
        } else {
            let time = now.diff_secs(self.arrived).clamp(QUICK, GENTLE);
            share(seconds, time) * trust
        };
        let next = blend(&space, &measured, by_device.translation, share);
        if next.is_finite() {
            self.space = Some(next);
            self.remember(next, now);
        }
    }

    /// Wait for the first pairs to agree, so that it doesn't start with a
    /// glitch.
    fn look_first(&mut self, measured: Rigid, at: DVec3, trust: f64, now: Timestamp) {
        if !self.stays_for(measured, at, trust, now, FIRST_LOOK) {
            return;
        }
        if let Some(candidate) = self.candidate.take() {
            self.space = Some(candidate.space);
            self.arrived = now;
            self.remember(candidate.space, now);
        }
    }

    /// Whether an answer has stayed the same for so long.
    fn stays_for(&mut self, measured: Rigid, at: DVec3, trust: f64, now: Timestamp, long: f64) -> bool {
        match &mut self.candidate {
            Some(candidate) if !is_far(&candidate.space, &measured, at) => {
                // The mean of the last few, not whichever comes last.
                candidate.space = blend(&candidate.space, &measured, at, 0.1 * trust);
                now.diff_secs(candidate.since) >= long
            }
            candidate => {
                *candidate = Some(Candidate { space: measured, since: now });
                false
            }
        }
    }

    /// Whether one of them repeats its pose: it stands still while the other
    /// one moves.
    fn is_stuck(&mut self, now: Timestamp) -> bool {
        let (headset, device) = (self.headset.still_for(now), self.device.still_for(now));
        let lost = match self.stuck {
            // Until it moves again, also when the other one rests.
            Some((Lost::Headset, _)) if headset > MOVING => Some(Lost::Headset),
            Some((Lost::Device, _)) if device > MOVING => Some(Lost::Device),
            _ if headset > STILL && device < MOVING => Some(Lost::Headset),
            _ if device > STILL && headset < MOVING => Some(Lost::Device),
            _ => None,
        };
        let Some(lost) = lost else {
            self.stuck = None;
            return false;
        };
        if self.stuck.is_none_or(|(before, _)| before != lost) {
            let side = if lost == Lost::Headset { &self.headset } else { &self.device };
            let moved = side.moved.map(|(_, at)| at);
            let before = self.history.iter().rev().find(|(at, _)| moved.is_some_and(|moved| *at <= moved));
            self.stuck = Some((lost, before.map(|(_, space)| *space)));
            self.candidate = None;
            self.quick = None;
            self.disagreement = None;
        }
        true
    }

    /// Go back to what the space was before a pose got stuck.
    fn take_back(&mut self, at: DVec3, seconds: f64) {
        if let (Some(space), Some((_, Some(before)))) = (self.space, self.stuck) {
            let next = blend(&space, &before, at, share(seconds, QUICK));
            if next.is_finite() {
                self.space = Some(next);
            }
        }
    }

    /// How much a pair counts by how far it is off: one that is off by more
    /// than they usually are pulls no harder than those do.
    fn usual(&self, degrees: f64, metres: f64) -> f64 {
        let Some(shown) = self.disagreement else { return 1.0 };
        let usual = |shown: f64, least: f64, now: f64| (shown.max(least) / now.max(f64::MIN_POSITIVE)).min(1.0);
        usual(shown.degrees, USUAL_DEGREES, degrees).min(usual(shown.millimetres / 1000.0, USUAL_METRES, metres))
    }

    fn note(&mut self, now: Disagreement, seconds: f64) {
        let share = share(seconds, SHOWN);
        self.disagreement = Some(self.disagreement.map_or(now, |shown| Disagreement {
            millimetres: shown.millimetres + (now.millimetres - shown.millimetres) * share,
            degrees: shown.degrees + (now.degrees - shown.degrees) * share,
        }));
    }

    fn remember(&mut self, space: Rigid, now: Timestamp) {
        if self.history.back().is_some_and(|(at, _)| now.diff_secs(*at) < HISTORY_STEP) {
            return;
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back((now, space));
    }
}

/// How much of a difference goes away in `seconds`.
fn share(seconds: f64, time: f64) -> f64 {
    1.0 - (-seconds / time).exp()
}

/// Whether two spaces put what is `at` this place far apart.
fn is_far(one: &Rigid, other: &Rigid, at: DVec3) -> bool {
    let place = Rigid::new(DQuat::IDENTITY, at);
    let (angle, metres) = (*one * place).apart(&(*other * place));
    angle.to_degrees() > FAR_DEGREES || metres > FAR_METRES
}

/// Go a share of the way from one space to another, so that what is `at` this
/// place moves there in a straight line.
fn blend(from: &Rigid, to: &Rigid, at: DVec3, share: f64) -> Rigid {
    let place = |space: &Rigid| space.rotation * at + space.translation;
    let rotation = from.rotation.slerp(to.rotation, share).normalize();
    let there = place(from).lerp(place(to), share);
    Rigid::new(rotation, there - rotation * at)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{turned, Random};
    use super::*;

    /// A head that keeps looking around, and both systems that watch it.
    struct Scene {
        /// Milliseconds since the start.
        time: u64,
        real: Rigid,
        mount: Rigid,
        follower: Follower,
        random: Random,
        noise: bool,
        /// What is seen of each: everything, nothing, or the same all over.
        headset: Seen,
        device: Seen,
        /// Largest step of a point in the room between two poses, in metres.
        largest_step: f64,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Seen {
        Live,
        Gone,
        Stuck(u64),
    }

    impl Scene {
        fn new() -> Self {
            let mount = Rigid::new(turned(180.0, -20.0, 3.0), DVec3::new(0.01, 0.06, 0.12));
            Self {
                time: 1000,
                real: Rigid::new(turned(137.0, 0.8, -1.1), DVec3::new(1.42, -0.31, -2.07)),
                mount,
                follower: Follower::new(Some(Mounting { mount, delay: 0.0 })),
                random: Random::new(11),
                noise: true,
                headset: Seen::Live,
                device: Seen::Live,
                largest_step: 0.0,
            }
        }

        fn now(&self) -> Timestamp {
            Timestamp::from_ns(self.time * 1_000_000)
        }

        /// The head in the headset's space of the start.
        fn head(ms: f64) -> Rigid {
            let t = ms / 1000.0;
            let rotation = turned(50.0 * (0.9 * t).sin(), 25.0 * (1.3 * t).sin(), 12.0 * (0.7 * t).sin());
            Rigid::new(rotation, DVec3::new(0.4 * (0.5 * t).sin(), 1.6 + 0.05 * (1.1 * t).sin(), 0.3 * (0.6 * t).cos()))
        }

        fn observe(place: impl Fn(f64) -> Rigid, ms: u64) -> Observed {
            let (before, here, after) = (place(ms as f64 - 1.0), place(ms as f64), place(ms as f64 + 1.0));
            Observed {
                place: here,
                velocity: (after.translation - before.translation) / 0.002,
                spin: (after.rotation * before.rotation.conjugate()).to_scaled_axis() / 0.002,
                at: Timestamp::from_ns(ms * 1_000_000),
            }
        }

        /// Let time pass.  `recentred` is what the headset did to its space.
        fn run(&mut self, ms: u64, recentred: Rigid) {
            let start = Scene::new().real;
            let (mount, noise) = (self.mount, self.noise);
            self.real = recentred * start;
            for _ in 0..ms {
                self.time += 1;
                let before = self.follower.space();
                // The headset every 11 ms, the device every 4 ms, as they come.
                if self.time % 11 == 0 {
                    if let Some(seen) = seen(self.headset, self.time, |ms| Self::observe(|ms| recentred * Self::head(ms), ms)) {
                        self.follower.see_headset(seen, self.now());
                    }
                }
                if self.time % 4 == 0 {
                    let place = |ms: f64| start.inverse() * Self::head(ms) * mount.inverse();
                    if let Some(mut seen) = seen(self.device, self.time, |ms| Self::observe(place, ms)) {
                        if noise && self.device == Seen::Live {
                            seen.place.translation += self.random.normal_vector() * 0.0015;
                            seen.place.rotation *= DQuat::from_scaled_axis(self.random.normal_vector() * 0.0025);
                        }
                        self.follower.see_device(seen, self.now());
                    }
                }
                if let (Some(before), Some(after)) = (before, self.follower.space()) {
                    self.largest_step = self.largest_step.max(hand(&before).distance(hand(&after)));
                }
            }
        }

        /// How far a hand in front of the user is off, in millimetres, and the
        /// space in degrees.
        fn off(&self) -> (f64, f64) {
            let space = self.follower.space().unwrap();
            (hand(&space).distance(hand(&self.real)) * 1000.0, space.apart(&self.real).0.to_degrees())
        }

        #[track_caller]
        fn assert_right(&self) {
            let (millimetres, degrees) = self.off();
            assert!(millimetres < 10.0 && degrees < 0.5, "off by {millimetres:.1} mm, {degrees:.2}°");
        }
    }

    fn seen(what: Seen, now: u64, at: impl Fn(u64) -> Observed) -> Option<Observed> {
        match what {
            Seen::Live => Some(at(now)),
            Seen::Gone => None,
            // As if it were new, which is what makes it hard to notice.
            Seen::Stuck(since) => Some(Observed {
                at: Timestamp::from_ns(now * 1_000_000),
                velocity: DVec3::ZERO,
                spin: DVec3::ZERO,
                ..at(since)
            }),
        }
    }

    /// Where a space puts a hand near the user, given in the other room.
    fn hand(space: &Rigid) -> DVec3 {
        let there = Scene::new().real.inverse() * Rigid::new(DQuat::IDENTITY, DVec3::new(0.3, 1.2, -0.3));
        (*space * there).translation
    }

    #[test]
    fn it_finds_the_space_and_keeps_it() {
        let mut scene = Scene::new();
        scene.run(200, Rigid::IDENTITY);
        assert_eq!(scene.follower.space(), None, "one look isn't enough");
        scene.run(5000, Rigid::IDENTITY);
        scene.assert_right();
        assert_eq!(scene.follower.lost(scene.now()), None);
        let shown = scene.follower.disagreement().unwrap();
        assert!((0.5..10.0).contains(&shown.millimetres) && shown.degrees < 1.0, "{shown:?}");
        assert!(scene.largest_step < 0.003, "{}", scene.largest_step);
    }

    #[test]
    fn a_better_mount_is_taken_without_a_jump() {
        let mut scene = Scene::new();
        let right = scene.mount;
        scene.follower = Follower::new(None);
        scene.run(1000, Rigid::IDENTITY);
        assert!(scene.follower.space().is_none() && scene.follower.pair().is_some(), "that can be learnt from");
        let about = right * Rigid::new(turned(2.0, 0.0, 0.0), DVec3::new(0.03, 0.0, 0.0));
        scene.follower.set_mounting(Mounting { mount: about, delay: 0.0 });
        scene.run(4000, Rigid::IDENTITY);
        assert!(scene.off().0 > 15.0);
        scene.largest_step = 0.0;
        scene.follower.set_mounting(Mounting { mount: right, delay: 0.0 });
        scene.run(6000, Rigid::IDENTITY);
        scene.assert_right();
        assert!(scene.largest_step < 0.003, "{}", scene.largest_step);
    }

    #[test]
    fn it_follows_a_slow_drift() {
        let mut scene = Scene::new();
        scene.run(2000, Rigid::IDENTITY);
        for step in 1..=100 {
            let share = f64::from(step) / 100.0;
            scene.run(100, Rigid::new(turned(4.0 * share, 0.0, 0.0), DVec3::new(0.1, 0.02, 0.0) * share));
        }
        let (millimetres, degrees) = scene.off();
        assert!(millimetres < 30.0 && degrees < 1.0, "off by {millimetres:.1} mm, {degrees:.2}°");
        scene.run(4000, Rigid::new(turned(4.0, 0.0, 0.0), DVec3::new(0.1, 0.02, 0.0)));
        scene.assert_right();
        assert!(scene.largest_step < 0.003, "{}", scene.largest_step);
    }

    #[test]
    fn a_short_glitch_changes_nothing() {
        let mut scene = Scene::new();
        scene.run(4000, Rigid::IDENTITY);
        scene.run(700, Rigid::new(turned(40.0, 0.0, 0.0), DVec3::new(0.6, 0.0, 0.2)));
        assert!(scene.follower.disagreement().unwrap().millimetres > 100.0, "it is shown");
        scene.real = Scene::new().real;
        scene.assert_right();
        scene.run(1000, Rigid::IDENTITY);
        scene.assert_right();
    }

    #[test]
    fn a_recentred_headset_is_followed_within_two_seconds() {
        for recentred in [
            Rigid::new(turned(90.0, 0.0, 0.0), DVec3::new(1.0, 0.1, -0.7)),
            Rigid::new(turned(180.0, 0.0, 0.0), DVec3::ZERO),
            Rigid::new(turned(0.0, 0.0, 0.0), DVec3::new(0.0, 0.3, 0.0)),
        ] {
            let mut scene = Scene::new();
            scene.run(4000, Rigid::IDENTITY);
            scene.run(2200, recentred);
            let (millimetres, degrees) = scene.off();
            assert!(millimetres < 25.0 && degrees < 1.5, "off by {millimetres:.1} mm, {degrees:.2}°");
            scene.run(3000, recentred);
            scene.assert_right();
        }
    }

    #[test]
    fn the_space_is_held_while_one_of_the_two_is_gone() {
        for lost in [Lost::Headset, Lost::Device] {
            let mut scene = Scene::new();
            scene.run(4000, Rigid::IDENTITY);
            let before = scene.follower.space();
            match lost {
                Lost::Headset => scene.headset = Seen::Gone,
                Lost::Device => scene.device = Seen::Gone,
            }
            scene.run(200, Rigid::IDENTITY);
            assert_eq!(scene.follower.lost(scene.now()), None, "a short gap is nothing");
            scene.run(5000, Rigid::IDENTITY);
            assert_eq!(scene.follower.lost(scene.now()), Some(lost));
            assert!(scene.follower.disagreement().is_none() && scene.follower.pair().is_none());
            let (now, before) = (scene.follower.space().unwrap(), before.unwrap());
            assert!(now.apart(&before).1 < 0.005, "it stays as it was");
            (scene.headset, scene.device) = (Seen::Live, Seen::Live);
            scene.run(1000, Rigid::IDENTITY);
            assert_eq!(scene.follower.lost(scene.now()), None);
            scene.assert_right();
            assert!(scene.largest_step < 0.003, "nothing jumps: {}", scene.largest_step);
        }
    }

    #[test]
    fn a_pose_that_is_repeated_counts_as_lost() {
        for lost in [Lost::Headset, Lost::Device] {
            let mut scene = Scene::new();
            scene.run(4000, Rigid::IDENTITY);
            match lost {
                Lost::Headset => scene.headset = Seen::Stuck(scene.time),
                Lost::Device => scene.device = Seen::Stuck(scene.time),
            }
            scene.run(4000, Rigid::IDENTITY);
            assert_eq!(scene.follower.lost(scene.now()), Some(lost));
            // What it did until it was noticed is taken back.
            let (millimetres, degrees) = scene.off();
            assert!(millimetres < 15.0 && degrees < 1.0, "off by {millimetres:.1} mm, {degrees:.2}°");
            (scene.headset, scene.device) = (Seen::Live, Seen::Live);
            scene.run(3000, Rigid::IDENTITY);
            assert_eq!(scene.follower.lost(scene.now()), None);
            scene.assert_right();
        }
    }

    #[test]
    fn a_recentre_while_the_device_is_gone_is_followed_afterwards() {
        let recentred = Rigid::new(turned(-60.0, 0.0, 0.0), DVec3::new(0.5, 0.0, 0.5));
        let mut scene = Scene::new();
        scene.run(4000, Rigid::IDENTITY);
        scene.device = Seen::Gone;
        scene.run(1000, recentred);
        scene.device = Seen::Live;
        scene.run(4000, recentred);
        scene.assert_right();
    }

    #[test]
    fn what_comes_after_a_gap_is_not_trusted_at_once() {
        let recentred = Rigid::new(turned(-60.0, 0.0, 0.0), DVec3::new(0.5, 0.0, 0.5));
        let mut scene = Scene::new();
        scene.run(4000, Rigid::IDENTITY);
        // Long enough to follow it quickly.
        scene.run(1100, recentred);
        assert!(scene.follower.quick.is_some());
        scene.headset = Seen::Gone;
        scene.run(1000, recentred);
        let before = scene.follower.space().unwrap();
        scene.headset = Seen::Live;
        scene.run(200, Rigid::new(recentred.rotation, DVec3::new(1.5, 0.0, 0.5)));
        let (_, metres) = scene.follower.space().unwrap().apart(&before);
        assert!(metres < 0.02, "it moved by {metres} m");
    }

    #[test]
    fn a_still_head_is_not_lost() {
        let mount = Scene::new().mount;
        let mut follower = Follower::new(Some(Mounting { mount, delay: 0.0 }));
        let still = |at: u64| Observed {
            place: Rigid::new(turned(20.0, 5.0, 0.0), DVec3::new(0.0, 1.6, 0.0)),
            velocity: DVec3::ZERO,
            spin: DVec3::ZERO,
            at: Timestamp::from_ns(at * 1_000_000),
        };
        for ms in (0..10_000).step_by(10) {
            let now = Timestamp::from_ns(ms * 1_000_000);
            follower.see_headset(still(ms), now);
            follower.see_device(still(ms), now);
        }
        let now = Timestamp::from_ns(9_990 * 1_000_000);
        assert_eq!(follower.lost(now), None);
        assert!(follower.space().is_some() && follower.disagreement().unwrap().millimetres < 0.01);
    }

    #[test]
    fn numbers_that_make_no_sense_never_get_out() {
        let mut scene = Scene::new();
        scene.run(2000, Rigid::IDENTITY);
        for bad in [f64::NAN, f64::INFINITY, 1e300] {
            for _ in 0..20 {
                scene.time += 10;
                let mut seen = Scene::observe(Scene::head, scene.time);
                seen.place.translation.x = bad;
                scene.follower.see_headset(seen, scene.now());
                let mut seen = Scene::observe(Scene::head, scene.time);
                seen.spin.y = bad;
                scene.follower.see_device(seen, scene.now());
                assert!(scene.follower.space().unwrap().is_finite());
            }
        }
        scene.run(3000, Rigid::IDENTITY);
        scene.assert_right();
    }
}
