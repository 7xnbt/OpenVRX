//! Filtering for poses that arrive already fused: those of the headsets,
//! controllers and trackers of SteamVR drivers.
//!
//! A driver has done its own sensor fusion.  It reports where the device is,
//! for which moment, and how fast it moves and turns (from its gyroscope and
//! accelerometer).  SteamVR passes that on untouched, and so does OpenVRX
//! unless the user turns on [`TrackingConfig::driver_devices`].  Then every
//! pose goes through [`ReportedPoseFilter`]:
//!
//! * the **outlier gate** drops a pose the device can't have reached: it is
//!   compared with the last pose let through, carried forward to the new
//!   pose's moment by its own velocities.  A few dropped poses in a row that
//!   agree with each other are taken after all: the device really is there
//!   (it was moved while it couldn't be seen, or the driver re-centred).
//! * a **Kalman filter** per axis removes position jitter.  Its prediction
//!   from one pose to the next uses the velocity the *driver* measured, so
//!   it doesn't lag behind fast motion the way a filter that has to work out
//!   the velocity from positions does.  How much a driver's velocity can be
//!   trusted is part of the filter's process noise, so a driver whose
//!   velocity doesn't quite match its positions can't pull the estimate
//!   away for long.  A driver that reports no velocity at all (exactly zero)
//!   gives nothing to predict with: then the filter hardly smooths, to
//!   stay without lag, and only the gate acts.  The same happens to a
//!   device whose velocity keeps contradicting its positions so much that
//!   the gate has to start over again and again.
//! * the **1€ smoothing**, when it is on, smooths position and rotation.
//!   Both are carried along by the velocities the driver measured, so they
//!   don't trail behind a move or a turn.
//!
//! The pose keeps the driver's moment, its rotation (unless smoothing is
//! on), its velocities and its tracking result: nothing is predicted here.
//! The runtime predicts every pose to the moment each application asks for,
//! as SteamVR does; the user can add to that with
//! [`TrackingConfig::driver_lookahead_secs`].  The lookahead, IMU fusion,
//! motion model and history of the pipeline are for devices OpenVRX fuses
//! itself, and aren't settings of the user.

use glam::Vec3;
use openvrx_core::device::TrackingQualityInfo;
use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

use crate::one_euro::{OneEuroFilter, OneEuroQuatFilter};
use crate::pipeline::{TrackingConfig, TrackingStats};
use crate::quality::{gate_observation, GateDecision, GateRejection, TrackingQuality};

/// Variance of a velocity a driver measured, (m/s)^2: how far it may be off
/// from what its positions do.  Drivers take velocity from their IMU fused
/// with what they see; 0.1 m/s covers the difference.
const VELOCITY_VARIANCE: f32 = 1e-2;
/// Variance of the velocity of a driver that reports none: anything up to
/// about 5 m/s, a fast swing of the arm.
const UNKNOWN_VELOCITY_VARIANCE: f32 = 25.0;
/// Dropped poses in a row, each agreeing with the one before, after which
/// the device is taken to be where its driver says.
const REACQUIRE: u32 = 3;
/// Starting over this often within [`DISTRUST_WINDOW`] because the
/// positions don't fit the velocity means the velocity can't be used.
const DISTRUST_AFTER: u32 = 3;
const DISTRUST_WINDOW: f64 = 1.0;
/// The smoothing reckons with millimetres, as it does with milliradians: its
/// speed coefficient has to count for the speeds of a hand.
const PER_METRE: f32 = 1000.0;

/// Filters the poses of one device of a driver.  See the module.
#[derive(Debug, Clone)]
pub struct ReportedPoseFilter {
    config: TrackingConfig,
    /// The position estimate.
    position: Vec3,
    /// Its variance, the same on every axis (m^2).
    variance: f32,
    smoothing: OneEuroFilter,
    smoothing_q: OneEuroQuatFilter,
    /// The clock of the smoothing starts here.
    clock: Timestamp,
    /// The last pose let through, as it was published.
    last: Option<Pose>,
    /// The first pose ever let through, for the rate.
    first: Option<Timestamp>,
    /// Poses dropped in a row, and the last of them.
    streak: u32,
    held: Option<Pose>,
    /// Whether the driver's velocity is used to predict.
    velocity_trusted: bool,
    /// Starts over for statistical outliers: how many, since when.
    misfits: (u32, Timestamp),
    quality: TrackingQuality,
    stats: TrackingStats,
}

