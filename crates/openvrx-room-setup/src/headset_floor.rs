//! Finding the floor with the headset itself, for somebody without a
//! controller: they have a few seconds to take it off and lay it down.
//!
//! What is looked at is the same as for a controller ([`FloorSearch`]): it
//! has to lie still, and far below where it was worn.  A headset can't show
//! anything while it lies there, so a clear result is taken at once, and an
//! unclear one is asked about when the user wears it again.

use glam::{Quat, Vec3};

use crate::{length_text, FloorFlaw, FloorSearch, FloorStep, HEADSET_ON_FLOOR_M};

/// How long there is to lay it down, in seconds.
const LAY_DOWN: f64 = 15.0;

/// Some seconds that run down, for a user who has to get somewhere first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Countdown {
    end: f64,
}

impl Countdown {
    /// Begin.  `now` is in seconds.
    pub fn new(seconds: f64, now: f64) -> Self {
        Self { end: now + seconds }
    }

    /// How many seconds are left, rounded up, to show them; `None` once they
    /// are over.
    pub fn left(&self, now: f64) -> Option<u32> {
        (now < self.end).then(|| (self.end - now).ceil().max(1.0) as u32)
    }
}

/// How the search with the headset is going.
#[derive(Debug, Clone, PartialEq)]
pub enum HeadsetFloorStep {
    /// There are so many seconds left to lay it down.
    LayDown(u32),
    /// It is time, and it still has to lie there a little.
    Waiting,
    /// The floor is this high.
    Found(f32),
    /// It may be this high: ask the user this.
    Ask(f32, String),
    /// It didn't work, and what to do.
    Failed(String),
}

/// The search.
pub struct HeadsetFloor {
    countdown: Countdown,
    search: FloorSearch,
    /// How high it was at most, which is where it was worn.
    worn: f32,
    /// Where it was seen last.
    last: Option<f32>,
}

impl HeadsetFloor {
    /// What to do, before it begins and while it goes on.
    pub const HOW: &str = "Lay the headset flat on the floor and leave it there for five seconds. Then put it on again.";

    /// Whom it is for, and what happens then: also hands without controllers
    /// can press the button.
    pub const OFFER: &str = "No controller to lay down? Press this: you have 15 seconds to lay the headset on the floor.";

    /// Begin, with the headset still worn.  `now` is in seconds.
    pub fn new(now: f64) -> Self {
        Self { countdown: Countdown::new(LAY_DOWN, now), search: FloorSearch::new(None), worn: f32::NEG_INFINITY, last: None }
    }

    /// Look at where the headset is and how it is turned, while it is
    /// tracked well.
    pub fn follow(&mut self, head: Option<(Vec3, Quat)>, now: f64) -> HeadsetFloorStep {
        let places = head.map(|(place, turn)| (0, place, turn));
        let head = head.map(|(place, _)| place).filter(|place| place.is_finite());
        if let Some(place) = head {
            (self.worn, self.last) = (self.worn.max(place.y), Some(place.y));
        }
        let height = |y: f32| y - HEADSET_ON_FLOOR_M;
        let left = self.countdown.left(now);
        // It may be taken off at once, so the highest place counts however short.
        match (self.search.follow(places.as_slice(), head.map(|_| self.worn), now), left) {
            (FloorStep::Found(lying), _) => HeadsetFloorStep::Found(height(lying.place.y)),
            (_, Some(left)) => HeadsetFloorStep::LayDown(left),
            (FloorStep::Ask(lying), None) => {
                let text = match (lying.off_text(), lying.below_head) {
                    (Some(off), _) => format!("The headset couldn't see well there, so the height may be {off} off. Was it on the floor?"),
                    (None, Some(below)) if lying.is_low() => {
                        format!("The headset lay {} below where you wore it. Was it on the floor, and not on something else?", length_text(below))
                    }
                    (None, below) => {
                        let below = length_text(below.unwrap_or_default());
                        format!("The headset lay only {below} below where you wore it. Was it on the floor, and not on a table?")
                    }
                };
                HeadsetFloorStep::Ask(height(lying.place.y), text)
            }
            (FloorStep::Waiting(_), None) => HeadsetFloorStep::Waiting,
            (FloorStep::Failed(flaw), None) => HeadsetFloorStep::Failed(self.advice(flaw)),
        }
    }

