//! The tracking pipeline: everything upstream of [`openvrx_core::pose::Pose`]
//! publication, wired together.
//!
//! Providers feed it raw observations at their own rate and IMU samples at IMU
//! rate; the runtime ticks it at whatever cadence it needs and reads
//! [`TrackingPipeline::tick`].  All of the "feel" decisions live here:
//!
//! * gate heavily, filter lightly (default smoothing is *off* — jitter that is
//!   not there should not be smoothed away),
//! * orientation prefers the IMU fusion when IMU samples arrive (1 kHz beats
//!   90 Hz optical for rotation), with the optical measurement correcting the
//!   fusion attitude so it cannot drift,
//! * prediction is applied exactly once, at publication time, using the
//!   filtered velocity — never a finite difference of raw positions.

use std::sync::atomic::AtomicU64;

use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;
use crate::fusion::{ImuSample, MadgwickConfig, OrientationFusion};
use crate::history::PoseHistory;
use crate::kalman::{AxisKalman, MotionModel};
use crate::one_euro::{OneEuroFilter, OneEuroQuatFilter};
use crate::prediction::{PosePredictor, PredictionConfig};
use crate::quality::{gate_observation, GateDecision, OutlierGate, TrackingQuality};

/// Minimum raw speed (m/s) for the raw/filtered velocity cross-check to be
/// considered meaningful (below this the raw difference is noise).
const REVERSAL_MIN_SPEED: f32 = 0.05;

/// How aggressively (if at all) the pipeline smooths published poses.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SmoothingConfig {
    /// Enable the 1€ second stage.  Default: off (filtering only).
    #[serde(default)]
    pub enabled: bool,
    /// Cutoff at zero speed, Hz.
    #[serde(default = "default_min_cutoff")]
    pub min_cutoff: f32,
    /// Speed coefficient.
    #[serde(default = "default_beta")]
    pub beta: f32,
}

fn default_min_cutoff() -> f32 {
    1.0
}
fn default_beta() -> f32 {
    0.007
}

impl Default for SmoothingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_cutoff: default_min_cutoff(),
            beta: default_beta(),
        }
    }
}

/// Full pipeline configuration (persisted in `openvrx.toml`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackingConfig {
    /// Motion model used by the per-axis Kalman filters.
    #[serde(default = "default_model")]
    pub motion_model: MotionModel,
    /// Process noise spectral density (acceleration noise, m^2/s^3).
    #[serde(default = "default_process_noise")]
    pub process_spectral_density: f32,
    /// Per-axis measurement variance (m^2).
    #[serde(default = "default_measurement_variance")]
    pub measurement_variance: f32,
    /// Second-stage smoothing.
    #[serde(default)]
    pub smoothing: SmoothingConfig,
    /// Prediction configuration.
    #[serde(default)]
    pub prediction: PredictionConfig,
    /// Outlier gate.
    #[serde(default)]
    pub gate: OutlierGate,
    /// History capacity (samples).
    #[serde(default = "default_history_capacity")]
    pub history_capacity: usize,
    /// Use the IMU fusion filter for orientation when IMU samples arrive.
    #[serde(default = "default_use_imu")]
    pub use_imu_fusion: bool,
    /// Also run the poses of SteamVR drivers' headsets, controllers and
    /// trackers through these filters (see [`crate::reported`]).  Off by
    /// default: they are used exactly as their drivers report them, as in
    /// SteamVR.
    #[serde(default)]
    pub driver_devices: bool,
    /// How much farther ahead than their applications ask the poses of
    /// those devices are predicted, in seconds.  Only counts with
    /// `driver_devices` on.
    #[serde(default)]
    pub driver_lookahead_secs: f32,
}

fn default_model() -> MotionModel {
    MotionModel::ConstantVelocity
}
fn default_process_noise() -> f32 {
    0.05
}
fn default_measurement_variance() -> f32 {
    1e-6
}
fn default_history_capacity() -> usize {
    64
}
fn default_use_imu() -> bool {
    true
}

