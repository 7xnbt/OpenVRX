//! The first start: OpenVRX asks for a play area until there is one.
//!
//! Whether a play area exists is read from the saved room, not from a flag
//! of its own: a room whose file is missing, or can't be read, has neither a
//! floor nor a boundary, and is asked for again.  The PC app and the
//! dashboard in the headset both use [`Asking`] to decide when to show the
//! room setup.
//!
//! "Standing only" is SteamVR's quick setup for people who don't walk
//! around: the floor is measured, and a small square around the user
//! becomes the play area.

use glam::{Vec2, Vec3};

use openvrx_core::pose::Pose;

use crate::{CalibrationQuality, RoomSetup, SeatedOrigin};

/// Side of the square play area of a standing-only setup, in metres: room
/// for the arms around somebody who stays on the spot.
pub const STATIONARY_SIZE_M: f32 = 1.5;

impl RoomSetup {
    /// Whether a play area was ever set up: the floor was found, or a
    /// boundary was drawn.
    pub fn has_play_area(&self) -> bool {
        self.floor_height.is_some() || self.chaperone.len() >= 3
    }

    /// Standing only: the floor at `floor`, and a square of
    /// [`STATIONARY_SIZE_M`] on it around `center` (only x and z count),
    /// its front at `yaw` (0 faces -z).  A drawn boundary is replaced by
    /// the square.  Returns false and changes nothing when a number isn't
    /// usable.
    pub fn make_stationary(&mut self, center: Vec3, yaw: f32, floor: f32, quality: CalibrationQuality) -> bool {
        if !center.is_finite() || !yaw.is_finite() || !floor.is_finite() {
            return false;
        }
        self.floor_height = Some(floor);
        self.play_area_center = Vec3::new(center.x, self.play_area_center.y, center.z);
        self.play_area_yaw = yaw;
        self.play_area_size = Vec2::splat(STATIONARY_SIZE_M);
        self.chaperone.clear();
        self.calibration_quality = quality;
        true
    }

    /// Standing only with the headset lying on the floor, as in
    /// [`RoomSetup::quick_calibrate`], with the small square around it.
    pub fn quick_stationary(&mut self, head: &Pose) -> bool {
        let mut room = self.clone();
        if !room.quick_calibrate(head) {
            return false;
        }
        room.play_area_size = Vec2::splat(STATIONARY_SIZE_M);
        *self = room;
        true
    }
}

/// The way a tracked head faces, as a play area's yaw (0 faces -z).
pub fn heading_of(head: &Pose) -> f32 {
    SeatedOrigin::from_head(head).yaw
}

/// Whether the user has to set up a play area.  `None` while the room
/// isn't known (the runtime doesn't run, or hasn't told yet): then nobody
/// can tell, and nothing is asked.
pub fn needs_setup(room: Option<&RoomSetup>) -> bool {
    room.is_some_and(|room| !room.has_play_area())
}

/// What [`Asking::step`] wants done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Nothing.
    Nothing,
    /// Show the room setup (or bring it to the front).
    Show,
    /// The room setup was closed and there is still no play area: tell the
    /// user that it is missing and that they will be asked again.
    Closed,
}

/// Decides when to show the room setup while there is no play area.
///
/// It is shown when the room becomes known without a play area (OpenVRX or
/// its runtime started), when the play area is gone because another headset or
/// other base stations are there, and again whenever the headset appears, so
/// the user is asked until a play area exists.  Closing it without one is
/// reported, never ignored.
#[derive(Debug, Clone)]
pub struct Asking {
    /// Only ask while the headset is there.
    needs_headset: bool,
    /// The room was known at the last step.
    known: bool,
    /// It had a play area.
    had: bool,
    /// The headset was there at the last step.
    headset: bool,
    /// The room setup was shown at the last step.
    showing: bool,
}

impl Asking {
    /// `needs_headset`: ask only while a headset is there (the dashboard in
    /// the headset, or the PC app when it was started in the background).
    pub fn new(needs_headset: bool) -> Self {
        Self { needs_headset, known: false, had: false, headset: false, showing: false }
    }

