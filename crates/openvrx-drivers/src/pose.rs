//! From the way drivers describe poses to core's, and back.
//!
//! A driver measures a point of the device in a space of its own.  It says
//! where that space is in the tracking space (`world from driver`), and where
//! the head or the hand is seen from the measured point (`driver from head`).
//! Everybody else in OpenVRX wants the head or the hand in the tracking space.

use glam::{DQuat, DVec3, Mat3, Vec3};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::time::Timestamp;

use crate::openvr::numbers::tracking_result as raw;
use crate::openvr::{DriverPose, Quaternion, TrackedDevicePose};

/// Furthest a driver may date something from now, in seconds.  Anything else
/// is a mistake, such as a point in time where a distance is expected.
const FURTHEST: f64 = 1.0;
/// Furthest ahead a pose is extrapolated for a driver that asks.
const LONGEST_PREDICTION: f32 = 0.15;

/// The moment `offset` seconds from `now`.
pub(crate) fn moment(now: Timestamp, offset: f64) -> Timestamp {
    if !offset.is_finite() || offset.abs() > FURTHEST {
        return now;
    }
    Timestamp::from_ns(now.as_ns().saturating_add_signed((offset * 1e9) as i64))
}

/// A rotation of length 1.  Some drivers, SteamVR's `null` among them, leave
/// rotations they don't use at zero; that means no rotation.
fn rotation(q: &Quaternion) -> DQuat {
    let q = DQuat::from_xyzw(q.x, q.y, q.z, q.w);
    let length = q.length();
    if length < 1e-9 {
        DQuat::IDENTITY
    } else {
        // A NaN stays one, and core counts the pose as an error.
        q * (1.0 / length)
    }
}

/// What a driver's `ETrackingResult` and `poseIsValid` mean together.
fn result(code: i32, valid: bool) -> TrackingResult {
    match (code, valid) {
        (raw::CALIBRATING_IN_PROGRESS | raw::CALIBRATING_OUT_OF_RANGE, true) => TrackingResult::Limited,
        (raw::RUNNING_OUT_OF_RANGE | raw::FALLBACK_ROTATION_ONLY, true) => TrackingResult::Limited,
        (_, true) => TrackingResult::Valid,
        (raw::CALIBRATING_IN_PROGRESS, false) => TrackingResult::Calibrating,
        (raw::UNINITIALIZED, false) => TrackingResult::Uninitialized,
        (raw::CALIBRATING_OUT_OF_RANGE | raw::RUNNING_OUT_OF_RANGE, false) => TrackingResult::OutOfRange,
        (_, false) => TrackingResult::Lost,
    }
}

/// Where the head or the hand is in the tracking space.
pub(crate) fn from_driver(pose: &DriverPose, now: Timestamp) -> Pose {
    let world_rotation = rotation(&pose.world_from_driver_rotation);
    let world_translation = DVec3::from_array(pose.world_from_driver_translation);
    let driver_rotation = rotation(&pose.rotation);
    let driver_position = DVec3::from_array(pose.position);
    // From the measured point to the head, along the axes of the driver.
    let arm = driver_rotation * DVec3::from_array(pose.driver_from_head_translation);
    // Drivers give the angular velocity along the device's own axes, the
    // way its gyroscope measures it; SteamVR turns it by the device's
    // rotation first (Monado's host for SteamVR drivers does the same).
    // Taken along the driver's axes instead, every prediction of a device
    // that is turned away from them spins about the wrong axis, and fast
    // turns lag behind.
    let spin = driver_rotation * DVec3::from_array(pose.angular_velocity);
    let valid = pose.pose_is_valid != 0;
    Pose {
        position: (world_translation + world_rotation * (driver_position + arm)).as_vec3(),
        orientation: (world_rotation * driver_rotation * rotation(&pose.driver_from_head_rotation)).normalize().as_quat(),
        // The head moves along when the measured point turns.
        linear_velocity: (world_rotation * (DVec3::from_array(pose.velocity) + spin.cross(arm))).as_vec3(),
        angular_velocity: (world_rotation * spin).as_vec3(),
        timestamp: moment(now, pose.time_offset),
        result: result(pose.result, valid),
        confidence: if valid { 1.0 } else { 0.0 },
    }
}

