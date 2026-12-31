//! Changing one thing about the room without losing the others: the walls,
//! the floor, the middle or the front.

use glam::{Vec2, Vec3};

use crate::rectangle::{between_half_turns, largest_rectangle, Rectangle};
use crate::{CalibrationQuality, RoomSetup, Walls, SMALLEST_SIDE_M, STATIONARY_RADIUS_M};

/// Nobody plays farther from the middle of the tracking space than this, in
/// metres.
const FARTHEST_M: f32 = 1000.0;
/// Most corners a boundary may have.
pub const MOST_CORNERS: usize = 1024;
/// How far a play area may reach past the walls before it counts, in metres.
const SLACK_M: f32 = 0.03;

impl RoomSetup {
    /// Take over walls that were drawn.  The play area becomes the largest
    /// rectangle between them; its front is the side nearest to `facing`
    /// (0 faces -z).
    pub fn set_walls(&mut self, walls: Walls, facing: f32) {
        self.chaperone = walls.corners;
        self.use_rectangle(walls.play_area, facing);
        if self.floor_height.is_some() {
            self.calibration_quality = CalibrationQuality::RoomScale;
        }
    }

    /// Make the play area the largest rectangle between the drawn walls, its
    /// front where it is most nearly now.  False without walls.
    pub fn fit_play_area(&mut self) -> bool {
        if self.move_circle(None, self.play_area_yaw) {
            return true;
        }
        let found = largest_rectangle(&self.chaperone);
        if let Some(rectangle) = found {
            self.use_rectangle(rectangle, self.play_area_yaw);
        }
        found.is_some()
    }

    /// The play area becomes this rectangle, and its edge the boundary: walls
    /// that were drawn are gone.
    pub(crate) fn set_rectangle(&mut self, rectangle: Rectangle) {
        self.chaperone.clear();
        self.use_rectangle(rectangle, rectangle.yaw);
        if self.calibration_quality == CalibrationQuality::Good {
            self.calibration_quality = CalibrationQuality::RoomScale;
        }
    }

    fn use_rectangle(&mut self, rectangle: Rectangle, facing: f32) {
        let rectangle = rectangle.facing(facing);
        self.play_area_center = Vec3::new(rectangle.center.x, self.play_area_center.y, rectangle.center.y);
        (self.play_area_size, self.play_area_yaw) = (rectangle.size, rectangle.yaw);
    }

    /// Turn the front to `yaw`.  The middle and the walls stay where they
    /// are.  Without walls that were drawn the play area just turns.
    pub fn turn_front(&mut self, yaw: f32) {
        if self.move_circle(None, yaw) {
            return;
        }
        if self.chaperone.len() < 3 {
            self.play_area_yaw = between_half_turns(yaw);
        } else {
            self.move_standing_origin(self.play_area_center, between_half_turns(yaw));
        }
    }

    /// Put the middle where the user is, and the front where they look.
    /// Without walls that were drawn, the play area goes along and keeps its
    /// size, and so does a stationary boundary.  Drawn walls stay, and the play area becomes the largest one
    /// around the new middle; where that leaves no room to play, nothing
    /// changes and this returns false ([`TOO_CLOSE_TO_CENTER`]).
    pub fn center_on(&mut self, place: Vec3, yaw: f32) -> bool {
        if !place.is_finite() || !yaw.is_finite() {
            return false;
        }
        let yaw = between_half_turns(yaw);
        if self.move_circle(Some(Vec2::new(place.x, place.z)), yaw) {
            return true;
        }
        if self.chaperone.len() < 3 {
            self.play_area_center = Vec3::new(place.x, self.play_area_center.y, place.z);
            self.play_area_yaw = yaw;
            return true;
        }
        let mut room = self.clone();
        room.move_standing_origin(place, yaw);
        // Somebody whose whole space is that narrow may still center.
        let smallest = SMALLEST_SIDE_M.min(self.play_area_size.min_element());
        if !self.contains_xz(place) || room.play_area_size.min_element() < smallest {
            return false;
        }
        *self = room;
        true
    }

    /// The floor was measured.  Everything else stays; but when there is no
    /// play area yet, nobody knows where the user is, so a small one is made
    /// around `user` (place and heading), as for a stationary boundary.
    pub fn set_floor(&mut self, height: f32, quality: CalibrationQuality, user: Option<(Vec3, f32)>) {
        if !height.is_finite() {
            return;
        }
        if !self.has_play_area() {
            if let Some((place, yaw)) = user {
                self.make_stationary(place, yaw, STATIONARY_RADIUS_M, height, quality);
                return;
            }
        }
        self.floor_height = Some(height);
        let drawn = self.chaperone.len() >= 3 && quality == CalibrationQuality::Good;
        self.calibration_quality = if drawn { CalibrationQuality::RoomScale } else { quality };
    }

