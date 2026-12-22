//! Pose prediction.
//!
//! Prediction exists to cancel *rendering* latency: a frame rendered now will
//! be presented one frame from now, so the pose it shows must be the pose the
//! head will have then, not the pose it had when the tracker last reported.
//! Valve calls this "prediction", the OpenXR spec calls it a forward transform;
//! either way the rule is the same: **predict forward by the time the photons
//! will leave the panel, no more, no less.**
//!
//! The two failure modes to avoid are over-prediction (visible overshoot when
//! the head reverses direction) and under-prediction (judder / rubber-banding).
//! [`PosePredictor`] therefore:
//!
//! * uses the *filtered* velocity (Kalman state) rather than a finite
//!   difference of noisy positions, which alone removes most overshoot;
//! * applies a static deadband: below a few cm/s the "velocity" is filter
//!   noise, and extrapolating it would add visible jitter to a still pose;
//! * scales the lookahead down when the motion direction just reversed, which
//!   is when the stale velocity is at its most wrong;
//! * clamps velocity to plausible hardware limits, so a glitchy sample cannot
//!   be flung into orbit.

use std::sync::atomic::{AtomicU64, Ordering};

use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

/// Prediction configuration.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PredictionConfig {
    /// How far ahead to predict, in seconds (0 = disabled).
    ///
    /// Defaults to a bit over half a 90 Hz frame: the tracking update for the
    /// upcoming frame has not happened yet, but half a frame of prediction is
    /// the point where latency and overshoot cancel out.
    #[serde(default = "default_lookahead")]
    pub lookahead_secs: f32,
    /// Maximum linear speed (m/s) the predictor will extrapolate.
    #[serde(default = "default_max_linear_speed")]
    pub max_linear_speed: f32,
    /// Maximum angular speed (rad/s) the predictor will extrapolate.
    #[serde(default = "default_max_angular_speed")]
    pub max_angular_speed: f32,
    /// Maximum linear acceleration (m/s^2) assumed when clamping.
    #[serde(default = "default_max_linear_accel")]
    pub max_linear_accel: f32,
    /// Ignore measurements older than this before falling back to pure
    /// prediction (seconds).  After that the pose is marked lost.
    #[serde(default = "default_max_age")]
    pub max_age: f32,
    /// Speed below which the pose is treated as static for prediction purposes
    /// (m/s).  The transition ramps in over `[min, 2*min]`.
    #[serde(default = "default_min_motion_speed")]
    pub min_motion_speed: f32,
    /// Same deadband for angular velocity (rad/s).
    #[serde(default = "default_min_angular_speed")]
    pub min_angular_speed: f32,
}

fn default_lookahead() -> f32 {
    1.0 / 180.0
}
fn default_max_linear_speed() -> f32 {
    12.0
}
fn default_max_angular_speed() -> f32 {
    30.0
}
fn default_max_linear_accel() -> f32 {
    150.0
}
fn default_max_age() -> f32 {
    0.25
}
fn default_min_motion_speed() -> f32 {
    0.03
}
fn default_min_angular_speed() -> f32 {
    0.05
}

impl Default for PredictionConfig {
    fn default() -> Self {
        Self {
            lookahead_secs: default_lookahead(),
            max_linear_speed: default_max_linear_speed(),
            max_angular_speed: default_max_angular_speed(),
            max_linear_accel: default_max_linear_accel(),
            max_age: default_max_age(),
            min_motion_speed: default_min_motion_speed(),
            min_angular_speed: default_min_angular_speed(),
        }
    }
}

/// One internal prediction sample.
#[derive(Debug, Clone, Copy)]
struct PredictionSample {
    timestamp: Timestamp,
    pose: Pose,
}

/// Timestamps/velocities of the last two observations, used for the
/// acceleration limiter.
#[derive(Debug, Clone, Copy)]
struct MotionHistory {
    prev_timestamp: Timestamp,
    prev_velocity: glam::Vec3,
    last_timestamp: Timestamp,
}