/// A device the way `GetRawTrackedDevicePoses` describes it, `ahead` seconds
/// from now.
pub(crate) fn to_tracked(device: &DeviceEntry, ahead: f32, now: Timestamp) -> TrackedDevicePose {
    let pose = device.pose();
    let valid = pose.result.is_valid();
    let ahead = if ahead.is_finite() { ahead } else { 0.0 };
    let age = now.diff_secs(pose.timestamp).clamp(0.0, 1.0) as f32;
    let pose = if valid { pose.predict((age + ahead).clamp(0.0, LONGEST_PREDICTION)) } else { pose };
    TrackedDevicePose {
        device_to_absolute: matrix(&pose),
        velocity: pose.linear_velocity.to_array(),
        angular_velocity: pose.angular_velocity.to_array(),
        result: match pose.result {
            TrackingResult::Uninitialized => raw::UNINITIALIZED,
            TrackingResult::Calibrating => raw::CALIBRATING_IN_PROGRESS,
            TrackingResult::Valid => raw::RUNNING_OK,
            TrackingResult::Limited | TrackingResult::Lost | TrackingResult::OutOfRange | TrackingResult::Error => raw::RUNNING_OUT_OF_RANGE,
        },
        pose_is_valid: u8::from(valid),
        device_is_connected: u8::from(device.connected()),
    }
}

/// A pose as rows of a 3x4 matrix.
fn matrix(pose: &Pose) -> [[f32; 4]; 3] {
    let turn = Mat3::from_quat(pose.orientation);
    let row = |axis: usize| {
        let Vec3 { x, y, z } = turn.row(axis);
        [x, y, z, pose.position[axis]]
    };
    [row(0), row(1), row(2)]
}