    /// Look at the room now.  `headset`: a headset is there (connected, or
    /// worn).  `showing`: the room setup is shown.
    pub fn step(&mut self, room: Option<&RoomSetup>, headset: bool, showing: bool) -> Ask {
        let headset_came = headset && !self.headset;
        self.headset = headset;
        let Some(room) = room else {
            (self.known, self.showing) = (false, false);
            return Ask::Nothing;
        };
        let fresh = !std::mem::replace(&mut self.known, true);
        let gone = std::mem::replace(&mut self.had, room.has_play_area()) && !self.had;
        if self.had {
            self.showing = false;
            return Ask::Nothing;
        }
        let closed = std::mem::replace(&mut self.showing, showing) && !showing;
        if closed {
            return Ask::Closed;
        }
        let ready = headset || !self.needs_headset;
        if (fresh || gone || headset_came) && ready {
            return Ask::Show;
        }
        Ask::Nothing
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;
    use openvrx_core::pose::TrackingResult;
    use openvrx_core::time::Timestamp;

    use super::*;

    fn pose(position: Vec3, orientation: Quat) -> Pose {
        Pose::stationary(position, orientation, Timestamp::ZERO).with_result(TrackingResult::Valid)
    }

    fn set_up() -> RoomSetup {
        RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() }
    }

    #[test]
    fn a_room_that_was_never_set_up_has_no_play_area() {
        assert!(!RoomSetup::default().has_play_area());
        assert!(needs_setup(Some(&RoomSetup::default())));
        assert!(!needs_setup(None), "unknown is not missing");
        // Only moving the rectangle around doesn't make one.
        let moved = RoomSetup { play_area_size: Vec2::new(3.0, 3.0), play_area_yaw: 1.0, ..RoomSetup::default() };
        assert!(needs_setup(Some(&moved)));
        // A floor, or drawn walls, do.
        assert!(!needs_setup(Some(&set_up())));
        let walls = RoomSetup { chaperone: vec![Vec2::ZERO, Vec2::X, Vec2::ONE], ..RoomSetup::default() };
        assert!(walls.has_play_area());
        let two = RoomSetup { chaperone: vec![Vec2::ZERO, Vec2::X], ..RoomSetup::default() };
        assert!(!two.has_play_area(), "two points are no boundary");
    }

    #[test]
    fn standing_only_is_a_small_square_around_the_user() {
        let mut room = RoomSetup { play_area_size: Vec2::new(4.0, 3.0), ..RoomSetup::default() };
        room.chaperone = vec![Vec2::new(-3.0, -3.0), Vec2::new(3.0, -3.0), Vec2::new(0.0, 3.0)];
        let head = pose(Vec3::new(0.4, 1.7, -0.2), Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let yaw = heading_of(&head);
        assert!((yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert!(room.make_stationary(head.position, yaw, -0.03, CalibrationQuality::Good));
        assert_eq!(room.floor_height, Some(-0.03));
        assert_eq!(room.play_area_center, Vec3::new(0.4, 0.0, -0.2), "on the spot, not at the head's height");
        assert_eq!(room.play_area_size, Vec2::splat(STATIONARY_SIZE_M));
        assert!(room.chaperone.is_empty(), "the walls are the square's");
        assert_eq!(room.calibration_quality, CalibrationQuality::Good);
        assert!(room.has_play_area() && room.is_room_scale());
        // The square is what the headset shows, and the user is inside it.
        let size = room.boundary_size().unwrap();
        assert!((size.area - STATIONARY_SIZE_M * STATIONARY_SIZE_M).abs() < 1e-4);
        assert!(room.contains_xz(head.position));
        assert!(!room.contains_xz(head.position + Vec3::X * STATIONARY_SIZE_M));
        // The standing origin looks where the head looked.
        let (origin, rotation) = room.standing_origin();
        assert_eq!(origin, Vec3::new(0.4, -0.03, -0.2));
        assert!((rotation * Vec3::NEG_Z - Vec3::NEG_X).length() < 1e-5);
    }

    #[test]
    fn standing_only_refuses_numbers_that_arent() {
        let mut room = RoomSetup::default();
        assert!(!room.make_stationary(Vec3::new(f32::NAN, 0.0, 0.0), 0.0, 0.0, CalibrationQuality::Good));
        assert!(!room.make_stationary(Vec3::ZERO, 0.0, f32::INFINITY, CalibrationQuality::Good));
        assert_eq!(room, RoomSetup::default());
    }

    #[test]
    fn standing_only_with_the_headset_on_the_floor() {
        let mut room = RoomSetup { play_area_size: Vec2::new(4.0, 3.0), ..RoomSetup::default() };
        assert!(room.quick_stationary(&pose(Vec3::new(1.0, 0.1, 2.0), Quat::IDENTITY)));
        assert!((room.floor_height.unwrap() - (0.1 - crate::HEADSET_ON_FLOOR_M)).abs() < 1e-6);
        assert_eq!(room.play_area_size, Vec2::splat(STATIONARY_SIZE_M));
        assert_eq!(room.calibration_quality, CalibrationQuality::Rough);
        assert!(!needs_setup(Some(&room)));
        // A lost headset changes nothing, the size included.
        let mut lost = pose(Vec3::ONE, Quat::IDENTITY);
        lost.result = TrackingResult::Lost;
        let mut untouched = RoomSetup { play_area_size: Vec2::new(4.0, 3.0), ..RoomSetup::default() };
        assert!(!untouched.quick_stationary(&lost));
        assert_eq!(untouched.play_area_size, Vec2::new(4.0, 3.0));
    }

    #[test]
    fn the_pc_app_asks_at_once_and_again_when_the_headset_comes() {
        let empty = RoomSetup::default();
        let mut asking = Asking::new(false);
        // Nothing is known while the runtime doesn't run.
        assert_eq!(asking.step(None, false, false), Ask::Nothing);
        // Then the room is known, without a play area: show it, even without
        // a headset (the window says what is needed).
        assert_eq!(asking.step(Some(&empty), false, false), Ask::Show);
        assert_eq!(asking.step(Some(&empty), false, true), Ask::Nothing, "it is shown");
        assert_eq!(asking.step(Some(&empty), false, true), Ask::Nothing);
        // Closed without a play area: the user is told.
        assert_eq!(asking.step(Some(&empty), false, false), Ask::Closed);
        assert_eq!(asking.step(Some(&empty), false, false), Ask::Nothing, "once");
        // The headset is connected: ask again.
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Show);
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Nothing);
        // The runtime starts again: ask again.
        assert_eq!(asking.step(None, true, false), Ask::Nothing);
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Show);
    }

