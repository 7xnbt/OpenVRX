//! Finding out how the device is fixed to the headset while it is used.
//!
//! Nobody has to do anything for this but move, as everyone does.
//! [`Learner`] picks pairs that say something new and hands them out as a
//! [`Job`] now and then, which takes too long for a driver's thread.  What the
//! job says ([`Lesson`]) is used from then on, and the next one makes it
//! better.
//!
//! With every answer comes how sure it is.  An answer only takes the place of
//! the one before when it is surer: after a start there are few pairs at first,
//! and they know less than a whole session did.
//!
//! The exception is a device that slipped.  When the latest pairs agree with
//! one another, but not with what is known, it sits differently now, and the
//! older pairs are forgotten.

use std::collections::VecDeque;

use openvrx_core::time::Timestamp;

use super::solve::{misfit, FEWEST_PAIRS};
use super::{solve, Coverage, Fit, Known, Mounting, Movement, Pair, Refusal};

/// So many pairs are kept.  At least 25 full turns of the head are in them.
const KEPT: usize = 600;
/// A pair says something new when the head has turned or gone this far.
const NEW_RADIANS: f64 = 0.04;
const NEW_METRES: f64 = 0.02;
/// While the head turns faster than this, in radians a second, a pair says
/// more about the clocks of the two systems than about the mount.
const FASTEST_SPIN: f64 = 4.0;
/// So many new pairs are worth another job, at most this often in seconds.
const WORTH_A_JOB: usize = 30;
const PAUSE: f64 = 1.0;
/// So many of the latest pairs are looked at by themselves.
const LATEST: usize = 150;
/// The latest pairs say that the device moved when their mount is at least
/// this far from the known one, and fits them this much better.
const MOVED_METRES: f64 = 0.012;
const MOVED_DEGREES: f64 = 2.5;
const FITS_BETTER: f64 = 0.7;
/// What was known before a start is no surer than this: the device may have
/// been touched since.
const KEPT_MM: f64 = 5.0;
const KEPT_DEGREES: f64 = 0.7;
/// And what is known gets less sure by this with every job that doesn't
/// replace it, but no less than after a start: nothing is held on to for ever,
/// and an hour of sitting still is no reason to forget what was learnt.
const AGING: f64 = 1.02;
/// The next pair may be a little earlier than the last, when another delay is
/// reckoned with.  Further back than this, in seconds, the clock was set anew.
const NEW_CLOCK: f64 = 0.5;

/// Collects pairs.  See the module.
#[derive(Debug, Clone, Default)]
pub struct Learner {
    known: Option<Known>,
    pairs: VecDeque<Pair>,
    /// Pairs that no job has seen.
    fresh: usize,
    asked: Option<Timestamp>,
    working: bool,
}

/// Pairs to work out.
#[derive(Debug, Clone)]
pub struct Job {
    pairs: Vec<Pair>,
    known: Option<Known>,
}

/// What a job says, when it knows better than before.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lesson {
    /// How the device is fixed.
    pub fit: Fit,
    /// It sits differently than before.
    pub moved: bool,
}

/// What came of a job.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    result: Result<Option<Lesson>, Refusal>,
}

impl Learner {
    /// `known` is how the device was fixed the last time.
    pub fn new(known: Option<Known>) -> Self {
        let known = known.map(|known| Known {
            unsure_mm: known.unsure_mm.max(KEPT_MM),
            unsure_degrees: known.unsure_degrees.max(KEPT_DEGREES),
            ..known
        });
        Self { known, ..Self::default() }
    }

    /// Take in a pair, if it says something new.
    pub fn add(&mut self, pair: &Pair) {
        if pair.spin > FASTEST_SPIN {
            return;
        }
        if let Some(last) = self.pairs.back() {
            let (angle, way) = last.headset.apart(&pair.headset);
            let since = pair.at.diff_secs(last.at);
            if since < -NEW_CLOCK {
                self.pairs.clear();
                self.fresh = 0;
            } else if since < 0.0 || angle < NEW_RADIANS && way < NEW_METRES {
                return;
            }
        }
        if self.pairs.len() == KEPT {
            self.pairs.pop_front();
        }
        self.pairs.push_back(*pair);
        self.fresh += 1;
    }