    fn advice(&self, flaw: FloorFlaw) -> String {
        match (self.last, flaw) {
            (None, _) => "The headset wasn't tracked. Look around until it is, and try again.".into(),
            (_, FloorFlaw::PoorlyTracked) => {
                "The headset wasn't tracked well enough on the floor. Lay it where nothing covers its front, in a bright \
                 room, and try again."
                    .into()
            }
            _ => format!("The headset didn't lie still far enough below where you wore it. {}", Self::HOW),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floor_search::traces::{Hand, Seen, Tracking};

    /// The headset is worn at 1.6 m for four seconds and then taken to
    /// `down` within a second.  Returns the end, and when that was.
    fn run(down: f32, tracked: impl Fn(f64) -> bool) -> (HeadsetFloorStep, f64) {
        let mut search = HeadsetFloor::new(50.0);
        for i in 0..4000 {
            let now = f64::from(i) * 0.01;
            let shaking = (now * 7.0).sin() as f32 * 0.02;
            let y = if now < 4.0 { 1.6 + shaking } else { 1.6 + (down - 1.6) * (now - 4.0).min(1.0) as f32 };
            match search.follow(tracked(now).then_some((Vec3::new(0.0, y, 0.0), Quat::IDENTITY)), 50.0 + now) {
                HeadsetFloorStep::LayDown(left) => assert!(now < LAY_DOWN && (1..=15).contains(&left)),
                HeadsetFloorStep::Waiting => assert!(now >= LAY_DOWN),
                step => return (step, now),
            }
        }
        panic!("it never ends");
    }

    #[test]
    fn a_headset_that_lies_on_the_floor_tells_where_that_is() {
        let (step, at) = run(0.03, |_| true);
        let HeadsetFloorStep::Found(height) = step else { panic!("{step:?}") };
        assert!((height - (0.03 - HEADSET_ON_FLOOR_M)).abs() < 1e-3 && (6.8..7.5).contains(&at), "{height} after {at}");
        // Hidden while it was laid down.
        let (step, _) = run(0.03, |now| !(3.5..8.0).contains(&now));
        assert!(matches!(step, HeadsetFloorStep::Found(_)), "{step:?}");
    }

    #[test]
    fn a_headset_that_is_taken_off_at_once_is_found() {
        let mut search = HeadsetFloor::new(0.0);
        for i in 0..50 {
            let y = if i == 0 { 1.6 } else { 0.0 };
            if let HeadsetFloorStep::Found(height) = search.follow(Some((Vec3::new(0.0, y, 0.0), Quat::IDENTITY)), f64::from(i) * 0.1) {
                assert!((height + HEADSET_ON_FLOOR_M).abs() < 1e-3, "{height}");
                return;
            }
        }
        panic!("it was never found");
    }

    #[test]
    fn a_headset_on_a_table_is_asked_about_and_one_that_is_worn_is_no_floor() {
        let (step, at) = run(0.75, |_| true);
        assert!(matches!(&step, HeadsetFloorStep::Ask(_, question) if question.contains("table")) && at >= LAY_DOWN, "{step:?}");
        let (step, _) = run(1.6, |_| true);
        assert!(matches!(&step, HeadsetFloorStep::Failed(advice) if advice.contains("floor")), "{step:?}");
        let (step, _) = run(0.0, |_| false);
        assert!(matches!(&step, HeadsetFloorStep::Failed(advice) if advice.contains("tracked")), "{step:?}");
    }

    /// A height that is asked about is as good as this at least, in metres.
    const MOST_OFF: f32 = 0.02;

    /// The same, as poor tracking shows it, and put down on the floor.
    fn run_poorly(tracking: &Tracking, seed: u64) -> HeadsetFloorStep {
        let (mut search, mut seen, head) = (HeadsetFloor::new(50.0), Seen::new(tracking.clone(), seed), Hand::new(0.03, seed));
        for i in 0..5000 {
            let now = f64::from(i) * 0.01;
            let part = (now - 4.0).clamp(0.0, 1.0) as f32;
            let worn = head.at(Vec3::new(0.0, 1.6, 0.0), now);
            let truly = (worn.0.lerp(Vec3::new(0.3, 0.05, 0.3), part), worn.1.slerp(Quat::from_rotation_x(1.0), part));
            match search.follow(seen.at(truly, now), 50.0 + now) {
                HeadsetFloorStep::LayDown(_) | HeadsetFloorStep::Waiting => {}
                step => return step,
            }
        }
        panic!("it never ends");
    }

    #[test]
    fn a_headset_that_is_seen_badly_is_found_or_says_so() {
        let noise = Tracking { noise: 0.003, turning: 0.001, ..Tracking::default() };
        let gaps = Tracking { outliers: 0.05, gaps: Some((1.5, 0.1, 0.6)), ..noise.clone() };
        for seed in 1..=12 {
            for tracking in [&noise, &gaps] {
                let step = run_poorly(tracking, seed);
                assert!(matches!(step, HeadsetFloorStep::Found(height) if height.abs() < 0.006), "{step:?} with {tracking:?}");
            }
            // Its cameras are covered as soon as it lies there.
            let step = run_poorly(&Tracking { gaps: Some((5.5, 60.0, 61.0)), ..noise.clone() }, seed);
            let told = matches!(&step, HeadsetFloorStep::Failed(advice) if advice.contains("covers"));
            assert!(told || matches!(step, HeadsetFloorStep::Found(_)), "{step:?}");
            // It seems to turn on the floor, which doesn't make it too high.
            let step = run_poorly(&Tracking { room: 0.003, ..noise.clone() }, seed);
            let asked = matches!(&step, HeadsetFloorStep::Ask(height, text) if height.abs() < MOST_OFF && !text.contains("only"));
            assert!(asked || matches!(step, HeadsetFloorStep::Found(_)), "{step:?}");
        }
    }

    #[test]
    fn the_offer_says_how_long_there_is() {
        assert!(HeadsetFloor::OFFER.contains(&format!("{LAY_DOWN} seconds")));
    }

    #[test]
    fn seconds_run_down() {
        let countdown = Countdown::new(5.0, 100.0);
        assert_eq!([100.0, 100.1, 104.5, 105.0].map(|now| countdown.left(now)), [Some(5), Some(5), Some(1), None]);
    }
}
