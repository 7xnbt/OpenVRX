//! Coordinates as the program sees them.
//!
//! The runtime speaks of the *tracking space*, the coordinates the tracking
//! system uses.  Programs want poses relative to an origin in the room, and
//! the user may want to be larger or smaller in the world than in reality.
//! Both happen here, and only here: poses are converted when they are handed
//! to the program, and what the program places in the world is converted back
//! before the compositor gets to see it.
//!
//! ## World scale
//!
//! With a scale of `s`, everything the program hears about positions is `s`
//! times as far from the standing origin as it really is: the head is at
//! `s` times its height, a step covers `s` times the distance, and the eyes
//! are `s` times as far apart.  The program draws its world unchanged, so to
//! the user it looks `1/s` as large.

use glam::{Quat, Vec3};
use openvrx_ipc::shared::{Placement, RoomOrigins};

/// An origin that poses can be relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Space {
    /// The tracking system's own (OpenVR's "raw and uncalibrated").
    Tracking,
    /// On the floor in the centre of the play area.
    Standing,
    /// At the head of the user as they sat when they last reset it.
    Seated,
}

/// Converts between the tracking space and what the program sees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackingSpace {
    standing: Placement,
    seated: Placement,
    scale: f32,
}

/// How far a movement of a metre in the room goes in a program's world of
/// `world_scale`; 1 for a value that can't be used.
pub fn movement_scale(world_scale: f32) -> f32 {
    if world_scale.is_finite() && world_scale > 0.0 {
        1.0 / world_scale.clamp(0.01, 100.0)
    } else {
        1.0
    }
}

impl Default for TrackingSpace {
    fn default() -> Self {
        Self::new(&RoomOrigins::default(), 1.0)
    }
}

impl TrackingSpace {
    /// For the room as it is now and the program's world scale.  The world
    /// scale is how large the world is, as in SteamVR: at 2 it is twice as
    /// large, so the user's movements cover half the ground in it.
    pub fn new(room: &RoomOrigins, world_scale: f32) -> Self {
        let usable = |p: Placement| if p.is_finite() { Placement::new(p.translation(), p.rotation()) } else { Placement::default() };
        let scale = movement_scale(world_scale);
        Self { standing: usable(room.standing), seated: usable(room.seated), scale }
    }

    /// How far a movement goes in the program's world for a metre in the
    /// room: the inverse of the world scale.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Grow the distance of a point from the standing origin.
    fn grow(&self, point: Vec3) -> Vec3 {
        let center = self.standing.translation();
        center + (point - center) * self.scale
    }

    /// The inverse of [`TrackingSpace::grow`].
    fn shrink(&self, point: Vec3) -> Vec3 {
        let center = self.standing.translation();
        center + (point - center) / self.scale
    }

    /// The origin of `space` in the tracking space, as the program sees it.
    pub fn origin(&self, space: Space) -> Placement {
        match space {
            Space::Tracking => Placement::default(),
            Space::Standing => self.standing,
            Space::Seated => Placement::new(self.grow(self.seated.translation()), self.seated.rotation()),
        }
    }

    /// The origin of `of`, relative to `to`, as the program sees it.
    pub fn between(&self, of: Space, to: Space) -> Placement {
        self.origin(to).inverse().then(&self.origin(of))
    }

    /// A pose of the tracking space, as the program sees it relative to
    /// `space`.
    pub fn to_app(&self, space: Space, real: &Placement) -> Placement {
        let grown = Placement::new(self.grow(real.translation()), real.rotation());
        self.origin(space).inverse().then(&grown)
    }

    /// Where something the program places relative to `space` really is.
    pub fn from_app(&self, space: Space, seen: &Placement) -> Placement {
        let grown = self.origin(space).then(seen);
        Placement::new(self.shrink(grown.translation()), grown.rotation())
    }

    /// A velocity in the tracking space, as the program sees it.
    pub fn velocity_to_app(&self, space: Space, real: Vec3) -> Vec3 {
        self.axes(space) * real * self.scale
    }

    /// An angular velocity (an axis times radians per second) in the
    /// tracking space, as the program sees it.
    pub fn angular_velocity_to_app(&self, space: Space, real: Vec3) -> Vec3 {
        self.axes(space) * real
    }

    /// A length the program uses, in real metres.
    pub fn length_from_app(&self, seen: f32) -> f32 {
        seen / self.scale
    }

    fn axes(&self, space: Space) -> Quat {
        self.origin(space).rotation().inverse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> RoomOrigins {
        RoomOrigins {
            standing: Placement::new(Vec3::new(1.0, -0.5, 2.0), Quat::from_rotation_y(0.5)),
            seated: Placement::new(Vec3::new(1.2, 0.7, 2.1), Quat::from_rotation_y(-1.0)),
            ..Default::default()
        }
    }

    fn close(a: &Placement, b: &Placement) -> bool {
        a.translation().abs_diff_eq(b.translation(), 1e-4) && a.rotation().angle_between(b.rotation()) < 2e-3
    }

    #[test]
    fn what_the_program_places_comes_back_where_it_was() {
        let pose = Placement::new(Vec3::new(0.3, 1.1, -2.0), Quat::from_euler(glam::EulerRot::YXZ, 1.0, 0.4, -0.2));
        for scale in [0.5, 1.0, 3.0] {
            let tracking = TrackingSpace::new(&room(), scale);
            for space in [Space::Tracking, Space::Standing, Space::Seated] {
                let seen = tracking.to_app(space, &pose);
                assert!(close(&tracking.from_app(space, &seen), &pose), "{space:?} at {scale}");
                // The origins fit together the way OpenVR documents them.
                let via_standing = tracking.between(space, Space::Standing).then(&seen);
                assert!(close(&via_standing, &tracking.to_app(Space::Standing, &pose)), "{space:?} at {scale}");
            }
        }
    }

    #[test]
    fn in_a_world_half_as_large_the_user_stands_higher_and_steps_further() {
        // As in SteamVR, a world scale of 0.5 makes the user twice as large.
        let tracking = TrackingSpace::new(&room(), 0.5);
        assert_eq!(tracking.scale(), 2.0);
        let floor = -0.5;
        let head = Placement::new(Vec3::new(1.0, floor + 1.7, 2.0), Quat::IDENTITY);
        assert!((tracking.to_app(Space::Standing, &head).position[1] - 3.4).abs() < 1e-5);
        // On the floor is on the floor at any size.
        let foot = Placement::new(Vec3::new(5.0, floor, 7.0), Quat::IDENTITY);
        assert!(tracking.to_app(Space::Standing, &foot).position[1].abs() < 1e-5);
        // Seated, the distance to the seated origin grows too.
        let real = head.translation() - Vec3::from_array(room().seated.position);
        let seen = tracking.to_app(Space::Seated, &head).translation();
        assert!((seen.length() - 2.0 * real.length()).abs() < 1e-4);
        let v = tracking.velocity_to_app(Space::Standing, Vec3::new(0.0, 1.0, 0.0));
        assert!(v.abs_diff_eq(Vec3::new(0.0, 2.0, 0.0), 1e-6));
        assert!((tracking.angular_velocity_to_app(Space::Seated, Vec3::X).length() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn nonsense_is_replaced_by_something_usable() {
        let broken = RoomOrigins { standing: Placement { position: [f32::NAN; 3], orientation: [0.0; 4] }, ..Default::default() };
        let tracking = TrackingSpace::new(&broken, f32::NAN);
        assert_eq!(tracking.scale(), 1.0);
        let pose = Placement::new(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY);
        assert_eq!(tracking.to_app(Space::Standing, &pose), pose);
    }
}