impl TrackingConfig {
    /// Validate the configuration, explaining what is wrong when it is.
    pub fn validate(&self) -> Result<(), String> {
        if !(1e-9..=1e6).contains(&self.measurement_variance) {
            return Err(format!(
                "measurement variance {} outside 1e-9..1e6",
                self.measurement_variance
            ));
        }
        if !(0.0..=1e6).contains(&self.process_spectral_density) {
            return Err(format!(
                "process spectral density {} outside 0..1e6",
                self.process_spectral_density
            ));
        }
        if !(0.0..=1.0).contains(&self.smoothing.beta) {
            return Err(format!("smoothing beta {} outside 0..1", self.smoothing.beta));
        }
        if self.prediction.lookahead_secs < 0.0 || self.prediction.lookahead_secs > 0.1 {
            return Err(format!(
                "prediction lookahead {} outside 0..0.1 s",
                self.prediction.lookahead_secs
            ));
        }
        if !(0.0..=0.1).contains(&self.driver_lookahead_secs) {
            return Err(format!("extra prediction {} outside 0..0.1 s", self.driver_lookahead_secs));
        }
        if self.prediction.max_linear_speed <= 0.0 || self.prediction.max_angular_speed <= 0.0 {
            return Err("prediction speed limits must be positive".into());
        }
        if self.history_capacity == 0 {
            return Err("history capacity must be at least 1".into());
        }
        Ok(())
    }
}

impl Default for TrackingConfig {
    fn default() -> Self {
        Self {
            motion_model: default_model(),
            process_spectral_density: default_process_noise(),
            measurement_variance: default_measurement_variance(),
            smoothing: SmoothingConfig::default(),
            prediction: PredictionConfig::default(),
            gate: OutlierGate::default(),
            history_capacity: default_history_capacity(),
            use_imu_fusion: default_use_imu(),
            driver_devices: false,
            driver_lookahead_secs: 0.0,
        }
    }
}


/// Statistics for the diagnostics panel and benchmark assertions.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackingStats {
    /// Observations that entered the filter.
    pub accepted: u64,
    /// Observations the gate rejected.
    pub rejected: u64,
    /// Publications produced by [`TrackingPipeline::tick`].
    pub published: u64,
    /// Ticks that had no usable observation (stale/never).
    pub stale_ticks: u64,
    /// IMU samples fused.
    pub imu_samples: u64,
    /// Most recent per-axis residual EWMA (metres).
    pub residual_m: f32,
}

/// The wired pipeline.
#[derive(Debug)]
pub struct TrackingPipeline {
    config: TrackingConfig,
    kf: [AxisKalman; 3],
    imu: Option<OrientationFusion>,
    smoothing: [OneEuroFilter; 3],
    smoothing_q: OneEuroQuatFilter,
    gate: OutlierGate,
    predictor: PosePredictor,
    history: PoseHistory,
    quality: TrackingQuality,
    last_pose: Option<Pose>,
    last_observation: Option<Timestamp>,
    time_origin: Timestamp,
    stats: TrackingStats,
    /// Consecutive rejected observations (reacquisition guard).
    reject_streak: u32,
    /// Last raw (pre-filter) measurement position, time and the velocity
    /// implied by the raw measurements, used for the reversal cross-checks.
    raw_previous: Option<(glam::Vec3, Timestamp)>,
    /// Velocity implied by the last two raw measurements (m/s).
    raw_velocity: glam::Vec3,
    /// Previous raw velocity, for sign-change detection.
    raw_previous_velocity: glam::Vec3,
    /// Timestamp until which prediction is held back because the raw motion
    /// just reversed (the filter cannot know this yet).
    reversal_hold_until: Option<Timestamp>,
    /// True while the raw measurements disagree in direction with the filtered
    /// velocity (an imminent reversal); prediction is held back meanwhile.
    reversal_hold: bool,
    /// Publisher tick counter (atomic so the runtime can read from any thread).
    published_ticks: AtomicU64,
}