/// Velocity aware pose predictor with hardware-plausible clamping.
#[derive(Debug)]
pub struct PosePredictor {
    config: PredictionConfig,
    last: Option<PredictionSample>,
    /// Velocity of the previous observation, for reversal detection.
    previous_velocity: glam::Vec3,
    /// Timestamps of the last two observations, for the acceleration limiter.
    motion: Option<MotionHistory>,
    /// Number of predictions produced (diagnostics).
    predictions: AtomicU64,
    /// External multiplier on the lookahead (0..1) used to hold prediction
    /// back when an upstream cross-check detects an imminent reversal.
    lookahead_scale: std::sync::atomic::AtomicU32,
}

impl Default for PosePredictor {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for PosePredictor {
    fn clone(&self) -> Self {
        Self {
            config: self.config,
            last: self.last,
            previous_velocity: self.previous_velocity,
            motion: self.motion,
            predictions: AtomicU64::new(self.predictions.load(Ordering::Relaxed)),
            lookahead_scale: std::sync::atomic::AtomicU32::new(
                self.lookahead_scale.load(Ordering::Relaxed),
            ),
        }
    }
}

impl PosePredictor {
    /// Create a predictor with default tuning.
    pub fn new() -> Self {
        Self::with_config(PredictionConfig::default())
    }

    /// Create a predictor with custom tuning.
    pub fn with_config(config: PredictionConfig) -> Self {
        Self {
            config,
            last: None,
            previous_velocity: glam::Vec3::ZERO,
            motion: None,
            predictions: AtomicU64::new(0),
            lookahead_scale: std::sync::atomic::AtomicU32::new(1.0f32.to_bits()),
        }
    }

    /// Current configuration.
    pub fn config(&self) -> &PredictionConfig {
        &self.config
    }

    /// Update tuning (UI sliders live-tune this).
    pub fn set_config(&mut self, config: PredictionConfig) {
        self.config = config;
    }

    /// Feed an observation (post-filter pose with velocities).
    pub fn update(&mut self, pose: &Pose) {
        let velocity = pose.linear_velocity;
        if let Some(last) = self.last {
            self.motion = Some(MotionHistory {
                prev_timestamp: last.timestamp,
                prev_velocity: last.pose.linear_velocity,
                last_timestamp: pose.timestamp,
            });
        }
        self.previous_velocity = if let Some(prev) = self.last {
            prev.pose.linear_velocity
        } else {
            velocity
        };
        self.last = Some(PredictionSample {
            timestamp: pose.timestamp,
            pose: *pose,
        });
    }

    /// Reset the predictor (drop the sample).
    pub fn reset(&mut self) {
        self.last = None;
        self.previous_velocity = glam::Vec3::ZERO;
        self.motion = None;
        self.predictions.store(0, Ordering::Relaxed);
        self.lookahead_scale.store(1.0f32.to_bits(), Ordering::Relaxed);
    }

    /// Number of predictions produced.
    pub fn predictions(&self) -> u64 {
        self.predictions.load(Ordering::Relaxed)
    }