    /// Whether the play area stays between the drawn walls; true without
    /// any.
    pub fn play_area_fits(&self) -> bool {
        if self.chaperone.len() < 3 {
            return true;
        }
        let corners = self.play_area_corners();
        let sides = corners.iter().zip(corners.iter().cycle().skip(1));
        let mut edge = sides.flat_map(|(a, b)| (0..=20).map(move |i| a.lerp(*b, i as f32 / 20.0)));
        edge.all(|p| openvrx_core::math::signed_distance_to_polygon(p, &self.chaperone) < SLACK_M)
    }

    /// Whether both have their play area, their walls and their floor at the
    /// same place.  How people sit or stand there doesn't count.
    pub fn is_same_area(&self, other: &RoomSetup) -> bool {
        let place = |room: &RoomSetup| (room.floor_height, room.play_area_center, room.play_area_size, room.play_area_yaw, room.calibration_quality);
        place(self) == place(other) && self.chaperone == other.chaperone
    }

    /// Whether there can be a room like that, for rooms that come from files
    /// and other programs.
    pub fn check(&self) -> Result<(), String> {
        let place = |v: f32| v.is_finite() && v.abs() <= FARTHEST_M;
        let seated = self.seated_origin.is_none_or(|s| s.position.to_array().into_iter().all(place) && s.yaw.is_finite());
        let area = self.play_area_center.to_array().into_iter().chain(self.play_area_size.to_array()).all(place);
        if !area || !self.play_area_yaw.is_finite() || !self.floor_height.is_none_or(place) || !seated {
            return Err("a number in it is impossible".into());
        }
        if self.play_area_size.min_element() < 0.0 {
            return Err("the play area is smaller than nothing".into());
        }
        if !matches!(self.chaperone.len(), 0 | 3..=MOST_CORNERS) {
            return Err(format!("its boundary has {} corners", self.chaperone.len()));
        }
        if !self.chaperone.iter().flat_map(|c| c.to_array()).all(place) {
            return Err("a corner of its boundary is impossible".into());
        }
        Ok(())
    }
}

/// Why [`RoomSetup::center_on`] refused, for the user.
pub const TOO_CLOSE_TO_CENTER: &str =
    "You are outside your boundary or right at its edge, so there would be no room to play. Step inside, or draw the boundary again.";

/// A length for people: metres, and feet for those who are used to them.
pub fn length_text(metres: f32) -> String {
    format!("{metres:.2} m ({:.1} ft)", metres * 3.280_84)
}