    /// Something to work out, when there is enough that is new.  Give what
    /// comes of it to [`take`](Self::take); until then there is no other.
    pub fn job(&mut self, now: Timestamp) -> Option<Job> {
        let too_early = self.asked.is_some_and(|at| now.diff_secs(at) < PAUSE);
        if self.working || too_early || self.fresh < WORTH_A_JOB || self.pairs.len() < FEWEST_PAIRS {
            return None;
        }
        self.asked = Some(now);
        self.working = true;
        self.fresh = 0;
        Some(Job { pairs: self.pairs.iter().copied().collect(), known: self.known })
    }

    /// Take what came of the last job.  `None` when what is known stays.
    pub fn take(&mut self, outcome: Outcome) -> Result<Option<Lesson>, Refusal> {
        self.working = false;
        let Some(lesson) = outcome.result? else {
            if let Some(known) = &mut self.known {
                let aged = |unsure: f64, most: f64| unsure.max((unsure * AGING).min(most));
                known.unsure_mm = aged(known.unsure_mm, KEPT_MM);
                known.unsure_degrees = aged(known.unsure_degrees, KEPT_DEGREES);
            }
            return Ok(None);
        };
        self.known = Some(lesson.fit.known);
        if lesson.moved {
            // Those that came since the job began are newer still.
            let old = self.pairs.len().saturating_sub(LATEST + self.fresh);
            self.pairs.drain(..old);
        }
        Ok(Some(lesson))
    }

    /// The movements that the pairs lack.
    pub fn missing(&self) -> Vec<Movement> {
        self.coverage().missing()
    }

    /// How far it is on the way to a first answer, from 0 to 1.
    pub fn progress(&self) -> f64 {
        let pairs = self.pairs.len() as f64 / FEWEST_PAIRS as f64;
        (0.5 * pairs.min(1.0) + 0.5 * self.coverage().share()).min(1.0)
    }

    fn coverage(&self) -> Coverage {
        let mut coverage = Coverage::default();
        self.pairs.iter().for_each(|pair| coverage.add(pair.headset.rotation));
        coverage
    }
}

impl Job {
    /// Work it out.  This takes some milliseconds.
    pub fn run(&self) -> Outcome {
        Outcome { result: self.lesson() }
    }

    fn lesson(&self) -> Result<Option<Lesson>, Refusal> {
        let latest = &self.pairs[self.pairs.len().saturating_sub(LATEST)..];
        if let Some(known) = &self.known {
            // Nothing older has a say here.
            if let Some(fit) = solve(latest, None).ok().filter(|fit| is_elsewhere(known, fit, latest)) {
                return Ok(Some(Lesson { fit, moved: true }));
            }
        }
        let fit = solve(&self.pairs, self.known.as_ref().map(|known| &known.mounting))?;
        let is_surer = |known: &Known| fit.known.unsure_mm <= known.unsure_mm && fit.known.unsure_degrees <= known.unsure_degrees;
        Ok(self.known.as_ref().is_none_or(is_surer).then_some(Lesson { fit, moved: false }))
    }
}

