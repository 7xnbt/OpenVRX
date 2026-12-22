//! Whose world is seen, and how one gives way to another.

use super::frames::Frame;

/// A program that hasn't delivered a frame for this long is stuck or busy
/// with something else; its last picture, hanging in front of the eyes, would
/// only make the user sick.
pub const FROZEN_NS: u64 = 1_000_000_000;
/// Time a world takes to appear or to disappear.
const CHANGE_SECONDS: f32 = 0.4;
/// Time the world takes to darken behind the dashboard.
const DIM_SECONDS: f32 = 0.2;

/// The scene application whose frames are in the picture.
struct Shown {
    session: u32,
    /// Its last frame, once the session itself is gone.
    kept: Option<Frame>,
}

/// The stage.
#[derive(Default)]
pub struct Stage {
    shown: Option<Shown>,
    weight: f32,
    dim: f32,
    at_ns: u64,
}

/// Move a value towards a goal.
fn towards(value: f32, goal: f32, step: f32) -> f32 {
    if value < goal {
        (value + step).min(goal)
    } else {
        (value - step).max(goal)
    }
}

impl Stage {
    /// Go on to `now_ns`.  `wanted` is the scene application to show, if it
    /// has something to show; `dim` is how dark the world should be.
    pub fn advance(&mut self, now_ns: u64, wanted: Option<u32>, dim: f32) {
        // A pause of the compositor doesn't count as time that passed.
        let seconds = (now_ns.saturating_sub(self.at_ns) as f32 / 1e9).min(0.05);
        self.at_ns = now_ns;
        self.dim = towards(self.dim, dim, seconds / DIM_SECONDS);
        let step = seconds / CHANGE_SECONDS;
        if self.shown.is_none() || self.weight <= 0.0 {
            // Nothing is in the way of the next one.
            match wanted {
                Some(session) if self.session() != Some(session) => self.shown = Some(Shown { session, kept: None }),
                None => self.shown = None,
                _ => {}
            }
        }
        let welcome = wanted.is_some() && wanted == self.session();
        self.weight = towards(self.weight, if welcome { 1.0 } else { 0.0 }, step);
    }

    /// A session is gone; if it is shown, its last frame fades out.
    pub fn closed(&mut self, session: u32, last: Option<Frame>) {
        if self.session() == Some(session) {
            match last {
                Some(frame) if self.weight > 0.0 => self.shown = Some(Shown { session, kept: Some(frame) }),
                _ => {
                    self.shown = None;
                    self.weight = 0.0;
                }
            }
        }
    }

    /// The program whose world is in the picture.
    pub fn session(&self) -> Option<u32> {
        self.shown.as_ref().map(|s| s.session)
    }

    /// The last frame of a session that is gone already.
    pub fn kept(&self) -> Option<&Frame> {
        self.shown.as_ref()?.kept.as_ref()
    }

    /// How much of the world is seen instead of the surroundings, 0 to 1.
    /// Changes softly at both ends.
    pub fn weight(&self) -> f32 {
        self.weight * self.weight * (3.0 - 2.0 * self.weight)
    }

    /// How dark the world is at the moment.
    pub fn dim(&self) -> f32 {
        self.dim
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: u64 = 11_111_111;

    struct Show {
        stage: Stage,
        now: u64,
    }

    impl Show {
        fn run(&mut self, wanted: Option<u32>, refreshes: u32) -> Vec<(Option<u32>, f32)> {
            (0..refreshes)
                .map(|_| {
                    self.now += REFRESH;
                    self.stage.advance(self.now, wanted, 0.0);
                    (self.stage.session(), self.stage.weight())
                })
                .collect()
        }
    }

    fn show() -> Show {
        Show { stage: Stage::default(), now: 1_000_000_000 }
    }

    #[test]
    fn a_program_appears_and_disappears_evenly() {
        let mut show = show();
        let steps = show.run(Some(3), 60);
        assert!(steps.windows(2).all(|w| w[1].1 >= w[0].1 && w[1].1 - w[0].1 < 0.06));
        assert_eq!(steps.last(), Some(&(Some(3), 1.0)));
        // 0.4 seconds are 36 refreshes.
        assert!(steps[30].1 < 1.0 && steps[37].1 == 1.0);
        let steps = show.run(None, 60);
        assert!(steps.windows(2).all(|w| w[1].1 <= w[0].1));
        assert_eq!(steps.last(), Some(&(None, 0.0)));
    }

    #[test]
    fn one_program_leaves_before_the_next_one_comes() {
        let mut show = show();
        show.run(Some(1), 60);
        let steps = show.run(Some(2), 100);
        let change = steps.iter().position(|(session, _)| *session == Some(2)).expect("the second program is shown");
        assert!(steps[change - 1].1 < 0.01 && steps[change].1 < 0.01, "both are hardly seen when they change places");
        assert_eq!(steps.last(), Some(&(Some(2), 1.0)));
    }

    #[test]
    fn a_program_that_comes_back_turns_around_where_it_is() {
        let mut show = show();
        show.run(Some(1), 60);
        let low = show.run(None, 15).last().expect("a step").1;
        assert!(low > 0.1 && low < 0.9);
        let steps = show.run(Some(1), 60);
        assert!(steps[0].1 > low && steps.iter().all(|(session, _)| *session == Some(1)));
    }

    #[test]
    fn the_last_picture_of_a_closed_program_fades_out() {
        let mut show = show();
        show.run(Some(1), 60);
        show.stage.closed(1, Some(Frame::default()));
        show.run(None, 5);
        assert!(show.stage.kept().is_some() && show.stage.weight() > 0.5);
        show.run(None, 60);
        assert!(show.stage.kept().is_none() && show.stage.session().is_none());
        // Without a picture there is nothing to fade.
        show.run(Some(2), 60);
        show.stage.closed(2, None);
        assert_eq!((show.stage.session(), show.stage.weight()), (None, 0.0));
    }

    #[test]
    fn the_world_darkens_and_a_pause_is_no_jump() {
        let mut stage = Stage::default();
        stage.advance(5_000_000_000, None, 0.35);
        assert!(stage.dim() <= 0.26, "{}", stage.dim());
        for i in 1..30 {
            stage.advance(5_000_000_000 + i * REFRESH, None, 0.35);
        }
        assert_eq!(stage.dim(), 0.35);
    }
}