/// A size for people: metres, and feet for those who are used to them.
pub fn size_text(size: Vec2) -> String {
    const FEET: f32 = 3.280_84;
    format!("{:.1} × {:.1} m ({:.0} × {:.0} ft)", size.x, size.y, size.x * FEET, size.y * FEET)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SeatedOrigin;

    fn walls(corners: &[(f32, f32)]) -> Walls {
        let corners: Vec<Vec2> = corners.iter().map(|c| Vec2::from(*c)).collect();
        let play_area = largest_rectangle(&corners).unwrap();
        Walls { corners, play_area }
    }

    /// Four metres wide and three deep, two metres to the right of the
    /// tracking space's middle.
    const BESIDE: [(f32, f32); 4] = [(0.0, -1.5), (4.0, -1.5), (4.0, 1.5), (0.0, 1.5)];

    #[test]
    fn drawn_walls_bring_their_play_area_along() {
        let mut room = RoomSetup { floor_height: Some(-0.1), calibration_quality: CalibrationQuality::Good, ..RoomSetup::default() };
        room.set_walls(walls(&BESIDE), 0.2);
        assert!((room.play_area_center - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-3, "not where it was before: {room:?}");
        assert!((room.play_area_size - Vec2::new(4.0, 3.0)).length() < 1e-3);
        assert!(room.play_area_yaw.abs() < 1e-3 && room.play_area_fits());
        assert_eq!((room.floor_height, room.calibration_quality), (Some(-0.1), CalibrationQuality::RoomScale));
        // Facing to the right, the front is a short side.
        room.set_walls(walls(&BESIDE), -1.4);
        let (_, rotation) = room.standing_origin();
        assert!((rotation * Vec3::NEG_Z - Vec3::X).length() < 1e-3, "{room:?}");
        assert!((room.play_area_size - Vec2::new(3.0, 4.0)).length() < 1e-3 && room.play_area_fits());
    }

    #[test]
    fn one_thing_is_done_again_without_the_others() {
        let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        room.set_walls(walls(&BESIDE), 0.0);
        let before = room.clone();
        // The floor.
        room.set_floor(0.07, CalibrationQuality::Good, Some((Vec3::new(9.0, 1.0, 9.0), 1.0)));
        assert_eq!(room, RoomSetup { floor_height: Some(0.07), ..before.clone() });
        room.set_floor(f32::NAN, CalibrationQuality::Good, None);
        assert_eq!(room.floor_height, Some(0.07));
        // The front.
        room.turn_front(0.5);
        assert_eq!((room.play_area_center, &room.chaperone), (before.play_area_center, &before.chaperone));
        assert!((room.play_area_yaw - 0.5).abs() < 1e-5 && room.play_area_fits() && room.play_area_size.min_element() > 1.5, "{room:?}");
        // The middle.
        room.move_standing_origin(Vec3::new(1.0, 1.7, 0.0), 0.5);
        assert!(room.play_area_fits() && room.chaperone == before.chaperone);
        // And back to the largest one.
        assert!(room.fit_play_area());
        assert!((room.play_area_size - before.play_area_size).length() < 1e-3 && room.play_area_yaw.abs() < 1e-3, "{room:?}");
        assert!(!RoomSetup::default().fit_play_area(), "without walls");
    }

    #[test]
    fn centering_takes_a_play_area_without_walls_along() {
        let small = Vec2::splat(1.5);
        let mut room = RoomSetup { floor_height: Some(0.0), play_area_size: small, ..RoomSetup::default() };
        assert!(room.center_on(Vec3::new(2.0, 1.7, -1.0), 0.5));
        assert_eq!((room.play_area_center, room.play_area_yaw), (Vec3::new(2.0, 0.0, -1.0), 0.5));
        assert_eq!(room.play_area_size, small, "as large as before");
        room.turn_front(1.2);
        assert_eq!((room.play_area_size, room.play_area_yaw), (small, 1.2));
        assert!(room.chaperone.is_empty(), "nobody has drawn anything");
        assert!(!room.center_on(Vec3::NAN, 0.0));
    }

    #[test]
    fn centering_stays_inside_drawn_walls() {
        let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        room.set_walls(walls(&BESIDE), 0.0);
        let before = room.clone();
        assert!(!room.center_on(Vec3::new(-1.0, 1.7, 0.0), 0.0), "outside");
        assert!(!room.center_on(Vec3::new(0.2, 1.7, 0.0), 0.0), "40 cm would be left");
        assert_eq!(room, before);
        assert!(room.center_on(Vec3::new(1.0, 1.7, 0.0), 0.0));
        assert!((room.play_area_size - Vec2::new(2.0, 3.0)).length() < 1e-3 && room.play_area_fits(), "{room:?}");
        assert_eq!(room.chaperone, before.chaperone);
        // In a corridor everybody is close to a wall.
        let mut narrow = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        narrow.set_walls(walls(&[(-0.3, -2.0), (0.3, -2.0), (0.3, 2.0), (-0.3, 2.0)]), 0.0);
        assert!(narrow.center_on(Vec3::new(0.0, 1.7, 0.5), 0.0), "{narrow:?}");
    }

    #[test]
    fn a_floor_alone_makes_a_small_play_area_where_the_user_is() {
        let mut room = RoomSetup::default();
        room.set_floor(-0.2, CalibrationQuality::Good, Some((Vec3::new(3.0, 1.7, -2.0), 0.4)));
        assert_eq!(room.play_area_center, Vec3::new(3.0, 0.0, -2.0), "and not somewhere else in the tracking space");
        assert_eq!(room.floor_height, Some(-0.2));
        assert!((room.stationary_radius().unwrap() - STATIONARY_RADIUS_M).abs() < 1e-4);
        let mut unseen = RoomSetup::default();
        unseen.set_floor(-0.2, CalibrationQuality::Rough, None);
        assert_eq!((unseen.floor_height, unseen.calibration_quality), (Some(-0.2), CalibrationQuality::Rough));
    }

    #[test]
    fn a_play_area_that_reaches_past_the_walls_is_noticed() {
        let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        assert!(room.play_area_fits(), "no walls");
        room.set_walls(walls(&BESIDE), 0.0);
        room.play_area_size.x += 0.5;
        assert!(!room.play_area_fits());
    }

    #[test]
    fn impossible_rooms_are_refused() {
        assert_eq!(RoomSetup::default().check(), Ok(()));
        let bad = |change: &dyn Fn(&mut RoomSetup)| {
            let mut room = RoomSetup::default();
            change(&mut room);
            room.check().is_err()
        };
        assert!(bad(&|r| r.floor_height = Some(f32::NAN)));
        assert!(bad(&|r| r.play_area_center.x = f32::INFINITY));
        assert!(bad(&|r| r.play_area_size.y = -1.0));
        assert!(bad(&|r| r.chaperone = vec![Vec2::ZERO, Vec2::X]));
        assert!(bad(&|r| r.chaperone = vec![Vec2::ZERO, Vec2::X, Vec2::new(0.0, 1e9)]));
        assert!(bad(&|r| r.seated_origin = Some(SeatedOrigin { position: Vec3::ZERO, yaw: f32::NAN })));
    }

    #[test]
    fn sizes_are_in_metres_and_feet() {
        assert_eq!(size_text(Vec2::new(3.05, 2.0)), "3.0 × 2.0 m (10 × 7 ft)");
        assert_eq!(length_text(1.623), "1.62 m (5.3 ft)");
    }
}
