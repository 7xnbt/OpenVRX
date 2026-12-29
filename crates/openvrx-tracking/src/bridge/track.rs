//! Where a device was a moment ago.
//!
//! Two tracking systems never report for the same moment, and the velocities
//! that come with a pose are as good as its driver.  So the last few tenths of
//! a second of both are kept, and a [`Pair`] is read out of them: between two
//! poses, never beyond the last one.

use std::collections::VecDeque;

use openvrx_core::time::Timestamp;

use super::{Observed, Pair, Rigid};

/// This much is kept, in seconds: enough for the longest delay.
const KEPT: f64 = 0.4;
/// Poses closer together than this say nothing new.
const CLOSEST: f64 = 0.0015;
/// Between two poses further apart than this nobody knows where it was.
const WIDEST: f64 = 0.06;
/// Speeds are taken over this time to each side.
const AROUND: f64 = 0.02;
/// When one of the two is behind the other by more than this, it is gone.
const FURTHEST_APART: f64 = 0.1;
/// The longest delay between the two systems that is believed.
pub(super) const MAX_DELAY: f64 = 0.1;

/// The latest poses of one device.
#[derive(Debug, Clone, Default)]
pub(super) struct Track {
    poses: VecDeque<(Timestamp, Rigid)>,
}

impl Track {
    pub fn see(&mut self, seen: &Observed) {
        if let Some((last, _)) = self.poses.back() {
            let since = seen.at.diff_secs(*last);
            // Drivers guess ahead by a different time with each pose, so one
            // may be for an earlier moment than the last.  Far back is a clock
            // that was set anew.
            if !(-KEPT..=KEPT).contains(&since) {
                self.poses.clear();
            } else if since < CLOSEST {
                return;
            }
        }
        self.poses.push_back((seen.at, seen.place));
        while self.poses.front().is_some_and(|(first, _)| seen.at.diff_secs(*first) > KEPT) {
            self.poses.pop_front();
        }
    }

    fn last(&self) -> Option<Timestamp> {
        self.poses.back().map(|(at, _)| *at)
    }

    /// Where it was at a moment between two poses.
    fn place(&self, at: Timestamp) -> Option<Rigid> {
        let next = self.poses.partition_point(|(seen, _)| seen.diff_secs(at) < 0.0);
        let (after, there) = self.poses.get(next)?;
        let ahead = after.diff_secs(at);
        if ahead <= 0.0 {
            return Some(*there);
        }
        let (before, here) = self.poses.get(next.checked_sub(1)?)?;
        let between = after.diff_secs(*before);
        if between > WIDEST {
            return None;
        }
        let share = 1.0 - ahead / between;
        let rotation = here.rotation.slerp(there.rotation, share).normalize();
        Some(Rigid::new(rotation, here.translation.lerp(there.translation, share)))
    }

    /// The same, and how it moved.
    fn observe(&self, at: Timestamp) -> Option<Observed> {
        let [before, place, after] = [-AROUND, 0.0, AROUND].map(|aside| self.place(later(at, aside)));
        let (before, place, after) = (before?, place?, after?);
        let seconds = 2.0 * AROUND;
        let turned = after.rotation * before.rotation.conjugate();
        // The short way round.
        let turned = if turned.w < 0.0 { -turned } else { turned };
        Some(Observed {
            place,
            velocity: (after.translation - before.translation) / seconds,
            spin: turned.to_scaled_axis() / seconds,
            at,
        })
    }
}

/// A moment `seconds` after another one.
fn later(at: Timestamp, seconds: f64) -> Timestamp {
    Timestamp::from_ns((at.as_ns() as i64 + (seconds * 1e9) as i64).max(0) as u64)
}

/// Both at the latest moment that both tracks reach.  The device's poses are
/// for a moment `delay` seconds later than they say.
pub(super) fn latest(headset: &Track, device: &Track, delay: f64) -> Option<Pair> {
    let (its, theirs) = (headset.last()?, device.last()?);
    // As they came: a long delay is no gap.
    if its.diff_secs(theirs).abs() > FURTHEST_APART {
        return None;
    }
    let theirs = later(theirs, -delay);
    let earlier = if its.diff_secs(theirs) < 0.0 { its } else { theirs };
    let at = later(earlier, -AROUND);
    let (headset, device) = (headset.observe(at)?, device.observe(later(at, delay))?);
    let spin = headset.spin.length().max(device.spin.length());
    let pair = Pair { headset: headset.place, device, delay, spin, at };
    (pair.headset.is_finite() && pair.device.place.is_finite() && spin.is_finite()).then_some(pair)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{DQuat, DVec3};

    fn turning(ms: u64) -> Observed {
        let seconds = ms as f64 / 1000.0;
        Observed {
            place: Rigid::new(DQuat::from_rotation_y(2.0 * seconds), DVec3::X * 0.5 * seconds),
            velocity: DVec3::ZERO,
            spin: DVec3::ZERO,
            at: Timestamp::from_ns(ms * 1_000_000),
        }
    }

    fn track(times: impl Iterator<Item = u64>) -> Track {
        let mut track = Track::default();
        times.for_each(|ms| track.see(&turning(ms)));
        track
    }

    #[test]
    fn a_pair_is_of_one_moment() {
        let (headset, device) = (track((0..=300).step_by(11)), track((0..=290).step_by(4)));
        let pair = latest(&headset, &device, 0.0).unwrap();
        let (angle, distance) = pair.headset.apart(&pair.device.place);
        assert!(angle < 1e-6 && distance < 1e-6, "{angle} {distance}");
        assert!((pair.spin - 2.0).abs() < 1e-3 && (pair.device.velocity.x - 0.5).abs() < 1e-3, "{pair:?}");
    }

    #[test]
    fn a_delay_is_taken_into_account() {
        let (headset, device) = (track((0..=300).step_by(11)), track((0..=300).step_by(4)));
        for delay in [0.03, -0.03] {
            let pair = latest(&headset, &device, delay).unwrap();
            let angle = (pair.headset.rotation.conjugate() * pair.device.place.rotation).to_scaled_axis().y;
            assert!((angle - 2.0 * delay).abs() < 1e-6, "{angle}");
            // And can be taken back.
            assert!(pair.headset.apart(&pair.device_with(0.0)).0 < 1e-6);
        }
    }

    #[test]
    fn the_longest_delay_still_gives_pairs() {
        // Each of them may also be a few poses behind the other.
        for behind in [0, 30, 60] {
            for delay in [MAX_DELAY, -MAX_DELAY] {
                let (whole, other) = (track((0..=400).step_by(5)), track((0..=400 - behind).step_by(5)));
                assert!(latest(&whole, &other, delay).is_some() && latest(&other, &whole, delay).is_some(), "{behind} {delay}");
            }
        }
    }

    #[test]
    fn nothing_is_made_up_where_nothing_was_seen() {
        let whole = track((0..=300).step_by(10));
        assert_eq!(latest(&whole, &Track::default(), 0.0), None);
        assert_eq!(latest(&whole, &track([0, 200, 300].into_iter()), 0.0), None, "a gap");
        assert_eq!(latest(&whole, &track((0..190).step_by(10)), 0.0), None, "it is gone");
        assert_eq!(latest(&whole, &track((3000..3300).step_by(10)), 0.0), None, "another time");
    }
}