impl ReportedPoseFilter {
    /// A filter with these settings.  The first pose it gets is let through
    /// as it is.
    pub fn new(config: TrackingConfig) -> Self {
        Self {
            smoothing: OneEuroFilter::new(90.0, config.smoothing.min_cutoff, config.smoothing.beta, 1.0),
            smoothing_q: OneEuroQuatFilter::new(config.smoothing.min_cutoff, config.smoothing.beta),
            config,
            position: Vec3::ZERO,
            variance: 0.0,
            clock: Timestamp::ZERO,
            last: None,
            first: None,
            streak: 0,
            held: None,
            velocity_trusted: true,
            misfits: (0, Timestamp::ZERO),
            quality: TrackingQuality::new(),
            stats: TrackingStats::default(),
        }
    }

    /// The settings in use.
    pub fn config(&self) -> &TrackingConfig {
        &self.config
    }

    /// Use other settings from the next pose on.  The estimate is kept, so
    /// that the device doesn't jump.
    pub fn set_config(&mut self, config: TrackingConfig) {
        if config.smoothing != self.config.smoothing {
            self.smoothing.set_cutoff(config.smoothing.min_cutoff, config.smoothing.beta);
            self.smoothing_q.set_cutoff(config.smoothing.min_cutoff, config.smoothing.beta);
            // Smoothing that starts or ends starts from the next pose.
            if config.smoothing.enabled != self.config.smoothing.enabled {
                self.smoothing.reset();
                self.smoothing_q.reset();
            }
        }
        self.config = config;
    }

    /// Filter one pose a driver reported.  `now` is when it arrived.
    ///
    /// Returns the pose to publish, or `None` when the outlier gate dropped
    /// it: then the device stays where it was, as if the driver had been
    /// quiet for a moment.  A pose the driver itself doesn't call valid is
    /// returned as it is.
    pub fn filter(&mut self, pose: Pose, now: Timestamp) -> Option<Pose> {
        if !pose.result.is_valid() {
            return Some(pose);
        }
        let Some(last) = self.last else { return Some(self.start(pose, now)) };
        let dt = pose.timestamp.diff_secs(last.timestamp) as f32;
        // Away for longer than any pose stays useful: nothing to compare with.
        if !dt.is_finite() || dt > self.config.gate.max_age {
            return Some(self.start(pose, now));
        }
        let dt = dt.max(0.0);

        // Carry the estimate to the new moment with the driver's velocity:
        // the mean of the last one and the new one is exact for an even
        // acceleration.
        let measured = self.velocity_trusted && has_velocity(&pose);
        let velocity = match (measured, has_velocity(&last)) {
            (true, true) => (last.linear_velocity + pose.linear_velocity) * 0.5,
            (true, false) => pose.linear_velocity,
            (false, _) => Vec3::ZERO,
        };
        let predicted = self.position + velocity * dt;
        let velocity_variance = if measured { VELOCITY_VARIANCE } else { UNKNOWN_VELOCITY_VARIANCE };
        let process = self.config.process_spectral_density * dt * dt * dt / 3.0 + velocity_variance * dt * dt;
        let predicted_variance = self.variance + process;
        let innovation_variance = (predicted_variance + self.config.measurement_variance).max(f32::MIN_POSITIVE);
        let innovation = pose.position - predicted;
        let mahalanobis = innovation.abs().max_element() / innovation_variance.sqrt();

        // A driver's pose arrives when it is sent: its age isn't checked.
        let expected = last.predict(dt);
        if let GateDecision::Reject { reason } = gate_observation(&self.config.gate, Some(&expected), &pose, mahalanobis, pose.timestamp) {
            return self.reject(pose, reason, now);
        }
        self.streak = 0;
        self.held = None;

        let gain = predicted_variance / innovation_variance;
        self.position = predicted + innovation * gain;
        self.variance = (1.0 - gain) * predicted_variance;
        let out = self.publish(pose, velocity * dt);
        self.quality.observe(&out, innovation.abs().max_element(), now, dt);
        self.quality.observe_rotation(expected.orientation.angle_between(pose.orientation), dt);
        Some(out)
    }

