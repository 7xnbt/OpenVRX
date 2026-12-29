//! Lining up two tracking systems by a device that both of them see.
//!
//! A headset that looks around with its own cameras has a room of its own,
//! and base stations have another.  When a lighthouse device is fixed to the
//! headset, the two are tied together: at every moment
//!
//! ```text
//! headset  =  space * device * mount
//! ```
//!
//! where `headset` is the headset in its own room, `device` the device in the
//! room of the base stations, `mount` where the headset sits as seen from the
//! device, and `space` what takes the base stations' room to the headset's.
//! `mount` stays the same for as long as nobody touches it; `space` changes
//! whenever the headset re-centres or drifts.
//!
//! * [`Follower`] keeps working out `space` from live poses and the `mount`,
//!   for as long as VR runs, and makes [`Pair`]s of the poses.
//! * [`Learner`] collects those pairs while the user moves, and [`solve`]
//!   works out the `mount` from them: at first, and again and again after
//!   that, so that it gets better and a device that slipped is noticed.
//! * [`Coverage`] tells which movements the pairs still lack.
//!
//! Everything here is plain arithmetic on what it is given: no clock, no
//! threads, no devices.  It reckons with 64 bits, as a room may be metres away
//! from the origin of the other one.

mod coverage;
mod follow;
mod learn;
mod linear;
mod solve;
#[cfg(test)]
mod testing;
mod track;

use glam::{DQuat, DVec3};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;

pub use coverage::{Coverage, Movement};
pub use follow::{Disagreement, Follower, Lost};
pub use learn::{Job, Learner, Lesson, Outcome};
pub use solve::{solve, Fit, Refusal, MAX_MOUNT_METRES};

/// A rotation followed by a shift.  `a * b` does `b` first, then `a`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rigid {
    /// The rotation.
    pub rotation: DQuat,
    /// The shift, in metres.
    pub translation: DVec3,
}

impl Default for Rigid {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl std::ops::Mul for Rigid {
    type Output = Self;

    fn mul(self, first: Self) -> Self {
        Self {
            rotation: (self.rotation * first.rotation).normalize(),
            translation: self.rotation * first.translation + self.translation,
        }
    }
}

impl Rigid {
    /// Leaves everything where it is.
    pub const IDENTITY: Self = Self { rotation: DQuat::IDENTITY, translation: DVec3::ZERO };

    /// A rotation followed by a shift.
    pub fn new(rotation: DQuat, translation: DVec3) -> Self {
        Self { rotation, translation }
    }

    /// What undoes it.
    #[must_use]
    pub fn inverse(&self) -> Self {
        let rotation = self.rotation.conjugate();
        Self { rotation, translation: -(rotation * self.translation) }
    }

    /// Whether it is made of usable numbers.
    pub fn is_finite(&self) -> bool {
        self.rotation.is_finite() && self.translation.is_finite() && self.rotation.length_squared() > 0.5
    }

    /// The angle in radians and the distance in metres to another one.
    pub fn apart(&self, other: &Self) -> (f64, f64) {
        (angle_between(self.rotation, other.rotation), self.translation.distance(other.translation))
    }

    /// A device's pose in the space this leads to: place, rotation and both
    /// velocities.  Everything else stays.
    #[must_use]
    pub fn move_pose(&self, pose: &Pose) -> Pose {
        let turn = |vector: glam::Vec3| (self.rotation * vector.as_dvec3()).as_vec3();
        Pose {
            position: (self.rotation * pose.position.as_dvec3() + self.translation).as_vec3(),
            orientation: (self.rotation * pose.orientation.as_dquat()).normalize().as_quat(),
            linear_velocity: turn(pose.linear_velocity),
            angular_velocity: turn(pose.angular_velocity),
            ..*pose
        }
    }
}

/// The angle between two rotations in radians, 0 to pi.  Exact for small ones,
/// where the arc cosine of a dot product isn't.
fn angle_between(a: DQuat, b: DQuat) -> f64 {
    let between = a.conjugate() * b;
    2.0 * between.xyz().length().atan2(between.w.abs())
}

/// Where a device was at a moment, and how it moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observed {
    /// Where it was.
    pub place: Rigid,
    /// Its velocity, in metres a second.
    pub velocity: DVec3,
    /// How it turned about the axes of its space, in radians a second.
    pub spin: DVec3,
    /// When.
    pub at: Timestamp,
}

