//! Rigid body poses: the currency of every VR runtime.
//!
//! [`Pose`] is deliberately close to the intersection of the OpenVR
//! (`TrackedDevicePose`) and OpenXR (`XrSpaceLocation`) mental models, because
//! that is what the compatibility layers need to emit.  Two properties are
//! treated as first class citizens because they are what make tracking *feel*
//! right:
//!
//! * velocities, so prediction can be exact instead of a stiff derivative of
//!   noisy position samples, and
//! * a result code, so consumers can distinguish "no data yet" from
//!   "occluded right now" instead of quietly reusing stale poses.

use glam::{Mat4, Quat, Vec3};

use crate::error::OpenResult;

/// Quality flag for a pose, ordered from worst to best so it can be compared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum TrackingResult {
    /// No tracking has ever been established for this device.
    Uninitialized,
    /// The device is warming up (IMU bias estimation, base station sync, ...).
    #[default]
    Calibrating,
    /// Tracking is running and meeting the configured quality thresholds.
    Valid,
    /// Tracking is degraded: heavy smoothing, extrapolation or occlusion.
    Limited,
    /// Tracking is temporarily lost (occluded, out of field of view, ...).
    Lost,
    /// The device is connected but its tracker is unavailable or failed.
    OutOfRange,
    /// The device reported an unrecoverable tracking error.
    Error,
}

impl TrackingResult {
    /// True when the pose may be used for rendering/input without warning.
    pub const fn is_valid(self) -> bool {
        matches!(self, TrackingResult::Valid | TrackingResult::Limited)
    }

    /// True when the pose should be treated as absent (caller decides what to do).
    pub const fn is_lost(self) -> bool {
        matches!(
            self,
            TrackingResult::Lost | TrackingResult::OutOfRange | TrackingResult::Error
        )
    }
}

/// A full 6-DoF sample of a tracked object.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pose {
    /// Position of the device origin in tracking space, in metres.
    #[serde(default)]
    pub position: Vec3,
    /// Orientation of the device relative to tracking space.
    #[serde(default = "identity_quat")]
    pub orientation: Quat,
    /// Linear velocity in tracking space, metres per second.
    #[serde(default)]
    pub linear_velocity: Vec3,
    /// Angular velocity in tracking space, radians per second (world frame).
    #[serde(default)]
    pub angular_velocity: Vec3,
    /// When the sample was produced.
    #[serde(default)]
    pub timestamp: crate::time::Timestamp,
    /// Quality of this sample.
    #[serde(default)]
    pub result: TrackingResult,
    /// 0..1 confidence used for smoothing the fallback between estimate sources.
    #[serde(default = "unit_confidence")]
    pub confidence: f32,
}

fn unit_confidence() -> f32 {
    1.0
}

fn identity_quat() -> Quat {
    Quat::IDENTITY
}

impl Default for Pose {
    fn default() -> Self {
        Pose {
            position: Vec3::ZERO,
            orientation: Quat::IDENTITY,
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            timestamp: crate::time::Timestamp::ZERO,
            result: TrackingResult::Uninitialized,
            confidence: 1.0,
        }
    }
}

impl Pose {
    /// Identity pose marked as valid.
    pub fn identity_valid() -> Self {
        Pose {
            result: TrackingResult::Valid,
            ..Default::default()
        }
    }

    /// Build a static pose (no velocities) for configuration and references.
    pub fn stationary(position: Vec3, orientation: Quat, timestamp: crate::time::Timestamp) -> Self {
        Pose {
            position,
            orientation,
            timestamp,
            ..Default::default()
        }
    }

    /// Replace the result while keeping geometry (used when a source goes stale).
    pub fn with_result(mut self, result: TrackingResult) -> Self {
        self.result = result;
        self
    }

    /// True when every number of the pose can be used.
    pub fn is_finite(&self) -> bool {
        self.position.is_finite()
            && self.orientation.is_finite()
            && self.orientation.length_squared() > 1e-6
            && self.linear_velocity.is_finite()
            && self.angular_velocity.is_finite()
            && self.confidence.is_finite()
    }