    /// Start over at this pose.
    fn start(&mut self, pose: Pose, now: Timestamp) -> Pose {
        self.position = pose.position;
        self.variance = self.config.measurement_variance;
        self.smoothing.reset();
        self.smoothing_q.reset();
        self.clock = pose.timestamp;
        self.streak = 0;
        self.held = None;
        self.first.get_or_insert(pose.timestamp);
        let out = self.publish(pose, Vec3::ZERO);
        self.quality.observe(&out, 0.0, now, 1.0 / 90.0);
        out
    }

    /// The pose with the filtered position, smoothed if that is on.  `moved`
    /// is how far the driver says the device went since the last one.
    fn publish(&mut self, pose: Pose, moved: Vec3) -> Pose {
        let mut out = pose;
        out.position = self.position;
        if self.config.smoothing.enabled {
            let t = pose.timestamp.diff_secs(self.clock);
            self.smoothing.carry(moved * PER_METRE);
            out.position = self.smoothing.filter(out.position * PER_METRE, t) / PER_METRE;
            out.orientation = self.smoothing_q.filter(out.orientation, pose.angular_velocity, t);
        }
        self.last = Some(out);
        self.stats.accepted += 1;
        self.stats.published += 1;
        self.stats.residual_m = (pose.position - out.position).length();
        out
    }

    /// The gate dropped a pose.
    fn reject(&mut self, pose: Pose, reason: GateRejection, now: Timestamp) -> Option<Pose> {
        self.stats.rejected += 1;
        self.quality.observe_rejected(&pose);
        // The dropped poses agree with each other: none is a jump from the one
        // before.
        let agrees = self.held.is_some_and(|held| {
            let dt = pose.timestamp.diff_secs(held.timestamp).max(0.0) as f32;
            gate_observation(&self.config.gate, Some(&held.predict(dt)), &pose, 0.0, pose.timestamp) == GateDecision::Accept
        });
        self.streak = if agrees { self.streak + 1 } else { 1 };
        self.held = Some(pose);
        if self.streak >= REACQUIRE {
            tracing::debug!(%reason, "the device is where its driver says after all; its filter starts over there");
            if reason == GateRejection::Statistical {
                self.misfit(pose.timestamp);
            }
            return Some(self.start(pose, now));
        }
        tracing::trace!(%reason, streak = self.streak, "a pose of a driver was dropped");
        None
    }

    /// The positions didn't fit the prediction until the filter had to start
    /// over.  Again and again, and the velocity is to blame.
    fn misfit(&mut self, at: Timestamp) {
        let (count, since) = self.misfits;
        self.misfits = if count == 0 || at.diff_secs(since) > DISTRUST_WINDOW { (1, at) } else { (count + 1, since) };
        if self.velocity_trusted && self.misfits.0 >= DISTRUST_AFTER {
            self.velocity_trusted = false;
            tracing::info!("the velocity a driver reports for a device doesn't match its positions; the filter goes on without it");
        }
    }

    /// Whether the driver's velocity is used to predict; see the module.
    pub fn velocity_trusted(&self) -> bool {
        self.velocity_trusted
    }

    /// Forget everything: the next pose is let through as it is.
    pub fn reset(&mut self) {
        *self = Self::new(self.config.clone());
    }

    /// Counts of what happened.
    pub fn stats(&self) -> TrackingStats {
        self.stats.clone()
    }

