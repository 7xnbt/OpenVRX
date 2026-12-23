//! SteamVR's "Quick Calibrate", the size of the boundary, and noticing when
//! the headset leaves it.

use glam::{Vec2, Vec3};

use openvrx_core::pose::Pose;

use crate::{CalibrationQuality, RoomSetup, STATIONARY_RADIUS_M};

/// Height of a headset's tracking point above the floor while it lies on
/// the floor, in metres.  An estimate: it differs from headset to headset by
/// a few centimetres, so a quick calibration is rough.
pub const HEADSET_ON_FLOOR_M: f32 = 0.05;

/// How far the headset has to be past the edge before it counts as having
/// left or come back, in metres, so that standing on the edge doesn't
/// count again and again.
pub const LEAVING_MARGIN_M: f32 = 0.05;

/// How large the boundary is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundarySize {
    /// Extent along x, in metres.
    pub width: f32,
    /// Extent along z, in metres.
    pub depth: f32,
    /// Floor area inside it, in square metres.
    pub area: f32,
    /// Length of the edge, in metres.
    pub perimeter: f32,
}

impl RoomSetup {
    /// The boundary that is shown in the headset: the one that was drawn, or
    /// else the play area's rectangle once the room is set up.  Empty
    /// without either.
    pub fn shown_boundary(&self) -> Vec<Vec2> {
        if self.chaperone.len() >= 3 {
            self.chaperone.clone()
        } else if self.is_room_scale() {
            self.play_area_corners().to_vec()
        } else {
            Vec::new()
        }
    }

    /// How large the shown boundary is; `None` without one.
    pub fn boundary_size(&self) -> Option<BoundarySize> {
        let corners = self.shown_boundary();
        if corners.len() < 3 {
            return None;
        }
        let min = corners.iter().copied().reduce(Vec2::min)?;
        let max = corners.iter().copied().reduce(Vec2::max)?;
        let edges = || corners.iter().zip(corners.iter().cycle().skip(1));
        let area = edges().map(|(a, b)| a.perp_dot(*b)).sum::<f32>().abs() / 2.0;
        let perimeter = edges().map(|(a, b)| a.distance(*b)).sum();
        Some(BoundarySize { width: max.x - min.x, depth: max.y - min.y, area, perimeter })
    }

    /// Width and depth of the shown boundary along the sides of the play
    /// area; `None` without one.
    pub fn boundary_extent(&self) -> Option<Vec2> {
        crate::rectangle::extent(&self.shown_boundary(), self.play_area_yaw).map(|(min, max)| max - min)
    }

    /// SteamVR's "Quick Calibrate": the headset lies on the floor in the
    /// middle of the space, facing the front.  The floor goes under it, the
    /// play area keeps its size around it, turned like it, and a drawn
    /// boundary is replaced by the play area's rectangle.  A stationary
    /// circle goes along as it is.  Without a play area a circle is made, as
    /// when only the floor is measured ([`RoomSetup::set_floor`]).  Returns
    /// false and changes nothing when the pose isn't usable.
    pub fn quick_calibrate(&mut self, head: &Pose) -> bool {
        if !head.result.is_valid() || !head.is_finite() {
            return false;
        }
        // Lying on its face the headset looks down; then its top points to
        // the front.
        let flat = |v: Vec3| Vec2::new(v.x, v.z);
        let forward = flat(head.orientation * Vec3::NEG_Z);
        let front = if forward.length() > 0.5 { forward } else { flat(head.orientation * Vec3::Y) };
        if front.length() < 1e-3 {
            return false;
        }
        let floor = head.position.y - HEADSET_ON_FLOOR_M;
        // Heading of -z around +y: yaw 0 faces -z.
        let yaw = (-front.x).atan2(-front.y);
        if !self.has_play_area() {
            return self.make_stationary(head.position, yaw, STATIONARY_RADIUS_M, floor, CalibrationQuality::Rough);
        }
        self.floor_height = Some(floor);
        if !self.move_circle(Some(flat(head.position)), yaw) {
            self.play_area_center = Vec3::new(head.position.x, self.play_area_center.y, head.position.z);
            self.play_area_yaw = yaw;
            self.chaperone.clear();
        }
        self.calibration_quality = CalibrationQuality::Rough;
        true
    }
}

/// Notices the headset leaving the boundary and coming back.
#[derive(Debug, Default)]
pub struct LeavingWatch {
    outside: bool,
}

/// What [`LeavingWatch::look`] noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crossing {
    /// The headset has just gone outside.
    Left,
    /// It has just come back inside.
    Returned,
}

impl LeavingWatch {
    /// Look at where the headset is now.  Without a boundary, or without a
    /// valid pose, nothing changes.
    pub fn look(&mut self, room: &RoomSetup, head: &Pose) -> Option<Crossing> {
        if !head.result.is_valid() || room.shown_boundary().len() < 3 {
            return None;
        }
        let distance = room.signed_distance(head.position);
        // `signed_distance` is negative inside.
        match (self.outside, distance) {
            (false, d) if d > LEAVING_MARGIN_M => {
                self.outside = true;
                Some(Crossing::Left)
            }
            (true, d) if d < -LEAVING_MARGIN_M => {
                self.outside = false;
                Some(Crossing::Returned)
            }
            _ => None,
        }
    }

