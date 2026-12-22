//! Tracking quality estimation and outlier rejection.
//!
//! Quality is not decoration: the runtime reduces smoothing only when the
//! measurements are clean, switches to IMU-only prediction when they are not,
//! and reports confidence to applications so they can degrade gracefully
//! (SteamVR does the same via `TrackedDevicePose.eTrackingResult`).
//!
//! The numbers here (jitter in millimetres, latency in milliseconds) are the
//! ones shown in the diagnostics panel and asserted by the benchmarks in
//! [`crate::bench`].

use openvrx_core::math::exponential_smoothing_alpha;
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;

/// EWMA smoothing for the quality statistics (time constant ~1 s at 90 Hz).
const QUALITY_TIME_CONSTANT: f32 = 1.0;

/// Rolling estimate of how good tracking currently is.
#[derive(Debug, Clone)]
pub struct TrackingQuality {
    /// EWMA of |innovation| in metres.
    residual_m: f32,
    /// EWMA stddev of the position high-pass (jitter) in millimetres.
    position_jitter_mm: f32,
    /// EWMA stddev of the rotation high-pass in milliradians.
    angular_jitter_mrad: f32,
    /// EWMA of observation age in milliseconds.
    latency_ms: f32,
    /// Number of rejected outliers.
    rejected_samples: u64,
    /// Number of accepted samples.
    accepted_samples: u64,
    /// Rejection rate over a recent window (0..1).
    rejection_rate: f32,
    last_sample_ts: Option<Timestamp>,
}

impl Default for TrackingQuality {
    fn default() -> Self {
        Self::new()
    }
}

impl TrackingQuality {
    /// Create a fresh quality tracker.
    pub fn new() -> Self {
        Self {
            residual_m: 0.0,
            position_jitter_mm: 0.0,
            angular_jitter_mrad: 0.0,
            latency_ms: 0.0,
            rejected_samples: 0,
            accepted_samples: 0,
            rejection_rate: 0.0,
            last_sample_ts: None,
        }
    }

    /// Record an accepted observation together with its innovation norm.
    pub fn observe(&mut self, pose: &Pose, residual_m: f32, now: Timestamp, dt_secs: f32) {
        let alpha = exponential_smoothing_alpha(QUALITY_TIME_CONSTANT, dt_secs.max(1.0 / 240.0));
        self.residual_m = lerp(self.residual_m, residual_m, alpha);
        // The instantaneous residual is a usable jitter proxy while static;
        // the benchmark module measures true jitter independently.
        let jitter_mm = residual_m * 1000.0;
        self.position_jitter_mm = lerp(self.position_jitter_mm, jitter_mm, alpha * 0.3);
        let age_ms = now.duration_since(pose.timestamp).as_secs_f32() * 1000.0;
        self.latency_ms = lerp(self.latency_ms, age_ms, alpha);
        self.accepted_samples = self.accepted_samples.saturating_add(1);
        self.update_rejection_rate();
        self.last_sample_ts = Some(now);
    }

    /// Record a rejected sample.
    pub fn observe_rejected(&mut self, _pose: &Pose) {
        self.rejected_samples = self.rejected_samples.saturating_add(1);
        self.update_rejection_rate();
    }

    /// Record a rotation residual (used when the observation includes orientation).
    pub fn observe_rotation(&mut self, residual_rad: f32, dt_secs: f32) {
        let alpha = exponential_smoothing_alpha(QUALITY_TIME_CONSTANT, dt_secs.max(1.0 / 240.0));
        let mrad = residual_rad * 1000.0;
        self.angular_jitter_mrad = lerp(self.angular_jitter_mrad, mrad, alpha * 0.3);
    }

    fn update_rejection_rate(&mut self) {
        let total = self.accepted_samples + self.rejected_samples;
        if total > 30 {
            self.rejection_rate = self.rejected_samples as f32 / total as f32;
        }
    }

