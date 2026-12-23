//! Where the head was a moment ago.
//!
//! A picture shows the room from where the head was when it was taken, some
//! hundredths of a second before it arrives.  The poses that the headset's
//! driver reported around that time say it exactly: up to a thousand a second,
//! measured rather than predicted.

use std::collections::VecDeque;

use crate::pose::Pose;

/// So long are poses kept.  Pictures arrive far sooner.
const KEPT_NS: u64 = 500_000_000;
/// Never more than so many, whatever the driver sends.
const MOST: usize = 2048;
/// So far after the newest pose its velocity still tells where the head is.
const AHEAD_NS: u64 = 50_000_000;
/// Between two poses further apart than this nothing is known.
const GAP_NS: u64 = 100_000_000;

/// The head's poses of the last half second, oldest first.
#[derive(Default)]
pub(super) struct HeadPath(VecDeque<(u64, Pose)>);

impl HeadPath {
    /// The head was there at `at_ns` on the shared clock.
    pub fn record(&mut self, at_ns: u64, pose: Pose) {
        // What is said later about the same moment is better known.
        while self.0.back().is_some_and(|(last, _)| *last >= at_ns) {
            self.0.pop_back();
        }
        while self.0.len() >= MOST || self.0.front().is_some_and(|(first, _)| at_ns - first > KEPT_NS) {
            self.0.pop_front();
        }
        self.0.push_back((at_ns, pose));
    }

    /// Where the head was at `at_ns`.  `None` when the poses don't go back
    /// that far, or stopped before.
    pub fn at(&self, at_ns: u64) -> Option<Pose> {
        let after = self.0.partition_point(|(at, _)| *at < at_ns);
        let Some((end_ns, end)) = self.0.get(after) else {
            let (last_ns, last) = self.0.back()?;
            let ahead = at_ns - last_ns;
            return (ahead <= AHEAD_NS).then(|| last.predict(ahead as f32 / 1e9));
        };
        if *end_ns == at_ns {
            return Some(*end);
        }
        let (start_ns, start) = self.0.get(after.checked_sub(1)?)?;
        let gap = end_ns - start_ns;
        (gap <= GAP_NS).then(|| Pose::interpolate(start, end, ((at_ns - start_ns) as f64 / gap as f64) as f32))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::*;

    const MS: u64 = 1_000_000;

    fn facing(yaw: f32) -> Pose {
        Pose { position: Vec3::new(yaw, 0.0, 0.0), orientation: Quat::from_rotation_y(yaw), angular_velocity: Vec3::Y, ..Pose::identity_valid() }
    }

    fn yaw(pose: Option<Pose>) -> f32 {
        pose.expect("it is known").orientation.to_scaled_axis().y
    }

    #[test]
    fn the_head_is_known_between_poses_and_a_little_after_the_last() {
        let mut path = HeadPath::default();
        for step in 0..10 {
            path.record((100 + step * 10) * MS, facing(step as f32 * 0.01));
        }
        assert!((yaw(path.at(125 * MS)) - 0.025).abs() < 1e-5);
        assert!((path.at(125 * MS).unwrap().position.x - 0.025).abs() < 1e-5);
        assert!((yaw(path.at(150 * MS)) - 0.05).abs() < 1e-5);
        assert!((yaw(path.at(210 * MS)) - 0.11).abs() < 1e-5, "by the velocity");
        assert!(path.at(99 * MS).is_none(), "before what is known");
        assert!(path.at(300 * MS).is_none(), "long after it");
        path.record(400 * MS, facing(0.5));
        assert!(path.at(300 * MS).is_none(), "in a gap");
    }

    #[test]
    fn old_poses_go_and_corrected_ones_count() {
        let mut path = HeadPath::default();
        for step in 0..5000u64 {
            path.record(step * MS, facing(0.0));
        }
        assert!(path.0.len() <= 502 && path.at(4000 * MS).is_none() && path.at(4600 * MS).is_some());
        // The driver takes back what it said about the last moments.
        path.record(4990 * MS, facing(0.3));
        assert!((yaw(path.at(4990 * MS)) - 0.3).abs() < 1e-5);
        for step in 0..5000u64 {
            path.record(6000 * MS + step, facing(0.0));
        }
        assert_eq!(path.0.len(), MOST);
    }
}