    /// Whether the headset is outside at the moment.
    pub fn is_outside(&self) -> bool {
        self.outside
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;
    use openvrx_core::time::Timestamp;

    use super::*;

    fn pose(position: Vec3, orientation: Quat) -> Pose {
        Pose::stationary(position, orientation, Timestamp::ZERO).with_result(openvrx_core::pose::TrackingResult::Valid)
    }

    #[test]
    fn a_headset_on_the_floor_sets_floor_middle_and_front() {
        let mut room = RoomSetup { play_area_size: Vec2::new(3.0, 2.0), ..Default::default() };
        room.chaperone = vec![Vec2::new(-5.0, -5.0), Vec2::new(5.0, -5.0), Vec2::new(5.0, 5.0)];
        // Upright, turned to the left (looking along -x).
        let left = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(room.quick_calibrate(&pose(Vec3::new(1.0, 0.12, -0.5), left)));
        assert!((room.floor_height.unwrap() - (0.12 - HEADSET_ON_FLOOR_M)).abs() < 1e-6);
        assert_eq!(room.play_area_center, Vec3::new(1.0, 0.0, -0.5));
        assert!((room.play_area_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert_eq!(room.play_area_size, Vec2::new(3.0, 2.0), "the size stays");
        assert!(room.chaperone.is_empty() && room.calibration_quality == CalibrationQuality::Rough);
        // The standing origin now looks where the headset looked.
        let (_, rotation) = room.standing_origin();
        assert!((rotation * Vec3::NEG_Z - Vec3::NEG_X).length() < 1e-5);
    }

    #[test]
    fn without_a_play_area_a_circle_goes_around_the_headset() {
        let mut room = RoomSetup::default();
        let left = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(room.quick_calibrate(&pose(Vec3::new(1.0, 0.12, -0.5), left)));
        // The same as when only the floor is measured there.
        let mut measured = RoomSetup::default();
        let user = Some((Vec3::new(1.0, 1.7, -0.5), room.play_area_yaw));
        measured.set_floor(0.12 - HEADSET_ON_FLOOR_M, CalibrationQuality::Rough, user);
        assert_eq!(room, measured);
        assert!((room.stationary_radius().unwrap() - STATIONARY_RADIUS_M).abs() < 1e-4, "{room:?}");
        assert!((room.play_area_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }

    #[test]
    fn a_stationary_circle_stays_one_around_the_headset() {
        let mut room = RoomSetup::default();
        room.make_stationary(Vec3::ZERO, 0.0, 1.0, 0.3, CalibrationQuality::Good);
        let (size, area) = (room.shape_text(), room.play_area_size);
        let left = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(room.quick_calibrate(&pose(Vec3::new(1.0, 0.12, -0.5), left)));
        assert!((room.stationary_radius().unwrap() - 1.0).abs() < 1e-4, "{room:?}");
        assert_eq!((room.shape_text(), room.play_area_size), (size, area), "its size stays");
        assert_eq!((room.play_area_center, room.calibration_quality), (Vec3::new(1.0, 0.0, -0.5), CalibrationQuality::Rough));
        assert!((room.play_area_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert!((room.floor_height.unwrap() - (0.12 - HEADSET_ON_FLOOR_M)).abs() < 1e-6);
    }

    #[test]
    fn a_headset_lying_on_its_face_takes_its_top_as_the_front() {
        let mut room = RoomSetup::default();
        // Looking straight down, its top towards +x.
        let down = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let head = pose(Vec3::new(0.0, 0.05, 0.0), down);
        let top = head.orientation * Vec3::Y;
        assert!(room.quick_calibrate(&head));
        let (_, rotation) = room.standing_origin();
        let front = rotation * Vec3::NEG_Z;
        assert!((Vec2::new(front.x, front.z).normalize() - Vec2::new(top.x, top.z).normalize()).length() < 1e-4, "{front:?} {top:?}");
    }

    #[test]
    fn a_lost_headset_changes_nothing() {
        let mut room = RoomSetup::default();
        let mut lost = pose(Vec3::ONE, Quat::IDENTITY);
        lost.result = openvrx_core::pose::TrackingResult::Lost;
        assert!(!room.quick_calibrate(&lost));
        assert_eq!(room, RoomSetup::default());
    }

    #[test]
    fn the_size_of_an_l_shaped_room() {
        let mut room = RoomSetup::default();
        assert!(room.boundary_size().is_none(), "nothing set up");
        room.chaperone = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)].map(|(x, z)| Vec2::new(x, z)).to_vec();
        let size = room.boundary_size().unwrap();
        assert_eq!((size.width, size.depth, size.area, size.perimeter), (2.0, 2.0, 3.0, 8.0));
        room.chaperone.clear();
        room.floor_height = Some(0.0);
        room.play_area_size = Vec2::new(2.5, 1.5);
        let size = room.boundary_size().unwrap();
        assert!((size.area - 3.75).abs() < 1e-5 && (size.perimeter - 8.0).abs() < 1e-5);
    }

    #[test]
    fn leaving_and_coming_back_are_noticed_once_each() {
        let room = RoomSetup { play_area_size: Vec2::new(2.0, 2.0), floor_height: Some(0.0), ..Default::default() };
        let mut watch = LeavingWatch::default();
        let at = |x: f32| pose(Vec3::new(x, 1.6, 0.0), Quat::IDENTITY);
        assert_eq!(watch.look(&room, &at(0.0)), None);
        assert_eq!(watch.look(&room, &at(1.02)), None, "on the edge");
        assert_eq!(watch.look(&room, &at(1.2)), Some(Crossing::Left));
        assert_eq!(watch.look(&room, &at(1.5)), None);
        assert!(watch.is_outside());
        assert_eq!(watch.look(&room, &at(0.98)), None, "on the edge again");
        assert_eq!(watch.look(&room, &at(0.5)), Some(Crossing::Returned));
        // Without a room set up nothing is outside.
        let mut watch = LeavingWatch::default();
        assert_eq!(watch.look(&RoomSetup::default(), &at(9.0)), None);
    }
}