impl TrackingPipeline {
    /// Build a pipeline from configuration.
    pub fn new(config: TrackingConfig) -> Self {
        let kf = [
            crate::kalman::axis_filter(config.motion_model, config.process_spectral_density, config.measurement_variance),
            crate::kalman::axis_filter(config.motion_model, config.process_spectral_density, config.measurement_variance),
            crate::kalman::axis_filter(config.motion_model, config.process_spectral_density, config.measurement_variance),
        ];
        let mut smoothing = [
            OneEuroFilter::new(90.0, config.smoothing.min_cutoff, config.smoothing.beta, 1.0),
            OneEuroFilter::new(90.0, config.smoothing.min_cutoff, config.smoothing.beta, 1.0),
            OneEuroFilter::new(90.0, config.smoothing.min_cutoff, config.smoothing.beta, 1.0),
        ];
        if !config.smoothing.enabled {
            for f in &mut smoothing {
                f.set_cutoff(1e9, 0.0); // effectively pass-through
            }
        }
        Self {
            config: config.clone(),
            kf,
            imu: None,
            smoothing,
            smoothing_q: OneEuroQuatFilter::new(config.smoothing.min_cutoff, config.smoothing.beta),
            gate: config.gate,
            predictor: PosePredictor::with_config(config.prediction),
            history: crate::history::PoseHistory::new(config.history_capacity),
            quality: TrackingQuality::new(),
            last_pose: None,
            last_observation: None,
            time_origin: Timestamp::ZERO,
            stats: TrackingStats::default(),
            reject_streak: 0,
            raw_previous: None,
            raw_velocity: glam::Vec3::ZERO,
            raw_previous_velocity: glam::Vec3::ZERO,
            reversal_hold_until: None,
            reversal_hold: false,
            published_ticks: AtomicU64::new(0),
        }
    }

    /// Current configuration (read-only view).
    pub fn config(&self) -> &TrackingConfig {
        &self.config
    }

    /// Live-tune the smoothing stage (UI sliders).
    pub fn set_smoothing(&mut self, config: SmoothingConfig) {
        // Smoothing that starts, starts from the next pose.
        if config.enabled && !self.config.smoothing.enabled {
            for f in &mut self.smoothing {
                f.reset();
            }
            self.smoothing_q.reset();
        }
        self.config.smoothing = config;
        self.smoothing_q.set_cutoff(config.min_cutoff, config.beta);
        for f in &mut self.smoothing {
            if config.enabled {
                f.set_cutoff(config.min_cutoff, config.beta);
            } else {
                f.set_cutoff(1e9, 0.0);
            }
        }
    }

    /// Live-tune prediction (UI sliders).
    pub fn set_prediction(&mut self, config: PredictionConfig) {
        self.config.prediction = config;
        self.predictor.set_config(config);
    }

    /// Apply a new configuration to a running pipeline.
    ///
    /// Smoothing, prediction, IMU fusion and the outlier gate are re-tuned in
    /// place, so a device keeps tracking through the change.  The filter
    /// itself (motion model, noise densities, history size) cannot be changed
    /// without discarding its state; in that case the pipeline is rebuilt and
    /// re-converges from the next observation (a few milliseconds at
    /// lighthouse rates).  Returns `true` when the filter was rebuilt.
    pub fn reconfigure(&mut self, config: TrackingConfig) -> bool {
        let filter_changed = config.motion_model != self.config.motion_model
            || config.process_spectral_density != self.config.process_spectral_density
            || config.measurement_variance != self.config.measurement_variance
            || config.history_capacity != self.config.history_capacity;
        if filter_changed {
            let imu = self.imu.is_some() && config.use_imu_fusion;
            *self = TrackingPipeline::new(config);
            if imu {
                self.set_imu_fusion(true);
            }
            return true;
        }
        self.set_smoothing(config.smoothing);
        self.set_prediction(config.prediction);
        self.gate = config.gate;
        self.config.gate = config.gate;
        if !config.use_imu_fusion {
            self.set_imu_fusion(false);
        }
        self.config.use_imu_fusion = config.use_imu_fusion;
        false
    }

    /// Enable / disable IMU fusion at runtime.
    pub fn set_imu_fusion(&mut self, enabled: bool) {
        if enabled && self.imu.is_none() {
            self.imu = Some(OrientationFusion::with_config(MadgwickConfig::default()));
        } else if !enabled {
            self.imu = None;
        }
    }