/// Whether the latest pairs have the device at another place than it is known
/// to be, and mean it.
fn is_elsewhere(known: &Known, latest: &Fit, pairs: &[Pair]) -> bool {
    let now = latest.known;
    let (radians, metres) = known.mounting.mount.apart(&now.mounting.mount);
    let far = |off: f64, least: f64, unsure: f64| off > least.max(3.0 * unsure);
    if !far(metres, MOVED_METRES, now.unsure_mm / 1000.0) && !far(radians.to_degrees(), MOVED_DEGREES, now.unsure_degrees) {
        return false;
    }
    let before = Mounting { delay: now.mounting.delay, ..known.mounting };
    misfit(pairs, now.mounting) < FITS_BETTER * misfit(pairs, before)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{turned, Watched};
    use super::super::Rigid;
    use super::*;
    use glam::DVec3;

    /// Let the learner see everything for a while, and work out its jobs at
    /// once.  Returns every lesson with when it came.
    fn watch(learner: &mut Learner, watched: &mut Watched, from: f64, to: f64) -> Vec<(f64, Result<Option<Lesson>, Refusal>)> {
        let mut lessons = Vec::new();
        for pair in watched.pairs(from, to, 0.02) {
            learner.add(&pair);
            if let Some(job) = learner.job(pair.at) {
                assert!(learner.job(pair.at).is_none(), "one at a time");
                lessons.push((pair.at.as_secs_f64(), learner.take(job.run())));
            }
        }
        lessons
    }

    /// How far what is known is off, in millimetres.
    fn off(learner: &Learner, watched: &Watched) -> f64 {
        learner.known.unwrap().mounting.mount.apart(&watched.mount).1 * 1000.0
    }

    fn slips(lessons: &[(f64, Result<Option<Lesson>, Refusal>)]) -> Vec<f64> {
        lessons.iter().filter(|(_, lesson)| matches!(lesson, Ok(Some(Lesson { moved: true, .. })))).map(|(at, _)| *at).collect()
    }

    #[test]
    fn it_learns_within_seconds_and_gets_better() {
        let (mut learner, mut watched) = (Learner::default(), Watched::real(1));
        assert_eq!((learner.progress(), learner.missing()), (0.0, Movement::ALL.to_vec()));
        let lessons = watch(&mut learner, &mut watched, 10.0, 60.0);
        let (when, first) = lessons.iter().find_map(|(at, lesson)| Some((*at, lesson.as_ref().ok()?.as_ref()?))).unwrap();
        let first = first.fit.known.mounting.mount.apart(&watched.mount).1;
        assert!(when < 22.0 && first < 0.04, "{when} {first}");
        assert!(off(&learner, &watched) < 5.0 && slips(&lessons).is_empty(), "{}", off(&learner, &watched));
        assert!(learner.missing().is_empty() && learner.progress() == 1.0);
    }

    #[test]
    fn a_device_that_slipped_is_noticed_within_seconds() {
        for (seed, turn) in [(2, 12.0), (3, 30.0), (4, 80.0)] {
            let (mut learner, mut watched) = (Learner::default(), Watched::real(seed));
            assert!(slips(&watch(&mut learner, &mut watched, 10.0, 60.0)).is_empty());
            watched.mount = watched.mount * Rigid::new(turned(turn, 5.0, 0.0), DVec3::new(0.03, 0.0, 0.01));
            let slips = slips(&watch(&mut learner, &mut watched, 60.0, 90.0));
            assert!(slips.first().is_some_and(|at| *at < 72.0), "{turn}: {slips:?}");
            assert!(off(&learner, &watched) < 6.0, "{turn}: {}", off(&learner, &watched));
        }
    }

    #[test]
    fn a_small_twist_is_noticed_in_calm_play() {
        for seed in 0..3 {
            let (mut learner, mut watched) = (Learner::default(), Watched::real(seed));
            watch(&mut learner, &mut watched, 10.0, 60.0);
            // On one screw, on top of the headset.
            watched.mount = watched.mount * Rigid::new(turned(8.0, 0.0, 0.0), DVec3::ZERO);
            watched.swing = [40.0, 9.0, 4.0];
            watch(&mut learner, &mut watched, 60.0, 120.0);
            let angle = learner.known.unwrap().mounting.mount.apart(&watched.mount).0.to_degrees();
            assert!(angle < 2.0, "{seed}: {angle}");
        }
    }

    #[test]
    fn hours_of_calm_dont_wear_out_what_is_known() {
        let known = Known { mounting: Mounting { mount: Rigid::IDENTITY, delay: 0.0 }, unsure_mm: 1.0, unsure_degrees: 0.1 };
        let mut learner = Learner { known: Some(known), ..Learner::default() };
        for _ in 0..2000 {
            learner.take(Outcome { result: Ok(None) }).unwrap();
        }
        let known = learner.known.unwrap();
        assert_eq!((known.unsure_mm, known.unsure_degrees), (KEPT_MM, KEPT_DEGREES));
    }

    #[test]
    fn moving_less_is_no_slip() {
        for seed in 0..4 {
            let (mut learner, mut watched) = (Learner::default(), Watched::real(seed));
            watch(&mut learner, &mut watched, 10.0, 50.0);
            let before = off(&learner, &watched);
            watched.swing = [25.0, 6.0, 2.0];
            let slips = slips(&watch(&mut learner, &mut watched, 50.0, 100.0));
            assert!(slips.is_empty(), "{seed}: {slips:?}");
            assert!(off(&learner, &watched) < before + 3.0, "{seed}: {before} {}", off(&learner, &watched));
        }
    }

    #[test]
    fn a_good_calibration_is_not_given_up_for_a_few_seconds() {
        for seed in 0..4 {
            let mut watched = Watched::real(seed);
            let known = Known { mounting: Mounting { mount: watched.mount, delay: 0.022 }, unsure_mm: 1.0, unsure_degrees: 0.1 };
            let mut learner = Learner::new(Some(known));
            for part in 0..6 {
                let from = 10.0 + 4.0 * f64::from(part);
                watch(&mut learner, &mut watched, from, from + 4.0);
                assert!(off(&learner, &watched) < 6.0, "{seed} {part}: {}", off(&learner, &watched));
            }
        }
    }

    #[test]
    fn a_bad_calibration_is_corrected() {
        let mut watched = Watched::real(3);
        // As the calibration of 30 seconds left it once: 25 mm and 1° off.
        let mount = watched.mount * Rigid::new(turned(1.0, 0.0, 0.0), DVec3::new(0.02, 0.01, 0.01));
        let mut learner = Learner::new(Some(Known { mounting: Mounting { mount, delay: 0.0 }, unsure_mm: 50.0, unsure_degrees: 5.0 }));
        watch(&mut learner, &mut watched, 10.0, 40.0);
        assert!(off(&learner, &watched) < 5.0, "{}", off(&learner, &watched));
    }

    #[test]
    fn another_delay_costs_no_pairs() {
        let (mut learner, mut watched) = (Learner::default(), Watched::real(6));
        let pairs = watched.pairs(10.0, 13.0, 0.05);
        pairs.iter().for_each(|pair| learner.add(pair));
        let (count, last) = (learner.pairs.len(), pairs.last().unwrap());
        let back = |ns: u64| Pair { at: Timestamp::from_ns(last.at.as_ns() - ns), headset: Rigid::IDENTITY, ..*last };
        learner.add(&back(30_000_000));
        assert_eq!(learner.pairs.len(), count);
        learner.add(&back(2_000_000_000));
        assert_eq!(learner.pairs.len(), 1, "that is another clock");
    }

    #[test]
    fn a_head_that_rests_teaches_nothing() {
        let (mut learner, mut watched) = (Learner::default(), Watched { swing: [0.0; 3], ..Watched::real(4) });
        assert!(watch(&mut learner, &mut watched, 10.0, 14.0).is_empty());
        let mut in_the_hand = Watched { loose: 0.2, ..Watched::real(5) };
        let lessons = watch(&mut Learner::default(), &mut in_the_hand, 10.0, 60.0);
        assert!(!lessons.is_empty() && lessons.iter().all(|(_, lesson)| lesson.is_err()), "{lessons:?}");
    }
}