    /// 4x4 transform equivalent to this pose.
    #[inline]
    pub fn to_matrix(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.orientation, self.position)
    }

    /// Inverse transform (tracking space -> device space).
    #[inline]
    pub fn inverse(&self) -> Pose {
        let rot = self.orientation.inverse();
        Pose {
            position: rot * -self.position,
            orientation: rot,
            linear_velocity: rot * -self.linear_velocity,
            angular_velocity: rot * -self.angular_velocity,
            ..*self
        }
    }

    /// Compose: apply `self` to a pose expressed in this frame (`self * other`).
    #[inline]
    pub fn compose(&self, other: &Pose) -> Pose {
        Pose {
            position: self.position + self.orientation * other.position,
            orientation: self.orientation * other.orientation,
            linear_velocity: self.linear_velocity + self.orientation * other.linear_velocity,
            angular_velocity: self.angular_velocity + self.orientation * other.angular_velocity,
            ..*self
        }
    }

    /// Transform a point expressed in device space into tracking space.
    #[inline]
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.position + self.orientation * point
    }

    /// Transform a direction (ignores translation).
    #[inline]
    pub fn transform_vector(&self, vector: Vec3) -> Vec3 {
        self.orientation * vector
    }

    /// Extrapolate the pose `dt` seconds forward using its velocities.
    ///
    /// The rotation uses the exact exponential map rather than a linearized
    /// update, so fast rotation does not shed angular velocity.
    #[inline]
    pub fn predict(&self, dt_secs: f32) -> Pose {
        if !self.linear_velocity.is_finite() || !self.angular_velocity.is_finite() || dt_secs == 0.0
        {
            return *self;
        }
        let drot = Quat::from_scaled_axis(self.angular_velocity * dt_secs);
        Pose {
            position: self.position + self.linear_velocity * dt_secs,
            orientation: (drot * self.orientation).normalize(),
            linear_velocity: self.linear_velocity,
            angular_velocity: self.angular_velocity,
            timestamp: crate::time::Timestamp::from_ns(
                (self.timestamp.as_ns() as f64 + dt_secs as f64 * 1e9).max(0.0) as u64,
            ),
            ..*self
        }
    }

    /// Interpolate between two samples, taking the shortest arc.
    #[inline]
    pub fn interpolate(a: &Pose, b: &Pose, t: f32) -> Pose {
        let t = t.clamp(0.0, 1.0);
        let mut ob = b.orientation;
        if a.orientation.dot(ob) < 0.0 {
            ob = -ob;
        }
        Pose {
            position: a.position.lerp(b.position, t),
            orientation: a.orientation.slerp(ob, t).normalize(),
            linear_velocity: a.linear_velocity.lerp(b.linear_velocity, t),
            angular_velocity: a.angular_velocity.lerp(b.angular_velocity, t),
            timestamp: crate::time::Timestamp::from_ns(
                (a.timestamp.as_ns() as f64
                    + (b.timestamp.as_ns() as f64 - a.timestamp.as_ns() as f64) * t as f64)
                    .max(0.0) as u64,
            ),
            result: if b.result.is_valid() { b.result } else { a.result },
            confidence: a.confidence + (b.confidence - a.confidence) * t,
        }
    }

    /// Distance (position) and angle (orientation) between two poses.
    pub fn distance_to(&self, other: &Pose) -> (f32, f32) {
        let position_error = self.position.distance(other.position);
        let mut dot = self.orientation.dot(other.orientation).abs();
        dot = dot.clamp(0.0, 1.0);
        let angle_error = 2.0 * dot.acos();
        (position_error, angle_error)
    }

    /// Convert from OpenXR style row major 4x4 matrix (column major storage).
    pub fn from_openxr_matrix(m: &[f32; 16], location_flags_valid: bool) -> OpenResult<Pose> {
        if !location_flags_valid {
            return Ok(Pose::default().with_result(TrackingResult::Lost));
        }
        let mat = Mat4::from_cols_array(m);
        let (_scale, rotation, translation) = mat.to_scale_rotation_translation();
        Ok(Pose {
            position: translation,
            orientation: rotation.normalize(),
            result: TrackingResult::Valid,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prediction_moves_along_velocity() {
        let mut pose = Pose::identity_valid();
        pose.linear_velocity = Vec3::new(1.0, 0.0, 0.0);
        let p = pose.predict(0.5);
        assert!((p.position - Vec3::new(0.5, 0.0, 0.0)).length() < 1e-6);
    }

    #[test]
    fn rotation_prediction_uses_exponential_map() {
        let mut pose = Pose::identity_valid();
        pose.angular_velocity = Vec3::new(0.0, 0.0, 90.0_f32.to_radians());
        let p = pose.predict(1.0);
        let forward = p.transform_vector(Vec3::X);
        assert!((forward - Vec3::Y).length() < 1e-5);
    }

    #[test]
    fn interpolation_is_deterministic_and_shortest_arc() {
        let a = Pose::identity_valid();
        let mut b = a;
        b.orientation = Quat::from_rotation_z(90.0_f32.to_radians());
        let mid = Pose::interpolate(&a, &b, 0.5);
        let up = mid.transform_vector(Vec3::Y);
        // 45 degrees between x and y axes after half the rotation.
        assert!((up.x.abs() - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((up.y - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    }

    #[test]
    fn compose_matches_matrix_product() {
        let parent = Pose::stationary(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(1.0), crate::time::Timestamp::ZERO);
        let child = Pose::stationary(Vec3::new(0.1, 0.2, 0.3), Quat::from_rotation_x(0.5), crate::time::Timestamp::ZERO);
        let composed = parent.compose(&child);
        let expected = parent.to_matrix() * child.to_matrix();
        assert!((composed.position - expected.to_scale_rotation_translation().2).length() < 1e-5);
    }

    #[test]
    fn inverse_round_trip() {
        let p = Pose::stationary(Vec3::new(0.3, -0.2, 0.5), Quat::from_rotation_x(0.7), crate::time::Timestamp::ZERO);
        let r = p.compose(&p.inverse());
        let (dp, da) = r.distance_to(&Pose::identity_valid());
        assert!(dp < 1e-5 && da < 1e-4);
    }
}