    /// Confidence in the current estimate (0..1), used for smoothing the
    /// fallback between estimate sources and shown in the UI.
    ///
    /// The mapping is intentionally monotone but forgiving: 1 mm jitter is
    /// already an *excellent* lighthouse result and should read ~0.9.
    pub fn confidence(&self) -> f32 {
        let jitter_penalty = (self.position_jitter_mm / 10.0).clamp(0.0, 1.0);
        let latency_penalty = (self.latency_ms / 60.0).clamp(0.0, 1.0);
        let rejection_penalty = (self.rejection_rate * 2.0).clamp(0.0, 1.0);
        (1.0 - 0.45 * jitter_penalty - 0.30 * latency_penalty - 0.25 * rejection_penalty).clamp(0.0, 1.0)
    }

    /// True when quality has degraded enough to warn the user (yellow light).
    pub fn should_warn(&self) -> bool {
        self.confidence() < 0.65
    }

    /// Current residual EWMA (metres).
    pub fn residual_m(&self) -> f32 {
        self.residual_m
    }

    /// Current jitter estimate in millimetres.
    pub fn position_jitter_mm(&self) -> f32 {
        self.position_jitter_mm
    }

    /// Current jitter estimate in milliradians.
    pub fn angular_jitter_mrad(&self) -> f32 {
        self.angular_jitter_mrad
    }

    /// Current latency estimate in milliseconds.
    pub fn latency_ms(&self) -> f32 {
        self.latency_ms
    }

    /// Snapshot for diagnostics and IPC.
    pub fn snapshot(&self) -> QualitySnapshot {
        QualitySnapshot {
            residual_m: self.residual_m,
            position_jitter_mm: self.position_jitter_mm,
            angular_jitter_mrad: self.angular_jitter_mrad,
            latency_ms: self.latency_ms,
            rejection_rate: self.rejection_rate,
            accepted_samples: self.accepted_samples,
            rejected_samples: self.rejected_samples,
            confidence: self.confidence(),
        }
    }

    /// Reset all statistics.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// Serializable quality snapshot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QualitySnapshot {
    pub residual_m: f32,
    pub position_jitter_mm: f32,
    pub angular_jitter_mrad: f32,
    pub latency_ms: f32,
    pub rejection_rate: f32,
    pub accepted_samples: u64,
    pub rejected_samples: u64,
    pub confidence: f32,
}

/// Gate configuration: the thresholds an observation must clear.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OutlierGate {
    /// Maximum plausible position step between consecutive observations (m).
    pub max_position_delta: f32,
    /// Maximum plausible rotation step between observations (rad).
    pub max_rotation_delta: f32,
    /// Maximum Mahalanobis distance before the sample is an outlier.
    pub max_mahalanobis: f32,
    /// Maximum age of an observation before it is too stale to use (s).
    pub max_age: f32,
}

impl Default for OutlierGate {
    fn default() -> Self {
        Self {
            // 4 m in one sample means a jump, not a hand.
            max_position_delta: 4.0,
            // ~57 degrees between samples means a glitch at 90 Hz.
            max_rotation_delta: 1.0,
            max_mahalanobis: 9.0,
            max_age: 0.25,
        }
    }
}

/// Result of gating an observation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GateDecision {
    /// The sample may enter the filter.
    Accept,
    /// The sample was rejected with the reason attached.
    Reject {
        /// Human readable rejection reason (for logs).
        reason: GateRejection,
    },
}

/// Why a sample was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateRejection {
    /// Position jump between samples too large.
    PositionJump,
    /// Rotation jump between samples too large.
    RotationJump,
    /// Mahalanobis distance above threshold.
    Statistical,
    /// Sample too old to be useful.
    TooOld,
}

impl std::fmt::Display for GateRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GateRejection::PositionJump => write!(f, "position jump"),
            GateRejection::RotationJump => write!(f, "rotation jump"),
            GateRejection::Statistical => write!(f, "statistical outlier"),
            GateRejection::TooOld => write!(f, "sample too old"),
        }
    }
}

