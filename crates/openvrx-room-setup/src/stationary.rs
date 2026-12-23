//! The stationary boundary: a circle around somebody who stays on the spot,
//! as other headsets have it.
//!
//! It is kept as a drawn boundary with many corners, so everything that
//! knows walls works with it.  Programs ask for a rectangle; they get the
//! largest square inside the circle, turned to the user's front.

use std::f32::consts::{SQRT_2, TAU};

use glam::{Vec2, Vec3};

use crate::rectangle::between_half_turns;
use crate::{CalibrationQuality, RoomSetup};

/// Radius of a stationary boundary unless the user picks another, in metres:
/// room for the arms in every direction.
pub const STATIONARY_RADIUS_M: f32 = 1.0;
/// The smallest and the largest radius that can be picked, in metres.
pub const STATIONARY_RADII_M: std::ops::RangeInclusive<f32> = 0.6..=2.0;
/// Corners of the circle.  Its edge is nowhere farther than 5 mm from a real
/// one of 1 m.
const CORNERS: usize = 32;
/// Corners this close to the circle are on it, in metres.
const SAME_M: f32 = 0.005;

/// The corners of a circle, counter-clockwise like those of drawn walls.
pub fn circle(center: Vec2, radius: f32) -> Vec<Vec2> {
    (0..CORNERS).map(|i| center + Vec2::from_angle(i as f32 / CORNERS as f32 * TAU) * radius).collect()
}

/// The side of the largest square in a circle.
fn square_in(radius: f32) -> f32 {
    // The circle's edges are straight: a little is lost at their middles.
    radius * SQRT_2 * (std::f32::consts::PI / CORNERS as f32).cos()
}

impl RoomSetup {
    /// Stationary: the floor at `floor`, and a circle with this radius on it
    /// around `center` (only x and z count), the front at `yaw` (0 faces
    /// -z).  Walls that were there are replaced.  Returns false and changes
    /// nothing when a number isn't usable.
    pub fn make_stationary(&mut self, center: Vec3, yaw: f32, radius: f32, floor: f32, quality: CalibrationQuality) -> bool {
        if !center.is_finite() || !yaw.is_finite() || !floor.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return false;
        }
        self.floor_height = Some(floor);
        self.calibration_quality = quality;
        self.put_circle(Vec2::new(center.x, center.z), radius, yaw);
        true
    }

    /// The radius of a stationary boundary; `None` when the boundary is
    /// anything else.
    pub fn stationary_radius(&self) -> Option<f32> {
        if self.chaperone.len() != CORNERS {
            return None;
        }
        let center = self.middle_of_corners();
        let radius = self.chaperone.iter().map(|c| c.distance(center)).sum::<f32>() / CORNERS as f32;
        self.chaperone.iter().all(|c| (c.distance(center) - radius).abs() < SAME_M).then_some(radius)
    }

    /// Put a stationary boundary somewhere else.  False, and nothing
    /// changes, when it isn't one.
    pub(crate) fn move_circle(&mut self, center: Option<Vec2>, yaw: f32) -> bool {
        let Some(radius) = self.stationary_radius() else { return false };
        self.put_circle(center.unwrap_or_else(|| self.middle_of_corners()), radius, yaw);
        true
    }

    fn middle_of_corners(&self) -> Vec2 {
        self.chaperone.iter().sum::<Vec2>() / self.chaperone.len().max(1) as f32
    }

    fn put_circle(&mut self, center: Vec2, radius: f32, yaw: f32) {
        self.chaperone = circle(center, radius);
        self.play_area_center = Vec3::new(center.x, self.play_area_center.y, center.y);
        self.play_area_size = Vec2::splat(square_in(radius));
        self.play_area_yaw = between_half_turns(yaw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stationary() -> RoomSetup {
        let mut room = RoomSetup { play_area_size: Vec2::new(4.0, 3.0), ..RoomSetup::default() };
        room.chaperone = vec![Vec2::new(-3.0, -3.0), Vec2::new(3.0, -3.0), Vec2::new(0.0, 3.0)];
        assert!(room.make_stationary(Vec3::new(0.4, 1.7, -0.2), 1.2, 1.0, -0.03, CalibrationQuality::Good));
        room
    }

    #[test]
    fn a_circle_goes_around_the_user_and_programs_get_a_square_in_it() {
        let room = stationary();
        assert_eq!((room.floor_height, room.calibration_quality), (Some(-0.03), CalibrationQuality::Good));
        assert_eq!(room.play_area_center, Vec3::new(0.4, 0.0, -0.2), "on the spot, not at the head's height");
        assert!((room.stationary_radius().unwrap() - 1.0).abs() < 1e-4);
        assert!((room.play_area_size.x - 1.4).abs() < 0.02 && room.play_area_size.x == room.play_area_size.y, "{:?}", room.play_area_size);
        assert!(room.play_area_fits() && room.has_play_area() && room.is_room_scale());
        let size = room.boundary_size().unwrap();
        assert!((size.width - 2.0).abs() < 0.01 && (size.area - std::f32::consts::PI).abs() < 0.03, "{size:?}");
        assert!(room.contains_xz(Vec3::new(1.35, 1.7, -0.2)) && !room.contains_xz(Vec3::new(1.45, 1.7, -0.2)));
        // Counter-clockwise, like walls that were drawn.
        let area: f32 = crate::rectangle::edges(&room.chaperone).map(|(a, b)| a.perp_dot(b)).sum();
        assert!(area > 0.0);
        let (origin, rotation) = room.standing_origin();
        assert_eq!(origin, Vec3::new(0.4, -0.03, -0.2));
        assert!((rotation * Vec3::NEG_Z - glam::Quat::from_rotation_y(1.2) * Vec3::NEG_Z).length() < 1e-5);
    }

    #[test]
    fn the_circle_goes_along_when_it_is_centered_and_stays_when_only_the_front_turns() {
        let mut room = stationary();
        // Far outside: there are no walls that it would have to stay within.
        assert!(room.center_on(Vec3::new(3.0, 1.7, 1.0), 0.0));
        assert!((room.stationary_radius().unwrap() - 1.0).abs() < 1e-4 && room.contains_xz(Vec3::new(3.0, 0.0, 1.0)));
        let size = room.play_area_size;
        room.turn_front(0.7);
        assert_eq!((room.play_area_size, room.play_area_yaw), (size, 0.7));
        assert!(room.fit_play_area());
        assert!((room.play_area_size - size).length() < 1e-5 && (room.play_area_yaw - 0.7).abs() < 1e-5, "{room:?}");
    }

    #[test]
    fn walls_and_numbers_that_arent_are_no_circle() {
        let mut room = stationary();
        room.chaperone[3] *= 1.2;
        assert_eq!(room.stationary_radius(), None);
        assert_eq!(RoomSetup::default().stationary_radius(), None);
        let mut room = RoomSetup::default();
        let mut refused = |center: Vec3, radius: f32, floor: f32| !room.make_stationary(center, 0.0, radius, floor, CalibrationQuality::Good);
        assert!(refused(Vec3::new(f32::NAN, 0.0, 0.0), 1.0, 0.0));
        assert!(refused(Vec3::ZERO, 1.0, f32::INFINITY));
        assert!(refused(Vec3::ZERO, 0.0, 0.0));
        assert_eq!(room, RoomSetup::default());
    }

    #[test]
    fn it_is_still_a_circle_after_it_was_saved() {
        let room = stationary();
        let text = serde_json::to_string(&room).unwrap();
        assert!(serde_json::from_str::<RoomSetup>(&text).unwrap().stationary_radius().is_some());
    }
}