    /// Feed one tracking observation (lighthouse fix, inside-out pose, ...).
    ///
    /// Returns the gate decision so callers can log why data was dropped.
    pub fn push_observation(&mut self, mut pose: Pose, now: Timestamp) -> GateDecision {
        if self.last_observation.is_none() {
            self.time_origin = now;
            self.history.clear();
        }
        // Per-axis predict+update; the gate uses the worst Mahalanobis.
        let previous = self.last_pose;
        let dt = match self.last_observation {
            Some(last) => now.duration_since(last).as_secs_f32().max(1e-5),
            None => 1.0 / 90.0,
        };
        let mut worst_mahalanobis = 0.0f32;
        let mut axis_innovations = [0.0f32; 3];
        for axis in 0..3 {
            self.kf[axis].predict(dt);
        }
        // Gate *before* updating the filters with the new sample.
        let decision = gate_observation(&self.gate, previous.as_ref(), &pose, 0.0, now);
        if let GateDecision::Reject { reason } = decision {
            self.reject_streak += 1;
            self.stats.rejected += 1;
            self.quality.observe_rejected(&pose);
            tracing::trace!(reason = %reason, streak = self.reject_streak, "tracking observation rejected");
            return decision;
        }
        let raw_position = pose.position;
        for axis in 0..3 {
            let measured_position = [raw_position.x, raw_position.y, raw_position.z][axis];
            let m = self.kf[axis].update(crate::kalman::Vec([measured_position, 0.0]));
            worst_mahalanobis = worst_mahalanobis.max(m);
            axis_innovations[axis] = self.kf[axis].last_innovation().get(0).abs();
        }
        // Correct the IMU attitude towards the optical measurement (drift
        // control), then adopt the filtered position and velocity.
        if let Some(imu) = self.imu.as_mut() {
            if self.config.use_imu_fusion && pose.orientation != glam::Quat::IDENTITY {
                imu.correct_towards(pose.orientation, 0.02);
            }
        }
        pose.position = glam::Vec3::new(
            self.kf[0].state().get(0),
            self.kf[1].state().get(0),
            self.kf[2].state().get(0),
        );
        pose.linear_velocity = glam::Vec3::new(
            self.kf[0].state().get(1),
            self.kf[1].state().get(1),
            self.kf[2].state().get(1),
        );
        // The Kalman velocity carries the filter's confidence; keep it.
        // --- reversal cross-checks ------------------------------------------
        // The filtered velocity cannot know about a reversal for a couple of
        // observations, but the *raw* measurement difference knows immediately.
        // Two independent detectors run here, whichever fires first:
        //
        // 1. the raw motion reversed direction (sign flip of the raw
        //    velocity), or
        // 2. the raw velocity now disagrees in direction with the filtered
        //    velocity.
        //
        // Either one holds the future lookahead back for a couple of
        // observation periods; the pose stays time-aligned to `now`.
        if let Some((prev_raw, prev_ts)) = self.raw_previous {
            let dt_raw = now.duration_since(prev_ts).as_secs_f32();
            if dt_raw > 1e-6 {
                let raw_velocity = (raw_position - prev_raw) / dt_raw;
                self.raw_previous_velocity = self.raw_velocity;
                self.raw_velocity = raw_velocity;
                let moving = raw_velocity.length() > REVERSAL_MIN_SPEED;
                let sign_flip = moving
                    && self.raw_previous_velocity.length() > REVERSAL_MIN_SPEED
                    && raw_velocity.dot(self.raw_previous_velocity) < 0.0;
                let disagreement = moving && raw_velocity.dot(pose.linear_velocity) < 0.0;
                if sign_flip || disagreement {
                    if self.reversal_hold_until.is_none() {
                        tracing::debug!("reversal detected from raw measurements; holding prediction");
                    }
                    self.reversal_hold_until =
                        Some(Timestamp::from_ns(now.as_ns() + (dt_raw * 1e9 * 3.0) as u64));
                }
            }
        }
        // Keep holding while inside the hold window, and clear it as soon as
        // the raw and filtered motion agree again.
        match self.reversal_hold_until {
            Some(until) if now.as_ns() < until.as_ns() => self.reversal_hold = true,
            _ => {
                if self.reversal_hold && self.raw_velocity.dot(pose.linear_velocity) >= 0.0 {
                    self.reversal_hold = false;
                    self.reversal_hold_until = None;
                }
            }
        }
        self.raw_previous = Some((raw_position, now));
        self.predictor
            .set_lookahead_scale(if self.reversal_hold { 0.0 } else { 1.0 });

        self.last_pose = Some(pose);
        self.last_observation = Some(now);
        self.reject_streak = 0;
        self.stats.accepted += 1;
        let residual = axis_innovations.iter().copied().fold(0.0f32, f32::max);
        self.stats.residual_m = residual;
        self.quality.observe(&pose, residual, now, dt.max(1.0 / 1000.0));
        self.predictor.update(&pose);
        decision
    }

