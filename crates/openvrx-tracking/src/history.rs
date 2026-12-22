//! Pose history: interpolation and bounded extrapolation.
//!
//! The compositor, the OpenXR/SteamVR layers and the benchmark harness all ask
//! the same question: *what was the pose at time T?*  Answering it from a ring
//! buffer of recent samples is what enables:
//!
//! * motion interpolation for frames that arrive between tracker updates,
//! * asynchronous reprojection from a *specific* older timestamp, and
//! * replayable benchmarks (the simulator feeds history, the harness asserts).

use std::collections::VecDeque;

use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

/// Ring buffer of recent poses.
#[derive(Debug, Clone)]
pub struct PoseHistory {
    samples: VecDeque<(Timestamp, Pose)>,
    capacity: usize,
    /// Maximum extrapolation beyond the newest sample (seconds).
    max_extrapolation: f32,
}

impl PoseHistory {
    /// Create a history holding `capacity` samples.
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity.max(4)),
            capacity: capacity.max(4),
            max_extrapolation: 0.075,
        }
    }

    /// Configure how far beyond the newest sample extrapolation is allowed.
    pub fn set_max_extrapolation(&mut self, secs: f32) {
        self.max_extrapolation = secs.max(0.0);
    }

    /// Maximum extrapolation horizon.
    pub fn max_extrapolation(&self) -> f32 {
        self.max_extrapolation
    }

    /// Record a sample.  Samples older than capacity fall off the back.
    pub fn record(&mut self, timestamp: Timestamp, pose: Pose) {
        if let Some((last_ts, _)) = self.samples.back() {
            // Guard against out-of-order inserts (should not happen; never
            // silently corrupt history if it does).
            if timestamp < *last_ts {
                self.samples.push_back((timestamp, pose));
                return;
            }
        }
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back((timestamp, pose));
    }

    /// Number of samples currently held.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Drop samples older than `max_age` seconds.
    pub fn prune(&mut self, now: Timestamp, max_age_secs: f32) {
        while let Some((ts, _)) = self.samples.front() {
            if now.duration_since(*ts).as_secs_f32() > max_age_secs {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    /// Clear history.
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// Newest recorded timestamp.
    pub fn newest_timestamp(&self) -> Option<Timestamp> {
        self.samples.back().map(|(t, _)| *t)
    }

    /// Oldest recorded timestamp.
    pub fn oldest_timestamp(&self) -> Option<Timestamp> {
        self.samples.front().map(|(t, _)| *t)
    }

    /// Pose at `timestamp`: interpolate between neighbours, or extrapolate
    /// (velocity only) up to [`PoseHistory::max_extrapolation`].
    ///
    /// Returns `None` when the history is empty or the requested time is too
    /// far outside the recorded range to answer honestly.
    pub fn pose_at(&self, timestamp: Timestamp) -> Option<Pose> {
        if self.samples.is_empty() {
            return None;
        }
        // Exact hits fast path.
        if let Some((_, p)) = self.samples.iter().find(|(t, _)| *t == timestamp) {
            return Some(*p);
        }
        let first = *self.samples.front().unwrap();
        let last = *self.samples.back().unwrap();
        if timestamp < first.0 {
            // Extrapolate backwards: not supported; report the oldest pose
            // only when the request is (almost) current.
            if first.0.as_ns().saturating_sub(timestamp.as_ns()) as f32 / 1e9 < 1e-3 {
                return Some(first.1);
            }
            return None;
        }
        if timestamp > last.0 {
            let horizon = (timestamp.as_ns() - last.0.as_ns()) as f32 / 1e9;
            if horizon > self.max_extrapolation {
                return None;
            }
            return Some(last.1.predict(horizon));
        }
        // Binary search for the bracketing pair.
        let mut lo = 0usize;
        let mut hi = self.samples.len() - 1;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if self.samples[mid].0 <= timestamp {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (t0, p0) = self.samples[lo];
        let (t1, p1) = self.samples[hi];
        let span = (t1.as_ns() as f64 - t0.as_ns() as f64).max(1.0);
        let f = ((timestamp.as_ns() as f64 - t0.as_ns() as f64) / span).clamp(0.0, 1.0);
        Some(Pose::interpolate(&p0, &p1, f as f32))
    }

    /// Newest pose.
    pub fn latest(&self) -> Option<Pose> {
        self.samples.back().map(|(_, p)| *p)
    }

    /// Oldest pose.
    pub fn oldest(&self) -> Option<Pose> {
        self.samples.front().map(|(_, p)| *p)
    }

    /// Iterate samples in order (oldest first).
    pub fn iter(&self) -> impl Iterator<Item = (Timestamp, Pose)> + '_ {
        self.samples.iter().map(|(t, p)| (*t, *p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn interpolation_between_samples() {
        let mut h = PoseHistory::new(16);
        let mut a = Pose::identity_valid();
        a.position = Vec3::new(0.0, 0.0, 0.0);
        let mut b = a;
        b.position = Vec3::new(2.0, 0.0, 0.0);
        h.record(Timestamp::from_ns(0), a);
        h.record(Timestamp::from_ns(1_000_000_000), b);
        let mid = h.pose_at(Timestamp::from_ns(500_000_000)).unwrap();
        assert!((mid.position.x - 1.0).abs() < 1e-5);
    }

    #[test]
    fn exact_hit_returns_sample() {
        let mut h = PoseHistory::new(8);
        let p = Pose::identity_valid();
        h.record(Timestamp::from_ns(123), p);
        assert!(h.pose_at(Timestamp::from_ns(123)).is_some());
    }

    #[test]
    fn extrapolation_bounded_by_horizon() {
        let mut h = PoseHistory::new(8);
        h.set_max_extrapolation(0.05);
        let mut p = Pose::identity_valid();
        p.linear_velocity = Vec3::new(1.0, 0.0, 0.0);
        h.record(Timestamp::from_ns(0), p);
        // 20 ms ahead is within the 50 ms horizon.
        let ahead = h.pose_at(Timestamp::from_ns(20_000_000)).unwrap();
        assert!((ahead.position.x - 0.02).abs() < 1e-6);
        // 200 ms ahead must not be answered.
        assert!(h.pose_at(Timestamp::from_ns(200_000_000)).is_none());
    }

    #[test]
    fn history_is_a_fifo() {
        let mut h = PoseHistory::new(4);
        for i in 0..10 {
            h.record(Timestamp::from_ns(i * 10_000_000), Pose::identity_valid());
        }
        assert_eq!(h.len(), 4);
        assert_eq!(h.oldest_timestamp(), Some(Timestamp::from_ns(60_000_000)));
    }

    #[test]
    fn pruning_drops_old_samples() {
        let mut h = PoseHistory::new(8);
        for i in 0..5 {
            h.record(Timestamp::from_ns(i * 100_000_000), Pose::identity_valid());
        }
        h.prune(Timestamp::from_ns(1_000_000_000), 0.2);
        assert!(h.len() <= 3);
    }
}