    #[test]
    fn nothing_is_asked_once_there_is_a_play_area() {
        let mut asking = Asking::new(false);
        assert_eq!(asking.step(Some(&set_up()), true, false), Ask::Nothing);
        let mut asking = Asking::new(false);
        assert_eq!(asking.step(Some(&RoomSetup::default()), true, false), Ask::Show);
        assert_eq!(asking.step(Some(&RoomSetup::default()), true, true), Ask::Nothing);
        // Set up while it is shown, then closed: nothing to tell.
        assert_eq!(asking.step(Some(&set_up()), true, true), Ask::Nothing);
        assert_eq!(asking.step(Some(&set_up()), true, false), Ask::Nothing);
        assert_eq!(asking.step(Some(&set_up()), false, false), Ask::Nothing);
        assert_eq!(asking.step(Some(&set_up()), true, false), Ask::Nothing);
    }

    #[test]
    fn it_asks_when_other_base_stations_or_another_headset_have_no_play_area() {
        for needs_headset in [false, true] {
            let mut asking = Asking::new(needs_headset);
            assert_eq!(asking.step(Some(&set_up()), true, false), Ask::Nothing);
            assert_eq!(asking.step(Some(&RoomSetup::default()), true, false), Ask::Show);
            assert_eq!(asking.step(Some(&RoomSetup::default()), true, true), Ask::Nothing);
            // Back at the first ones, whose play area is known.
            assert_eq!(asking.step(Some(&set_up()), true, true), Ask::Nothing);
        }
    }

    #[test]
    fn the_headset_asks_only_while_it_is_worn() {
        let empty = RoomSetup::default();
        let mut asking = Asking::new(true);
        assert_eq!(asking.step(Some(&empty), false, false), Ask::Nothing, "nobody would see it");
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Show, "put on");
        assert_eq!(asking.step(Some(&empty), true, true), Ask::Nothing);
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Closed);
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Nothing, "not over and over");
        assert_eq!(asking.step(Some(&empty), false, false), Ask::Nothing, "taken off");
        assert_eq!(asking.step(Some(&empty), true, false), Ask::Show, "put on again");
        // Already open when it is worn: shown there.
        let mut asking = Asking::new(true);
        assert_eq!(asking.step(Some(&empty), true, true), Ask::Show);
    }
}