    /// Feed one IMU sample (gyro + accelerometer, device frame).
    ///
    /// A device that publishes IMU samples clearly has an IMU, so the fusion
    /// filter is created lazily on the first sample.  Whether the fused
    /// orientation is *used* for publication is governed by
    /// [`TrackingConfig::use_imu_fusion`].
    pub fn push_imu(&mut self, sample: ImuSample, dt: f32) {
        if self.imu.is_none() {
            self.set_imu_fusion(true);
        }
        if let Some(imu) = self.imu.as_mut() {
            imu.update(&sample, dt);
            self.stats.imu_samples += 1;
        }
    }

    /// Publish the best pose for `now`.
    ///
    /// `None` means the runtime has no *usable* estimate for this device right
    /// now (never aggregated, lost too long).  Callers must treat that as
    /// `TrackingResult::Lost`, not as an invitation to reuse the last pose.
    pub fn tick(&mut self, now: Timestamp) -> Option<Pose> {
        let Some(mut predicted) = self.predictor.predicted_at(now) else {
            self.stats.stale_ticks += 1;
            return None;
        };
        // Orientation: prefer the fused attitude (IMU rate), else measured.
        if self.config.use_imu_fusion {
            if let Some(imu) = self.imu.as_ref() {
                if imu.is_initialized() {
                    predicted.orientation = imu.orientation();
                }
            }
        }
        predicted.confidence = self.quality.confidence();
        if predicted.confidence < 0.5 {
            predicted.result = TrackingResult::Limited;
        }
        // Optional second-stage smoothing (default disabled).
        if self.config.smoothing.enabled {
            let t = now.as_secs_f64() - self.time_origin.as_ns() as f64 / 1e9;
            predicted.position = glam::Vec3::new(
                self.smoothing[0].filter(predicted.position, t).x,
                self.smoothing[1].filter(predicted.position, t).y,
                self.smoothing[2].filter(predicted.position, t).z,
            );
            predicted.orientation = self.smoothing_q.filter(predicted.orientation, predicted.angular_velocity, t);
        }
        self.history.record(now, predicted);
        self.last_pose = Some(predicted);
        self.stats.published += 1;
        self.published_ticks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(predicted)
    }

    /// Last published pose, if any.
    pub fn last_pose(&self) -> Option<Pose> {
        self.last_pose
    }

    /// Observation history (for interpolation/reprojection).
    pub fn history(&self) -> &crate::history::PoseHistory {
        &self.history
    }

    /// Quality metrics.
    pub fn quality(&self) -> &TrackingQuality {
        &self.quality
    }

    /// Quality summary in the runtime's shared vocabulary (IPC, UI).
    pub fn quality_info(&self) -> openvrx_core::device::TrackingQualityInfo {
        let snapshot = self.quality.snapshot();
        openvrx_core::device::TrackingQualityInfo {
            position_jitter_mm: snapshot.position_jitter_mm,
            angular_jitter_mrad: snapshot.angular_jitter_mrad,
            latency_ms: snapshot.latency_ms,
            rejection_rate: snapshot.rejection_rate,
            residual_mm: snapshot.residual_m * 1000.0,
            observation_rate_hz: self.observation_rate(),
            confidence: snapshot.confidence,
        }
    }

    /// Aggregate statistics.
    pub fn stats(&self) -> TrackingStats {
        self.stats.clone()
    }

    /// Timestamp of the last accepted optical observation.
    pub fn last_observation(&self) -> Option<Timestamp> {
        self.last_observation
    }

    /// Observation rate in Hz (accepted samples per second since start).
    pub fn observation_rate(&self) -> f32 {
        match self.last_observation {
            Some(last) => {
                let span = last.duration_since(self.time_origin).as_secs_f32().max(1e-3);
                self.stats.accepted as f32 / span
            }
            None => 0.0,
        }
    }

    /// Number of consecutive rejected observations.
    pub fn reject_streak(&self) -> u32 {
        self.reject_streak
    }

    /// Reset the whole pipeline (device re-acquired, room changed).
    /// True while prediction is held back by the reversal cross-check.
    pub fn reversal_hold(&self) -> bool {
        self.reversal_hold
    }