    /// Scale the configured lookahead (0..1) from the outside.
    ///
    /// The tracking pipeline uses this to hold prediction back the moment a
    /// raw measurement cross-check says the motion just reversed, which is one
    /// observation *earlier* than the smoothed velocity can know about it.
    pub fn set_lookahead_scale(&self, scale: f32) {
        self.lookahead_scale
            .store(scale.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Current lookahead scale.
    pub fn lookahead_scale(&self) -> f32 {
        f32::from_bits(self.lookahead_scale.load(Ordering::Relaxed))
    }

    /// The pose predicted to be valid at `now`.
    ///
    /// Returns `None` when there is no usable sample (predictor never fed, or
    /// the last observation is older than `max_age`).
    pub fn predicted_at(&self, now: Timestamp) -> Option<Pose> {
        let sample = self.last?;
        let age = now.duration_since(sample.timestamp).as_secs_f32();
        if age > self.config.max_age {
            return None;
        }
        let mut pose = sample.pose;
        if self.config.lookahead_secs <= 0.0 {
            return Some(pose);
        }
        let dt = age + self.config.lookahead_secs * self.lookahead_scale();
        if dt <= 0.0 {
            return Some(pose);
        }
        let _ = dt;

        // --- static deadband -------------------------------------------------
        // Below the deadband the filtered "velocity" is noise, not motion;
        // extrapolating it would inject jitter into a pose that should be
        // still.  The gate ramps in over `[deadband, 2*deadband]` so the
        // transition has no discontinuity.
        let mut v = pose.linear_velocity;
        let speed = v.length();
        let deadband = self.config.min_motion_speed;
        let motion_gate = ((speed - deadband) / deadband).clamp(0.0, 1.0);
        v *= motion_gate;

        // --- reversal / braking ---------------------------------------------
        // When the measured velocity flipped sign the body is mid-brake: the
        // most recent sample is already wrong about which way it is going.
        // Scale the lookahead down with the angle between the new and the
        // previous velocity, and never extrapolate past the moment the motion
        // would have come to a stop at the acceleration limit.
        let mut lookahead = self.config.lookahead_secs * self.lookahead_scale();
        if v.length_squared() > 1e-12 && self.previous_velocity.length_squared() > 1e-12 {
            let cos_angle = v.normalize().dot(self.previous_velocity.normalize());
            if cos_angle < 0.0 {
                // Reversed: ease the prediction out until fresh data arrives,
                // and never look further ahead than the time the motion would
                // need to stop at the acceleration limit.
                lookahead *= (1.0 + cos_angle).clamp(0.0, 1.0);
                if self.config.max_linear_accel > 0.0 {
                    lookahead = lookahead.min(v.length() / self.config.max_linear_accel);
                }
            }
        }
        // The pose is always time-aligned to `now` via `age`; only the future
        // lookahead is suppressed above, so a reversal never becomes lag.
        let dt_eff = age + lookahead;

        // --- acceleration limiter ------------------------------------------
        // The velocity difference between the two most recent observations
        // implies an acceleration; hardware cannot exceed a finite value, so a
        // sample that implies more is a glitch.  Clamping the implied velocity
        // here is what keeps a mid-brake (reversal) sample from being flung
        // into the future.
        if let Some(motion) = self.motion {
            let dt_obs = motion
                .last_timestamp
                .duration_since(motion.prev_timestamp)
                .as_secs_f32();
            if dt_obs > 1e-6 {
                let dv = v - motion.prev_velocity;
                let max_dv = self.config.max_linear_accel * dt_obs;
                if dv.length() > max_dv && dv.length() > 1e-9 {
                    let limited = motion.prev_velocity + dv.normalize() * max_dv;
                    tracing::trace!(
                        implied_accel = dv.length() / dt_obs,
                        max = self.config.max_linear_accel,
                        "velocity clamped by acceleration limiter"
                    );
                    v = limited;
                }
            }
        }

        // --- clamping to plausible motion ---------------------------------
        let max_speed = self.config.max_linear_speed;
        let max_angular = self.config.max_angular_speed;
        let max_accel = self.config.max_linear_accel;
        let clamped_linear = if speed > max_speed {
            v.normalize() * max_speed
        } else {
            v
        };
        // NOTE: a linear (constant-velocity) extrapolation is *not* bounded by
        // an acceleration limit: `0.5*a*dt^2` grows with dt and would clip
        // perfectly legitimate motion.  Implausible velocity *changes* are
        // already handled by the acceleration limiter above; `max_accel` is
        // only used there.
        let _ = max_accel;
        pose.linear_velocity = clamped_linear;
        pose.angular_velocity = if pose.angular_velocity.length() > max_angular {
            pose.angular_velocity.normalize() * max_angular
        } else {
            pose.angular_velocity
        };
        let predicted = pose.predict(dt_eff);
        self.predictions.fetch_add(1, Ordering::Relaxed);
        Some(predicted)
    }

    /// Convenience: how far ahead the predictor will currently project.
    pub fn effective_lookahead(&self) -> f32 {
        self.config.lookahead_secs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::time::Timestamp;
    use glam::{Quat, Vec3};

    fn moving_pose(start: Timestamp, speed: f32) -> Pose {
        let mut pose = Pose::identity_valid();
        pose.timestamp = start;
        pose.position = Vec3::new(speed * start.as_secs_f64() as f32, 0.0, 0.0);
        pose.linear_velocity = Vec3::new(speed, 0.0, 0.0);
        pose.orientation = Quat::IDENTITY;
        pose
    }

    #[test]
    fn constant_velocity_prediction_is_linear() {
        let mut p = PosePredictor::new();
        p.update(&moving_pose(Timestamp::from_ns(0), 1.0)); // 1 m/s along +X
        let predicted = p.predicted_at(Timestamp::from_ns(100_000_000)).unwrap();
        // 100 ms of age + 5.56 ms lookahead.
        assert!((predicted.position.x - 0.10555).abs() < 1e-3);
        assert!(predicted.timestamp.as_ns() > 0);
    }

    #[test]
    fn reversal_scales_down_prediction() {
        let mut p = PosePredictor::with_config(PredictionConfig::default());
        let t0 = Timestamp::from_ns(0);
        p.update(&moving_pose(t0, 1.0));
        let mut back = moving_pose(t0, -1.0);
        back.position = Vec3::new(0.0, 0.0, 0.0);
        p.update(&back);
        // Now predict: fresh data reversed direction, so no overshoot.
        let predicted = p.predicted_at(t0).unwrap();
        assert!(predicted.position.x <= 0.0 + 1e-6);
    }

    #[test]
    fn stale_samples_are_not_predicted() {
        let mut p = PosePredictor::with_config(PredictionConfig {
            max_age: 0.05,
            ..Default::default()
        });
        p.update(&moving_pose(Timestamp::from_ns(0), 1.0));
        assert!(p.predicted_at(Timestamp::from_ns(10_000_000)).is_some());
        assert!(p.predicted_at(Timestamp::from_ns(500_000_000)).is_none());
    }

    #[test]
    fn absurd_velocity_is_clamped() {
        let mut p = PosePredictor::with_config(PredictionConfig::default());
        let mut pose = moving_pose(Timestamp::from_ns(0), 1000.0); // 1 km/s: a glitch
        pose.linear_velocity = Vec3::new(1000.0, 0.0, 0.0);
        p.update(&pose);
        let predicted = p.predicted_at(Timestamp::from_ns(16_000_000)).unwrap();
        // Clamped to max_linear_speed (12 m/s) at most.
        assert!(predicted.linear_velocity.x <= 12.0 + 1e-3);
        assert!(predicted.position.x < 0.5);
    }

    #[test]
    fn disabled_prediction_returns_sample() {
        let mut p = PosePredictor::with_config(PredictionConfig {
            lookahead_secs: 0.0,
            ..Default::default()
        });
        let pose = moving_pose(Timestamp::from_ns(0), 2.0);
        p.update(&pose);
        let out = p.predicted_at(Timestamp::from_ns(16_000_000)).unwrap();
        assert_eq!(out.position, pose.position);
    }

    #[test]
    fn angular_velocity_is_clamped() {
        let mut p = PosePredictor::with_config(PredictionConfig::default());
        let mut pose = moving_pose(Timestamp::from_ns(0), 0.0);
        pose.angular_velocity = Vec3::new(0.0, 0.0, 500.0); // rad/s, absurd
        p.update(&pose);
        let predicted = p.predicted_at(Timestamp::from_ns(16_000_000)).unwrap();
        assert!(predicted.angular_velocity.length() <= 30.0 + 1e-3);
    }

    #[test]
    fn static_deadband_keeps_still_poses_still() {
        let mut p = PosePredictor::with_config(PredictionConfig::default());
        let mut pose = moving_pose(Timestamp::from_ns(0), 0.0);
        // A noisy filter dribbling out 5 mm/s of "velocity".
        pose.linear_velocity = Vec3::new(0.005, 0.0, 0.0);
        pose.position = Vec3::ZERO;
        p.update(&pose);
        let predicted = p.predicted_at(Timestamp::from_ns(32_000_000)).unwrap();
        // 32 ms of age plus lookahead must not move the pose at all.
        assert!(predicted.position.x.abs() < 1e-6, "deadband leak: {}", predicted.position.x);
    }

    #[test]
    fn deadband_does_not_block_real_motion() {
        let mut p = PosePredictor::with_config(PredictionConfig::default());
        let pose = moving_pose(Timestamp::from_ns(0), 0.5);
        p.update(&pose);
        let predicted = p.predicted_at(Timestamp::from_ns(16_000_000)).unwrap();
        assert!(predicted.position.x > 0.0);
    }
}