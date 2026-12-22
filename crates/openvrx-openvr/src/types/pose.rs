//! Poses of devices.

use glam::Vec3;
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_ipc::shared::{DevicePose, DEVICE_CONNECTED, DEVICE_POSE_VALID};

use super::{layouts, Matrix34, Vector3};

/// Where a device is (`TrackedDevicePose_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackedPose {
    /// Its position and orientation.
    pub matrix: Matrix34,
    /// Metres per second.
    pub velocity: Vector3,
    /// An axis times radians per second.
    pub angular_velocity: Vector3,
    /// `ETrackingResult`.
    pub result: i32,
    /// The pose can be used.
    pub valid: bool,
    /// The device is connected.
    pub connected: bool,
}

layouts! { TrackedPose = 80 }

impl TrackedPose {
    /// What indices without a device have: SteamVR answers the same.
    pub const NONE: Self = Self {
        matrix: Matrix34::IDENTITY,
        velocity: Vector3([0.0; 3]),
        angular_velocity: Vector3([0.0; 3]),
        result: 0,
        valid: false,
        connected: false,
    };

    /// A device's pose at `time_ns` of the shared clock, as the program sees
    /// it from the origin `space`.
    pub fn new(pose: &DevicePose, time_ns: u64, tracking: &TrackingSpace, space: Space) -> Self {
        Self {
            matrix: tracking.to_app(space, &pose.predict(time_ns)).into(),
            velocity: tracking.velocity_to_app(space, Vec3::from_array(pose.linear_velocity)).into(),
            angular_velocity: tracking.angular_velocity_to_app(space, Vec3::from_array(pose.angular_velocity)).into(),
            result: pose.result as i32,
            valid: pose.has(DEVICE_CONNECTED | DEVICE_POSE_VALID),
            connected: pose.has(DEVICE_CONNECTED),
        }
    }
}

/// The pose of something that is fixed to a device, at `offset` from it.
/// When the device turns, it moves.
pub fn attached(pose: &TrackedPose, offset: &Matrix34) -> TrackedPose {
    let matrix = pose.matrix.times(offset);
    let arm = matrix.position() - pose.matrix.position();
    let velocity = Vec3::from(pose.velocity) + Vec3::from(pose.angular_velocity).cross(arm);
    TrackedPose { matrix, velocity: velocity.into(), ..*pose }
}

#[cfg(test)]
mod tests {
    use glam::Quat;
    use openvrx_ipc::shared::Placement;

    use super::*;

    #[test]
    fn poses_are_those_of_the_time_asked_for() {
        let pose = DevicePose {
            timestamp_ns: 1_000_000_000,
            placement: Placement::new(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY),
            linear_velocity: [1.0, 0.0, 0.0],
            flags: DEVICE_CONNECTED | DEVICE_POSE_VALID,
            result: 200,
            ..Default::default()
        };
        let tracking = TrackingSpace::default();
        let later = TrackedPose::new(&pose, 1_050_000_000, &tracking, Space::Standing);
        assert!((later.matrix.0[0][3] - 0.05).abs() < 1e-6);
        assert_eq!((later.velocity.0, later.result, later.valid, later.connected), ([1.0, 0.0, 0.0], 200, true, true));
        let lost = DevicePose { flags: DEVICE_CONNECTED, result: 201, ..pose };
        let lost = TrackedPose::new(&lost, 0, &tracking, Space::Standing);
        assert_eq!((lost.result, lost.valid, lost.connected), (201, false, true));
    }

    #[test]
    fn what_is_fixed_to_a_device_moves_with_it() {
        // What SteamVR 2.19.7 answers to this question.
        let pose = TrackedPose {
            matrix: Placement::new(Vec3::new(5.0, 6.0, 7.0), Quat::IDENTITY).into(),
            velocity: Vector3([1.0, 2.0, 3.0]),
            angular_velocity: Vector3([4.0, 5.0, 6.0]),
            result: 200,
            valid: true,
            connected: true,
        };
        let moved = attached(&pose, &Placement::new(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY).into());
        assert_eq!(moved.matrix.position(), Vec3::new(6.0, 8.0, 10.0));
        assert_eq!((moved.velocity.0, moved.angular_velocity.0), ([4.0, -4.0, 6.0], [4.0, 5.0, 6.0]));
        assert!(moved.valid && moved.connected && moved.result == 200);

        // The offset is in the device's own directions.
        let turned = Placement::new(Vec3::ZERO, Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let pose = TrackedPose { matrix: turned.into(), ..TrackedPose::NONE };
        let ahead = attached(&pose, &Placement::new(Vec3::NEG_Z, Quat::IDENTITY).into());
        assert!(ahead.matrix.position().abs_diff_eq(Vec3::NEG_X, 1e-6), "{ahead:?}");
    }
}