    pub fn reset(&mut self) {
        self.raw_previous = None;
        self.raw_velocity = glam::Vec3::ZERO;
        self.raw_previous_velocity = glam::Vec3::ZERO;
        self.reversal_hold_until = None;
        self.reversal_hold = false;
        for axis in &mut self.kf {
            axis.reset();
        }
        if let Some(imu) = self.imu.as_mut() {
            imu.reset();
        }
        for f in &mut self.smoothing {
            f.reset();
        }
        self.smoothing_q.reset();
        self.predictor.reset();
        self.history.clear();
        self.quality.reset();
        self.last_pose = None;
        self.last_observation = None;
        self.reject_streak = 0;
        self.stats = TrackingStats::default();
        self.published_ticks.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kalman::test_rng;

    /// Feed `n` observations of a linear trajectory at `rate` Hz with noise.
    fn feed_linear(
        pipeline: &mut TrackingPipeline,
        rate: f32,
        n: usize,
        speed: f32,
        noise: f32,
        rng: &mut crate::kalman::TestRng,
    ) {
        let mut t = 0.0f32;
        for _ in 0..n {
            t += 1.0 / rate;
            let mut pose = Pose::identity_valid();
            pose.timestamp = Timestamp::from_ns((t * 1e9) as u64);
            pose.position = glam::Vec3::new(
                speed * t + (rng.next_f32() - 0.5) * noise,
                0.0,
                0.0,
            );
            pose.linear_velocity = glam::Vec3::new(speed, 0.0, 0.0);
            pipeline.push_observation(pose, pose.timestamp);
        }
    }

    #[test]
    fn pipeline_tracks_linear_motion_with_low_error() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let mut rng = test_rng(2024);
        feed_linear(&mut pipeline, 90.0, 400, 1.0, 2e-3, &mut rng);
        let published = pipeline.tick(Timestamp::from_ns(0)).unwrap();
        // ~4.44 s of motion at 1 m/s with 1 mm uniform noise.
        assert!(published.position.x > 4.4);
        assert!(published.confidence > 0.9, "confidence {}", published.confidence);
        let snap = pipeline.quality().snapshot();
        assert!(snap.position_jitter_mm < 5.0, "jitter {} mm", snap.position_jitter_mm);
    }

    #[test]
    fn reconfigure_retunes_in_place_and_rebuilds_only_for_filter_changes() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let mut rng = test_rng(77);
        feed_linear(&mut pipeline, 90.0, 120, 0.5, 1e-3, &mut rng);
        let accepted = pipeline.stats().accepted;
        assert!(accepted > 0);

        // Smoothing / prediction / gate changes keep the filter state.
        let mut tuned = TrackingConfig::default();
        tuned.smoothing.enabled = true;
        tuned.prediction.lookahead_secs = 0.02;
        tuned.gate.max_position_delta = 2.0;
        assert!(!pipeline.reconfigure(tuned.clone()));
        assert_eq!(pipeline.stats().accepted, accepted, "state must survive a live re-tune");
        assert!(pipeline.config().smoothing.enabled);
        assert_eq!(pipeline.config().prediction.lookahead_secs, 0.02);
        assert_eq!(pipeline.config().gate.max_position_delta, 2.0);