    /// Poses let through per second, since the first.
    pub fn rate(&self) -> f32 {
        match (self.first, self.last) {
            (Some(first), Some(last)) => {
                let span = last.timestamp.diff_secs(first) as f32;
                if span > 1e-3 {
                    self.stats.accepted as f32 / span
                } else {
                    0.0
                }
            }
            _ => 0.0,
        }
    }

    /// The quality, as the runtime shows it for every device.
    pub fn quality_info(&self) -> TrackingQualityInfo {
        let snapshot = self.quality.snapshot();
        TrackingQualityInfo {
            position_jitter_mm: snapshot.position_jitter_mm,
            angular_jitter_mrad: snapshot.angular_jitter_mrad,
            latency_ms: snapshot.latency_ms,
            rejection_rate: snapshot.rejection_rate,
            residual_mm: snapshot.residual_m * 1000.0,
            observation_rate_hz: self.rate(),
            confidence: snapshot.confidence,
        }
    }
}

/// Whether a driver measured the velocity.  Drivers that don't leave it at
/// exactly zero; a measured one never is, not even at rest.
fn has_velocity(pose: &Pose) -> bool {
    pose.linear_velocity != Vec3::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kalman::test_rng;
    use glam::Quat;
    use openvrx_core::pose::TrackingResult;

    const MS: u64 = 1_000_000;

    fn on() -> TrackingConfig {
        TrackingConfig { driver_devices: true, ..TrackingConfig::default() }
    }

    /// A pose as a driver reports it at `ms` milliseconds.
    fn reported(ms: u64, position: Vec3, velocity: Vec3) -> Pose {
        Pose {
            position,
            orientation: Quat::from_rotation_y(0.3),
            linear_velocity: velocity,
            angular_velocity: Vec3::new(0.0, 2.0, 0.5),
            timestamp: Timestamp::from_ns(ms * MS),
            result: TrackingResult::Valid,
            confidence: 1.0,
        }
    }

    #[test]
    fn the_first_pose_goes_through_untouched() {
        let mut filter = ReportedPoseFilter::new(on());
        let pose = reported(5, Vec3::new(1.0, 1.5, -0.5), Vec3::new(0.2, 0.0, 0.0));
        assert_eq!(filter.filter(pose, pose.timestamp), Some(pose));
    }

    #[test]
    fn velocities_rotation_and_moment_are_the_drivers() {
        let mut filter = ReportedPoseFilter::new(on());
        let velocity = Vec3::new(1.5, -0.5, 0.25);
        for ms in 0..300 {
            let pose = reported(ms, velocity * (ms as f32 / 1000.0), velocity);
            let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
            assert_eq!(out.linear_velocity, pose.linear_velocity);
            assert_eq!(out.angular_velocity, pose.angular_velocity);
            assert_eq!(out.orientation, pose.orientation);
            assert_eq!((out.timestamp, out.result, out.confidence), (pose.timestamp, pose.result, pose.confidence));
            // No lag: the velocity carries the estimate along exactly.
            assert!(out.position.distance(pose.position) < 1e-5, "{ms} ms: {} m behind", out.position.distance(pose.position));
        }
    }

    #[test]
    fn a_fast_swing_is_followed_without_lag() {
        // Half a metre back and forth twice a second, 1000 poses a second:
        // up to 6 m/s and 80 m/s².
        let mut filter = ReportedPoseFilter::new(on());
        let w = 2.0 * std::f32::consts::PI * 2.0;
        let mut worst = 0.0f32;
        for ms in 0..2000 {
            let t = ms as f32 / 1000.0;
            let truth = Vec3::new(0.5 * (w * t).sin(), 1.0, 0.0);
            let pose = reported(ms, truth, Vec3::new(0.5 * w * (w * t).cos(), 0.0, 0.0));
            let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
            worst = worst.max(out.position.distance(truth));
        }
        assert!(worst < 2e-4, "{} mm behind at worst", worst * 1000.0);
    }

    #[test]
    fn jitter_at_rest_is_reduced() {
        let mut filter = ReportedPoseFilter::new(on());
        let mut rng = test_rng(9);
        let (mut raw, mut filtered) = (0.0f32, 0.0f32);
        for ms in 0..2000 {
            let noise = Vec3::new(rng.next_f32() - 0.5, rng.next_f32() - 0.5, rng.next_f32() - 0.5) * 1e-3;
            // At rest, a driver's velocity is small but not zero.
            let pose = reported(ms, Vec3::new(0.0, 1.0, 0.0) + noise, Vec3::splat(1e-4));
            let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
            if ms > 200 {
                raw += noise.length_squared();
                filtered += (out.position - Vec3::new(0.0, 1.0, 0.0)).length_squared();
            }
        }
        assert!(filtered < raw * 0.25, "jitter only went from {raw} to {filtered}");
    }

    #[test]
    fn a_driver_without_velocity_is_not_held_back() {
        // It reports none: the filter must not make the device trail behind.
        let mut filter = ReportedPoseFilter::new(on());
        for ms in 0..500 {
            let pose = reported(ms, Vec3::new(2.0 * ms as f32 / 1000.0, 1.0, 0.0), Vec3::ZERO);
            let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
            assert_eq!(out.linear_velocity, Vec3::ZERO, "the driver said none");
            assert!(out.position.distance(pose.position) < 2e-4, "{} mm behind", out.position.distance(pose.position) * 1000.0);
        }
    }

    #[test]
    fn a_velocity_that_does_not_match_cannot_pull_far() {
        // It says 1.5 m/s, but the device doesn't move.
        let mut filter = ReportedPoseFilter::new(on());
        let still = Vec3::new(0.0, 1.0, 0.0);
        let mut worst = 0.0f32;
        for ms in 0..1000 {
            let pose = reported(ms, still, Vec3::new(1.5, 0.0, 0.0));
            if let Some(out) = filter.filter(pose, pose.timestamp) {
                worst = worst.max(out.position.distance(still));
                assert_eq!(out.linear_velocity, pose.linear_velocity, "the driver's velocity is still passed on");
            }
        }
        assert!(worst < 0.02, "{} mm away", worst * 1000.0);
        assert!(!filter.velocity_trusted(), "it never fits");
        // From then on the device stays where its driver says.
        let pose = reported(1000, still, Vec3::new(1.5, 0.0, 0.0));
        assert!(filter.filter(pose, pose.timestamp).unwrap().position.distance(still) < 1e-6);
    }

    #[test]
    fn a_velocity_that_fits_stays_trusted() {
        let mut filter = ReportedPoseFilter::new(on());
        let w = 2.0 * std::f32::consts::PI * 3.0;
        for ms in 0..3000 {
            let t = ms as f32 / 1000.0;
            let pose = reported(ms, Vec3::new(0.3 * (w * t).sin(), 1.0, 0.0), Vec3::new(0.3 * w * (w * t).cos(), 0.0, 0.0));
            filter.filter(pose, pose.timestamp).expect("nothing to drop");
        }
        assert!(filter.velocity_trusted());
        assert_eq!(filter.stats().rejected, 0);
    }

    #[test]
    fn a_glitch_is_dropped_and_a_real_move_is_taken() {
        let mut filter = ReportedPoseFilter::new(on());
        let still = Vec3::new(0.0, 1.0, 0.0);
        let rest = Vec3::splat(1e-4);
        for ms in 0..50 {
            filter.filter(reported(ms, still, rest), Timestamp::from_ns(ms * MS)).unwrap();
        }
        // One pose 6 m off: a reflection, say.
        assert_eq!(filter.filter(reported(50, still + Vec3::X * 6.0, rest), Timestamp::from_ns(50 * MS)), None);
        let back = filter.filter(reported(51, still, rest), Timestamp::from_ns(51 * MS)).unwrap();
        assert!(back.position.distance(still) < 1e-3);
        assert_eq!(filter.stats().rejected, 1);

        // Far away for good: taken after a few poses.
        let moved = still + Vec3::new(0.0, 0.0, 5.0);
        let answers: Vec<_> = (52..56).map(|ms| filter.filter(reported(ms, moved, rest), Timestamp::from_ns(ms * MS))).collect();
        assert_eq!(answers[..2], [None, None]);
        assert_eq!(answers[2].unwrap().position, moved);
        assert!(answers[3].unwrap().position.distance(moved) < 1e-4);
    }

    #[test]
    fn the_outlier_threshold_counts() {
        let mut config = on();
        config.gate.max_mahalanobis = 3.0;
        let mut filter = ReportedPoseFilter::new(config);
        let rest = Vec3::splat(1e-4);
        for ms in 0..100 {
            filter.filter(reported(ms, Vec3::Y, rest), Timestamp::from_ns(ms * MS)).unwrap();
        }
        // 2 cm in a millisecond is far beyond three standard deviations of a
        // millimetre of noise, but no jump of the gate's sizes.
        assert_eq!(filter.filter(reported(100, Vec3::Y + Vec3::X * 0.02, rest), Timestamp::from_ns(100 * MS)), None);
        // With the threshold far away it is taken.
        let mut config = on();
        config.gate.max_mahalanobis = 1000.0;
        filter.set_config(config);
        assert!(filter.filter(reported(101, Vec3::Y + Vec3::X * 0.02, rest), Timestamp::from_ns(101 * MS)).is_some());
    }

    #[test]
    fn poses_the_driver_calls_invalid_pass_as_they_are() {
        let mut filter = ReportedPoseFilter::new(on());
        filter.filter(reported(0, Vec3::Y, Vec3::X), Timestamp::ZERO).unwrap();
        let lost = reported(1, Vec3::Y * 40.0, Vec3::ZERO).with_result(TrackingResult::Lost);
        assert_eq!(filter.filter(lost, Timestamp::from_ns(MS)), Some(lost));
    }

    #[test]
    fn after_a_long_gap_it_starts_over() {
        let mut filter = ReportedPoseFilter::new(on());
        filter.filter(reported(0, Vec3::Y, Vec3::splat(1e-4)), Timestamp::ZERO).unwrap();
        // A second later and 3 m away: put down and picked up elsewhere.
        let later = reported(1000, Vec3::new(3.0, 0.0, 0.0), Vec3::splat(1e-4));
        assert_eq!(filter.filter(later, later.timestamp), Some(later));
    }

    #[test]
    fn smoothing_smooths_rotation_too_when_on() {
        let mut config = on();
        config.smoothing.enabled = true;
        let mut filter = ReportedPoseFilter::new(config);
        let mut rng = test_rng(4);
        let mut moved = false;
        for ms in 0..200 {
            let mut pose = reported(ms, Vec3::Y, Vec3::splat(1e-4));
            pose.orientation = Quat::from_rotation_y((rng.next_f32() - 0.5) * 0.02);
            let out = filter.filter(pose, pose.timestamp).unwrap();
            moved |= out.orientation != pose.orientation;
        }
        assert!(moved);
    }

    #[test]
    fn smoothing_does_not_make_the_view_swing_when_a_turn_stops() {
        let mut config = on();
        config.smoothing.enabled = true;
        let mut filter = ReportedPoseFilter::new(config);
        // Half a turn a second for half a second, then rest.
        for ms in 0..1500 {
            let seconds = (ms as f32 / 1000.0).min(0.5);
            let mut pose = reported(ms, Vec3::Y, Vec3::splat(1e-4));
            pose.orientation = Quat::from_rotation_y(seconds * std::f32::consts::PI);
            pose.angular_velocity = Vec3::Y * if ms <= 500 { std::f32::consts::PI } else { 1e-3 };
            let out = filter.filter(pose, pose.timestamp).unwrap();
            let off = out.orientation.angle_between(pose.orientation).to_degrees();
            assert!(off < 0.2, "{ms} ms: {off} degrees off");
        }
    }

    #[test]
    fn smoothing_does_not_make_a_moving_hand_trail() {
        // Half a metre back and forth once a second, up to 3 m/s, with and
        // without a driver that measures the velocity.
        let worst = |rate: u64, measured: bool| {
            let mut config = on();
            config.smoothing.enabled = true;
            let mut filter = ReportedPoseFilter::new(config);
            let w = std::f32::consts::TAU;
            (0..rate * 3)
                .map(|i| {
                    let t = i as f32 / rate as f32;
                    let velocity = if measured { Vec3::X * 0.5 * w * (w * t).cos() } else { Vec3::ZERO };
                    let mut pose = reported(0, Vec3::new(0.5 * (w * t).sin(), 1.0, 0.0), velocity);
                    pose.timestamp = Timestamp::from_ns(i * 1_000_000_000 / rate);
                    filter.filter(pose, pose.timestamp).expect("nothing to drop").position.distance(pose.position)
                })
                .fold(0.0, f32::max)
        };
        for rate in [90, 250, 1000] {
            let (with, without) = (worst(rate, true), worst(rate, false));
            assert!(with < 5e-3, "{rate} Hz: {} mm behind", with * 1000.0);
            // Its speed has to be found out first: some 20 ms behind.
            assert!(without < 0.08, "{rate} Hz, no velocity: {} mm behind", without * 1000.0);
        }
    }

    #[test]
    fn smoothing_steadies_a_hand_at_rest() {
        let moves = |enabled: bool| {
            let mut config = on();
            config.smoothing.enabled = enabled;
            let mut filter = ReportedPoseFilter::new(config);
            let mut rng = test_rng(9);
            let places: Vec<_> = (0..2000)
                .map(|ms| {
                    let noise = Vec3::new(rng.next_f32() - 0.5, rng.next_f32() - 0.5, rng.next_f32() - 0.5) * 1e-3;
                    let pose = reported(ms, Vec3::Y + noise, Vec3::splat(1e-4));
                    filter.filter(pose, pose.timestamp).unwrap().position
                })
                .collect();
            places.windows(2).map(|pair| pair[1].distance(pair[0])).sum::<f32>()
        };
        let (smooth, plain) = (moves(true), moves(false));
        assert!(smooth < plain * 0.2, "{smooth} of {plain}");
    }

    #[test]
    fn the_smoothing_settings_count_for_rotation() {
        // How much the rotation still moves for a jittering one.
        let left = |min_cutoff: f32| {
            let mut filter = ReportedPoseFilter::new(on());
            let mut config = on();
            config.smoothing.enabled = true;
            config.smoothing.min_cutoff = min_cutoff;
            filter.set_config(config);
            let mut rng = test_rng(4);
            let turned: Vec<_> = (0..1000)
                .map(|ms| {
                    let mut pose = reported(ms, Vec3::Y, Vec3::splat(1e-4));
                    pose.angular_velocity = Vec3::splat(1e-6);
                    pose.orientation = Quat::from_rotation_y((rng.next_f32() - 0.5) * 2e-3);
                    filter.filter(pose, pose.timestamp).unwrap().orientation
                })
                .collect();
            turned.windows(2).map(|pair| (pair[1] * pair[0].inverse()).to_scaled_axis().length()).sum::<f32>()
        };
        let (smooth, usual, light) = (left(0.05), left(1.0), left(5.0));
        assert!(smooth < usual * 0.5 && usual < light * 0.5, "{smooth} {usual} {light}");
    }

    #[test]
    fn it_measures_the_rate_and_quality() {
        let mut filter = ReportedPoseFilter::new(on());
        for ms in 0..=2000 {
            let mut pose = reported(ms * 2, Vec3::Y, Vec3::splat(1e-4));
            pose.timestamp = Timestamp::from_ns(ms * 2 * MS);
            // Reported for 4 ms before it arrived.
            filter.filter(pose, Timestamp::from_ns((ms * 2 + 4) * MS)).unwrap();
        }
        let info = filter.quality_info();
        assert!((info.observation_rate_hz - 500.0).abs() < 5.0, "{info:?}");
        assert!((info.latency_ms - 4.0).abs() < 0.5, "{info:?}");
        assert_eq!(filter.stats().accepted, 2001);
    }
}