/// Stateless evaluator (state lives in the caller's previous pose).
pub fn gate_observation(
    gate: &OutlierGate,
    previous: Option<&Pose>,
    candidate: &Pose,
    mahalanobis: f32,
    now: Timestamp,
) -> GateDecision {
    let age = now.duration_since(candidate.timestamp).as_secs_f32();
    if age > gate.max_age {
        return GateDecision::Reject {
            reason: GateRejection::TooOld,
        };
    }
    if mahalanobis.is_finite() && mahalanobis > gate.max_mahalanobis {
        return GateDecision::Reject {
            reason: GateRejection::Statistical,
        };
    }
    if let Some(prev) = previous {
        let (dp, dra) = prev.distance_to(candidate);
        if dp > gate.max_position_delta {
            return GateDecision::Reject {
                reason: GateRejection::PositionJump,
            };
        }
        if dra > gate.max_rotation_delta {
            return GateDecision::Reject {
                reason: GateRejection::RotationJump,
            };
        }
    }
    GateDecision::Accept
}

/// Promote a pose through the quality mapping for consumers.
///
/// The pipeline calls this to attach confidence to published poses.
pub fn apply_confidence(mut pose: Pose, quality: &TrackingQuality) -> Pose {
    pose.confidence = quality.confidence();
    if pose.result.is_valid() && quality.should_warn() {
        pose.result = TrackingResult::Limited;
    }
    pose
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_pose(t: u64) -> Pose {
        let mut pose = Pose::identity_valid().with_result(TrackingResult::Valid);
        pose.timestamp = Timestamp::from_ns(t);
        pose
    }

    #[test]
    fn confidence_is_high_when_clean() {
        let mut q = TrackingQuality::new();
        for i in 0..200 {
            let pose = valid_pose(i * 11_000_000);
            q.observe(&pose, 0.0001, Timestamp::from_ns(i * 11_000_000), 1.0 / 90.0);
        }
        assert!(q.confidence() > 0.9, "clean tracking should be confident, got {}", q.confidence());
        assert!(!q.should_warn());
    }

    #[test]
    fn confidence_drops_with_jitter() {
        let mut q = TrackingQuality::new();
        for i in 0..400 {
            let pose = valid_pose(i * 11_000_000);
            // 20 mm residuals: bad tracking.
            q.observe(&pose, 0.02, Timestamp::from_ns(i * 11_000_000), 1.0 / 90.0);
        }
        assert!(q.confidence() < 0.65, "jittery tracking must warn, got {}", q.confidence());
        assert!(q.should_warn());
    }

    #[test]
    fn gate_rejects_jumps() {
        let gate = OutlierGate::default();
        let prev = valid_pose(0);
        let mut jump = valid_pose(0);
        jump.position = glam::Vec3::new(100.0, 0.0, 0.0);
        let now = Timestamp::from_ns(0);
        assert_eq!(
            gate_observation(&gate, Some(&prev), &jump, 0.0, now),
            GateDecision::Reject {
                reason: GateRejection::PositionJump
            }
        );
        assert_eq!(
            gate_observation(&gate, Some(&prev), &valid_pose(0), 0.0, now),
            GateDecision::Accept
        );
    }

    #[test]
    fn gate_rejects_stale_samples() {
        let gate = OutlierGate::default();
        let now = Timestamp::from_ns(1_000_000_000);
        let old = valid_pose(0);
        assert_eq!(
            gate_observation(&gate, None, &old, 0.0, now),
            GateDecision::Reject {
                reason: GateRejection::TooOld
            }
        );
    }

    #[test]
    fn gate_rejects_statistical_outliers() {
        let gate = OutlierGate::default();
        let pose = valid_pose(0);
        let now = Timestamp::from_ns(0);
        assert_eq!(
            gate_observation(&gate, Some(&pose), &pose, 50.0, now),
            GateDecision::Reject {
                reason: GateRejection::Statistical
            }
        );
    }

    #[test]
    fn apply_confidence_downgrades_degraded_pose() {
        let mut q = TrackingQuality::new();
        for i in 0..400 {
            let pose = valid_pose(i);
            q.observe(&pose, 0.05, Timestamp::from_ns(i), 1.0 / 90.0);
        }
        let degraded = apply_confidence(valid_pose(0), &q);
        assert_eq!(degraded.result, TrackingResult::Limited);
    }
}