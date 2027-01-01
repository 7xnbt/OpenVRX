//! Measuring the floor with a controller that lies on it, as the headset
//! sees it: see [`openvrx_room_setup::FloorSearch`].

use std::time::Instant;

use glam::{Quat, Vec3};
use openvrx_room_setup::{FloorSearch, FloorStep};

use crate::hands::HandState;

/// The measurement.
pub(super) struct Measuring {
    start: Instant,
    search: FloorSearch,
}

impl Measuring {
    pub(super) fn new(now: Instant) -> Self {
        Self { start: now, search: FloorSearch::new(None) }
    }

    /// `head` is how high the head is, while it is tracked.
    pub(super) fn follow(&mut self, hands: &[HandState], head: Option<f32>, now: Instant) -> FloorStep {
        let measured = |hand: &HandState| hand.measured.map(|at| (hand.device, at.translation(), at.rotation()));
        let controllers: Vec<(u32, Vec3, Quat)> = hands.iter().filter_map(measured).collect();
        self.search.follow(&controllers, head, now.duration_since(self.start).as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use openvrx_ipc::shared::Placement;

    use super::*;

    #[test]
    fn controllers_that_are_not_tracked_do_not_count() {
        let start = Instant::now();
        let hand = |device: u32, y: f32, tracked: bool| {
            let pose = Placement::new(Vec3::new(device as f32, y, 0.0), Quat::IDENTITY);
            HandState { device, pose, measured: tracked.then_some(pose), ..HandState::default() }
        };
        let mut measuring = Measuring::new(start);
        for i in 0..400_u32 {
            // The one that is lost seems to be below the floor.
            let hands = [hand(1, -0.6, false), hand(2, 0.02, true)];
            match measuring.follow(&hands, Some(1.6), start + Duration::from_millis(u64::from(i) * 10)) {
                FloorStep::Waiting(_) => {}
                FloorStep::Found(lying) => {
                    assert!(lying.device == 2 && (lying.place.y - 0.02).abs() < 1e-3, "{lying:?}");
                    return;
                }
                step => panic!("{step:?}"),
            }
        }
        panic!("it was never finished");
    }

    #[test]
    fn a_moment_without_tracking_takes_nothing_back() {
        let start = Instant::now();
        let mut measuring = Measuring::new(start);
        for i in 0..300_u32 {
            // Half a second in which its place is only guessed.
            let pose = Placement::new(Vec3::new(1.0, 0.02, 0.0), Quat::IDENTITY);
            let hand = HandState { device: 1, pose, measured: (!(100..150).contains(&i)).then_some(pose), ..HandState::default() };
            match measuring.follow(&[hand], Some(1.6), start + Duration::from_millis(u64::from(i) * 10)) {
                FloorStep::Waiting(part) => assert!(i < 100 || part > 0.3, "{part} after {i}"),
                step => {
                    assert!(matches!(step, FloorStep::Found(_)), "{step:?}");
                    return;
                }
            }
        }
        panic!("it was never finished");
    }
}