/// Position and rotation (x, y, z, w) from rows of a 3x4 matrix.  `None` if
/// it isn't made of usable numbers.
pub(crate) fn from_matrix(m: &[[f32; 4]; 3]) -> Option<([f32; 3], [f32; 4])> {
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    let turn = Mat3::from_cols_array_2d(&[[m[0][0], m[1][0], m[2][0]], [m[0][1], m[1][1], m[2][1]], [m[0][2], m[1][2], m[2][2]]]);
    // Not a rotation, but something that flattens or mirrors.
    if turn.determinant() < 0.1 {
        return None;
    }
    Some(([m[0][3], m[1][3], m[2][3]], glam::Quat::from_mat3(&turn).normalize().to_array()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;
    use std::f64::consts::FRAC_PI_2;

    const NOW: Timestamp = Timestamp::from_ns(5_000_000_000);

    fn quaternion(q: DQuat) -> Quaternion {
        Quaternion { w: q.w, x: q.x, y: q.y, z: q.z }
    }

    fn good() -> DriverPose {
        DriverPose { result: raw::RUNNING_OK, pose_is_valid: 1, device_is_connected: 1, ..DriverPose::default() }
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-5
    }

    #[test]
    fn zero_rotations_mean_none() {
        let pose = from_driver(&DriverPose { position: [1.0, 2.0, 3.0], ..good() }, NOW);
        assert_eq!(pose.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(pose.orientation, Quat::IDENTITY);
        assert_eq!((pose.result, pose.confidence, pose.timestamp), (TrackingResult::Valid, 1.0, NOW));
    }

    #[test]
    fn all_three_transforms_are_applied_in_order() {
        let quarter = DQuat::from_rotation_y(FRAC_PI_2);
        let pose = from_driver(
            &DriverPose {
                world_from_driver_rotation: quaternion(quarter),
                world_from_driver_translation: [10.0, 0.0, 0.0],
                position: [0.0, 1.0, -2.0],
                rotation: quaternion(DQuat::from_rotation_x(FRAC_PI_2)),
                driver_from_head_rotation: quaternion(DQuat::from_rotation_z(FRAC_PI_2)),
                driver_from_head_translation: [0.0, 0.0, 0.5],
                ..good()
            },
            NOW,
        );
        // In the driver's space the head is at (0, 1, -2) plus (0, 0, 0.5)
        // turned about x: (0, -0.5, 0).  A quarter turn about y then takes
        // -z to -x.
        assert!(near(pose.position, Vec3::new(8.0, 0.5, 0.0)), "{:?}", pose.position);
        let expected = (quarter * DQuat::from_rotation_x(FRAC_PI_2) * DQuat::from_rotation_z(FRAC_PI_2)).as_quat();
        assert!(pose.orientation.dot(expected).abs() > 0.999_999);
    }

    #[test]
    fn velocities_are_those_of_the_head() {
        let pose = from_driver(
            &DriverPose {
                world_from_driver_rotation: quaternion(DQuat::from_rotation_y(FRAC_PI_2)),
                driver_from_head_translation: [0.0, 0.0, 1.0],
                velocity: [0.0, 0.0, -1.0],
                angular_velocity: [0.0, 2.0, 0.0],
                ..good()
            },
            NOW,
        );
        // Turning about y at 2 rad/s moves a point at +z by 2 m/s along +x;
        // a quarter turn about y takes +x to -z and -z to -x.
        assert!(near(pose.linear_velocity, Vec3::new(-1.0, 0.0, -2.0)), "{:?}", pose.linear_velocity);
        assert!(near(pose.angular_velocity, Vec3::new(0.0, 2.0, 0.0)));
    }

    #[test]
    fn the_velocity_is_the_derivative_of_the_position() {
        // A driver's pose that turns and moves, sampled twice.  It starts
        // turned, so that the device's own axes aren't the driver's, and
        // turns about its own axes, as a gyroscope measures it.
        let spin = DVec3::new(0.3, -1.1, 0.7);
        let start = DQuat::from_euler(glam::EulerRot::YXZ, 1.2, -0.7, 0.4);
        let drift = DVec3::new(0.2, 0.1, -0.4);
        let at = |t: f64| DriverPose {
            world_from_driver_rotation: quaternion(DQuat::from_rotation_y(0.4)),
            world_from_driver_translation: [1.0, 2.0, 3.0],
            driver_from_head_translation: [0.1, -0.2, 0.3],
            position: (drift * t).to_array(),
            rotation: quaternion(start * DQuat::from_scaled_axis(spin * t)),
            velocity: drift.to_array(),
            angular_velocity: spin.to_array(),
            ..good()
        };
        let step = 1e-2;
        let (first, second) = (from_driver(&at(0.0), NOW), from_driver(&at(step), NOW));
        let measured = (second.position - first.position) / step as f32;
        assert!(measured.distance(first.linear_velocity) < 5e-3, "{measured:?} {:?}", first.linear_velocity);
        let predicted = first.predict(step as f32);
        assert!(predicted.orientation.dot(second.orientation).abs() > 0.999_999);
    }

    #[test]
    fn a_pose_is_dated_by_its_offset() {
        assert_eq!(moment(NOW, -0.25), Timestamp::from_ns(4_750_000_000));
        assert_eq!(moment(NOW, 0.01), Timestamp::from_ns(5_010_000_000));
        for nonsense in [f64::NAN, f64::INFINITY, -3600.0, 1e300] {
            assert_eq!(moment(NOW, nonsense), NOW);
        }
        assert_eq!(moment(Timestamp::from_ns(5), -0.5), Timestamp::ZERO);
    }

    #[test]
    fn results_keep_their_meaning() {
        for (code, valid, expected) in [
            (200, 1, TrackingResult::Valid),
            (200, 0, TrackingResult::Lost),
            (201, 0, TrackingResult::OutOfRange),
            (201, 1, TrackingResult::Limited),
            (300, 1, TrackingResult::Limited),
            (100, 0, TrackingResult::Calibrating),
            (101, 0, TrackingResult::OutOfRange),
            (1, 0, TrackingResult::Uninitialized),
            (4711, 1, TrackingResult::Valid),
        ] {
            let pose = from_driver(&DriverPose { result: code, pose_is_valid: valid, ..good() }, NOW);
            assert_eq!(pose.result, expected, "{code} {valid}");
        }
    }

    #[test]
    fn what_is_not_a_number_is_not_hidden() {
        let pose = from_driver(&DriverPose { rotation: Quaternion { w: f64::NAN, ..Quaternion::default() }, ..good() }, NOW);
        assert!(!pose.is_finite());
    }

    #[test]
    fn matrices_and_rotations_convert_both_ways() {
        let turn = Quat::from_euler(glam::EulerRot::YXZ, 0.3, -0.7, 1.1);
        let pose = Pose { position: Vec3::new(1.0, -2.0, 0.5), orientation: turn, ..Pose::default() };
        let (position, rotation) = from_matrix(&matrix(&pose)).unwrap();
        assert_eq!(position, [1.0, -2.0, 0.5]);
        assert!(Quat::from_array(rotation).dot(turn).abs() > 0.999_999);
        assert_eq!(from_matrix(&[[0.0; 4]; 3]), None);
        assert_eq!(from_matrix(&[[f32::NAN; 4]; 3]), None);
    }
}