impl Observed {
    /// From a pose, if it is properly tracked and made of usable numbers.  A
    /// pose that is only guessed (rotation without a position, for instance)
    /// would pull everything else away.
    pub fn new(pose: &Pose) -> Option<Self> {
        if pose.result != TrackingResult::Valid || !pose.is_finite() {
            return None;
        }
        let place = Rigid::new(pose.orientation.as_dquat().normalize(), pose.position.as_dvec3());
        place.is_finite().then_some(Self {
            place,
            velocity: pose.linear_velocity.as_dvec3(),
            spin: pose.angular_velocity.as_dvec3(),
            at: pose.timestamp,
        })
    }

    /// Where it is `seconds` later, if it goes on like that.
    fn ahead(&self, seconds: f64) -> Rigid {
        let turn = DQuat::from_scaled_axis(self.spin * seconds);
        Rigid::new((turn * self.place.rotation).normalize(), self.place.translation + self.velocity * seconds)
    }
}

/// How a device is fixed to the headset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mounting {
    /// Where the headset is, seen from the device.
    pub mount: Rigid,
    /// How much later than the headset's the device's poses say they are, in
    /// seconds.  Each driver has its own idea of when a pose was.
    pub delay: f64,
}

/// What is known of a mounting, and how well.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Known {
    /// How the device is fixed.
    pub mounting: Mounting,
    /// How far the mount may be off in its weakest direction, in millimetres
    /// (one standard deviation).
    pub unsure_mm: f64,
    /// The same for its rotation, in degrees.
    pub unsure_degrees: f64,
}

/// Both devices at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    /// The headset, in its own space.
    pub headset: Rigid,
    /// The device that is fixed to it, in the space of the base stations.
    pub device: Observed,
    /// The delay that was reckoned with, in seconds.
    pub delay: f64,
    /// How fast they turn, in radians a second: the faster of the two.
    pub spin: f64,
    /// When, by the headset's poses.
    pub at: Timestamp,
}

impl Pair {
    /// Where the device was if the delay is another one.
    fn device_with(&self, delay: f64) -> Rigid {
        self.device.ahead(delay - self.delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{EulerRot, Quat, Vec3};

    fn some_place() -> Rigid {
        Rigid::new(DQuat::from_euler(EulerRot::YXZ, 1.2, -0.4, 0.3), DVec3::new(1.0, -2.0, 0.5))
    }

    #[test]
    fn a_transform_and_its_inverse_cancel_out() {
        let place = some_place();
        let (angle, distance) = (place * place.inverse()).apart(&Rigid::IDENTITY);
        assert!(angle < 1e-12 && distance < 1e-12, "{angle} {distance}");
    }

    #[test]
    fn a_moved_pose_moves_on_in_the_new_space() {
        let pose = Pose {
            position: Vec3::new(0.3, 1.1, -0.2),
            orientation: Quat::from_euler(EulerRot::YXZ, 0.4, 0.2, -0.9),
            linear_velocity: Vec3::new(1.0, -0.5, 0.25),
            angular_velocity: Vec3::new(0.5, 2.0, -1.0),
            result: TrackingResult::Valid,
            ..Pose::default()
        };
        // Predicting first or moving first must be the same.
        let space = some_place();
        let (one, other) = (space.move_pose(&pose).predict(0.05), space.move_pose(&pose.predict(0.05)));
        assert!(one.position.distance(other.position) < 1e-5);
        assert!(one.orientation.dot(other.orientation).abs() > 0.999_999);
        assert_eq!((one.timestamp, one.result), (other.timestamp, other.result));
    }

    #[test]
    fn only_properly_tracked_poses_are_used() {
        let good = Pose { result: TrackingResult::Valid, ..Pose::default() };
        assert!(Observed::new(&good).is_some());
        assert_eq!(Observed::new(&Pose { result: TrackingResult::Limited, ..good }), None);
        assert_eq!(Observed::new(&Pose { result: TrackingResult::Lost, ..good }), None);
        assert_eq!(Observed::new(&Pose { position: Vec3::new(f32::NAN, 0.0, 0.0), ..good }), None);
        assert_eq!(Observed::new(&Pose { linear_velocity: Vec3::splat(f32::INFINITY), ..good }), None);
    }
}