        // A different motion model needs a new filter.
        let mut rebuilt = tuned;
        rebuilt.motion_model = MotionModel::ConstantAcceleration;
        assert!(pipeline.reconfigure(rebuilt));
        assert_eq!(pipeline.stats().accepted, 0);
        assert_eq!(pipeline.config().motion_model, MotionModel::ConstantAcceleration);
    }

    #[test]
    fn stale_pipeline_returns_none_instead_of_fake_pose() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let mut pose = Pose::identity_valid();
        pose.timestamp = Timestamp::from_ns(0);
        pipeline.push_observation(pose, Timestamp::from_ns(0));
        // 1 second later with max_age 0.25 s: no honest answer.
        assert!(pipeline.tick(Timestamp::from_ns(1_000_000_000)).is_none());
        assert_eq!(pipeline.stats().stale_ticks, 1);
    }

    #[test]
    fn giant_jump_is_gated() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let mut rng = test_rng(5);
        feed_linear(&mut pipeline, 90.0, 60, 0.1, 1e-4, &mut rng);
        let mut jump = Pose::identity_valid();
        jump.timestamp = Timestamp::from_ns(700_000_000);
        jump.position = glam::Vec3::new(1000.0, 0.0, 0.0);
        let decision = pipeline.push_observation(jump, jump.timestamp);
        assert!(matches!(decision, GateDecision::Reject { .. }));
        assert!(pipeline.reject_streak() >= 1);
        assert_eq!(pipeline.stats().rejected, 1);
    }

    #[test]
    fn imu_fusion_keeps_orientation_alive_between_optical_updates() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let optical_t0 = Timestamp::from_ns(0);
        let mut optical = Pose::identity_valid();
        optical.timestamp = optical_t0;
        optical.orientation = glam::Quat::from_rotation_y(1.0);
        pipeline.push_observation(optical, optical_t0);
        // IMU samples at 1 kHz, no optical updates.
        let mut ts = 0u64;
        let optically_set = optical.orientation;
        for _ in 0..100 {
            ts += 1_000_000;
            pipeline.push_imu(
                ImuSample {
                    gyro: glam::Vec3::new(0.0, 0.5, 0.0),
                    accel: glam::Vec3::new(0.0, -9.81, 0.0),
                    timestamp: Timestamp::from_ns(ts),
                },
                0.001,
            );
        }
        let published = pipeline.tick(Timestamp::from_ns(100_000_000)).unwrap();
        // The orientation must have moved away from the initial state (the
        // gyro integrated 100 ms of 0.5 rad/s, ~0.05 rad) and stay a unit quat.
        let moved = published.orientation.angle_between(optically_set);
        assert!(moved > 0.005, "fused orientation did not move: {moved}");
        assert!(published.orientation.is_finite());
        assert!(published.orientation.is_normalized());
        assert_eq!(pipeline.stats().imu_samples, 100);
    }

    #[test]
    fn smoothing_follows_a_turn_and_its_settings_count_for_rotation() {
        // How far behind a turn of 1 rad/s the published rotation is.
        let behind = |smoothing: SmoothingConfig, angular_velocity: glam::Vec3| {
            let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
            pipeline.set_smoothing(SmoothingConfig { enabled: true, ..smoothing });
            let mut angle = 0.0;
            for i in 1..=200u64 {
                let now = Timestamp::from_ns(i * 5_000_000);
                let truth = glam::Quat::from_rotation_y(i as f32 * 0.005);
                let mut pose = Pose::identity_valid();
                (pose.timestamp, pose.orientation, pose.angular_velocity) = (now, truth, angular_velocity);
                pipeline.push_observation(pose, now);
                // Prediction runs a little ahead of the turn.
                let unsmoothed = pipeline.predictor.predicted_at(now).unwrap().orientation;
                angle = pipeline.tick(now).unwrap().orientation.angle_between(unsmoothed);
            }
            angle
        };
        let usual = SmoothingConfig { beta: 0.0, ..SmoothingConfig::default() };
        assert!(behind(usual, glam::Vec3::Y) < 0.01, "the measured velocity carries it along");
        let without = behind(usual, glam::Vec3::ZERO);
        let lighter = behind(SmoothingConfig { min_cutoff: 5.0, ..usual }, glam::Vec3::ZERO);
        assert!(lighter < without * 0.5, "{lighter} and {without} rad behind");
    }

    #[test]
    fn default_config_has_smoothing_disabled() {
        assert!(!TrackingConfig::default().smoothing.enabled);
    }

    #[test]
    fn drivers_devices_are_left_alone_unless_asked() {
        assert!(!TrackingConfig::default().driver_devices);
        // A file from before the switch existed reads as off.
        let old: TrackingConfig = serde_json::from_str(r#"{"motion_model":"constant_velocity"}"#).unwrap();
        assert!(!old.driver_devices);
        let on: TrackingConfig = serde_json::from_str(r#"{"driver_devices":true}"#).unwrap();
        assert!(on.driver_devices);
    }

    #[test]
    fn reset_clears_all_state() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let mut rng = test_rng(11);
        feed_linear(&mut pipeline, 90.0, 100, 1.0, 1e-3, &mut rng);
        pipeline.tick(Timestamp::from_ns(1_500_000_000));
        pipeline.reset();
        assert!(pipeline.last_pose().is_none());
        assert_eq!(pipeline.stats().accepted, 0);
        assert!(pipeline.tick(Timestamp::from_ns(2_000_000_000)).is_none());
    }

    #[test]
    fn history_records_published_poses() {
        let mut pipeline = TrackingPipeline::new(TrackingConfig::default());
        let mut rng = test_rng(3);
        feed_linear(&mut pipeline, 90.0, 100, 0.5, 1e-4, &mut rng);
        for i in 0..10 {
            pipeline.tick(Timestamp::from_ns(i * 11_000_000));
        }
        assert!(pipeline.history().len() >= 5);
    }
}