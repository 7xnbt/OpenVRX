//! Room setup: the play area, the chaperone boundary and the standing/seated
//! origin.
//!
//! Everything here is pure geometry over the tracking space the lighthouse
//! tracker reports poses in, so it works with any tracking system: the room
//! setup captures where the floor is and how big the safe area is, and the
//! runtime uses it for boundary visualization, proximity warnings and origin
//! management.

use std::collections::VecDeque;

use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use openvrx_core::device::DeviceId;
use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

mod change;
mod drawing;
mod first_run;
mod floor_search;
mod headset_floor;
#[cfg(feature = "pictures")]
pub mod picture;
mod quick;
mod rectangle;
mod rooms;
mod stationary;
mod turns;
mod wizard;

pub use change::{length_text, size_text, MOST_CORNERS, TOO_CLOSE_TO_CENTER};
pub use drawing::{is_roomy, Drawing, Flaw, Step, Walls, ROOM_SCALE_M, SMALLEST_SIDE_M};
pub use first_run::{heading_of, headset_tracking, needs_setup, Ask, Asking, HeadsetTracking};
pub use floor_search::{FloorFlaw, FloorSearch, FloorStep, Lying};
pub use headset_floor::{Countdown, HeadsetFloor, HeadsetFloorStep};
pub use quick::{BoundarySize, Crossing, LeavingWatch, HEADSET_ON_FLOOR_M, LEAVING_MARGIN_M};
pub use rectangle::{largest_rectangle, Rectangle};
pub use rooms::{may_be_same_space, number_of_space, Rooms, Universe};
pub use stationary::{circle, STATIONARY_RADII_M, STATIONARY_RADIUS_M};
pub use turns::{set_up_there, Claim, SetupPlace, Told, Turns, SETUP_KEPT};
pub use wizard::{Here, Method, Need, Said, Seen, SpaceKind, Stage, Warning, Wizard, SIDES_M};

/// Which posture the user configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackingOriginMode {
    /// Seated: the origin sits at the user's head/eye position as calibrated.
    Seated,
    /// Standing: the origin sits on the floor under the calibrated position.
    Standing,
}

/// Calibration quality for the floor height estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalibrationQuality {
    /// No calibration has been performed.
    Uncalibrated,
    /// Floor height from a single measurement.
    Rough,
    /// Floor height from several averaged measurements.
    Good,
    /// Floor height is from a complete room setup.
    RoomScale,
}

/// The seated zero pose: where the user's head was when they last reset
/// their seated position (SteamVR's "Reset seated position").
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SeatedOrigin {
    /// Head position in tracking space.
    pub position: Vec3,
    /// Heading (rotation about +Y) the user faced, in radians.
    pub yaw: f32,
}

impl SeatedOrigin {
    /// The seated origin for a head pose: its position and its heading,
    /// ignoring pitch and roll.
    pub fn from_head(pose: &Pose) -> SeatedOrigin {
        let forward = pose.orientation * Vec3::NEG_Z;
        // Heading of -Z around +Y: yaw 0 faces -Z.
        let yaw = (-forward.x).atan2(-forward.z);
        SeatedOrigin { position: pose.position, yaw }
    }
}

/// The room: a play area rectangle plus a chaperone polygon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomSetup {
    /// Centre of the play area in tracking space (X, height, Z).
    #[serde(default)]
    pub play_area_center: Vec3,
    /// Size of the play area in metres (width along X, length along Z).
    #[serde(default = "default_play_area_size")]
    pub play_area_size: Vec2,
    /// Yaw of the play area around the tracking-space Y axis.
    #[serde(default)]
    pub play_area_yaw: f32,
    /// Calibrated floor height (Y of the floor) in tracking space.
    #[serde(default)]
    pub floor_height: Option<f32>,
    /// Chaperone boundary polygon (XZ plane), counter-clockwise.
    #[serde(default)]
    pub chaperone: Vec<Vec2>,
    /// Current tracking origin mode.
    #[serde(default = "default_mode")]
    pub origin_mode: TrackingOriginMode,
    /// Quality of the current calibration.
    #[serde(default = "default_quality")]
    pub calibration_quality: CalibrationQuality,
    /// Seated zero pose, set by "Reset seated position".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seated_origin: Option<SeatedOrigin>,
    /// The number of the tracking space it was measured in, for a room that
    /// comes from somewhere else, such as SteamVR.  While the space of the
    /// headset isn't known, only this tells where the room belongs
    /// ([`Rooms::enter`]).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rooms::number_as_text")]
    pub measured_in: Option<u64>,
}

fn default_play_area_size() -> Vec2 {
    Vec2::new(2.0, 2.0)
}
fn default_mode() -> TrackingOriginMode {
    TrackingOriginMode::Standing
}
fn default_quality() -> CalibrationQuality {
    CalibrationQuality::Uncalibrated
}

impl Default for RoomSetup {
    fn default() -> Self {
        Self {
            play_area_center: Vec3::new(0.0, 0.0, 0.0),
            play_area_size: default_play_area_size(),
            play_area_yaw: 0.0,
            floor_height: None,
            chaperone: Vec::new(),
            origin_mode: default_mode(),
            calibration_quality: default_quality(),
            seated_origin: None,
            measured_in: None,
        }
    }
}

impl RoomSetup {
    /// The play-area rectangle as four XZ corners (CCW).
    pub fn play_area_corners(&self) -> [Vec2; 4] {
        let half = self.play_area_size * 0.5;
        let yaw = Quat::from_rotation_y(self.play_area_yaw);
        let center = Vec2::new(self.play_area_center.x, self.play_area_center.z);
        let corners = [
            Vec2::new(-half.x, -half.y),
            Vec2::new(half.x, -half.y),
            Vec2::new(half.x, half.y),
            Vec2::new(-half.x, half.y),
        ];
        corners.map(|c| {
            let rotated = yaw * Vec3::new(c.x, 0.0, c.y);
            center + Vec2::new(rotated.x, rotated.z)
        })
    }

    /// True when a tracked XZ position is inside the play area.
    pub fn contains_xz(&self, position: Vec3) -> bool {
        if self.chaperone.len() >= 3 {
            return openvrx_core::math::point_in_polygon(
                Vec2::new(position.x, position.z),
                &self.chaperone,
            );
        }
        let corners = self.play_area_corners();
        openvrx_core::math::point_in_polygon(Vec2::new(position.x, position.z), &corners)
    }

    /// Signed distance to the boundary (negative inside), in metres.
    pub fn signed_distance(&self, position: Vec3) -> f32 {
        let point = Vec2::new(position.x, position.z);
        if self.chaperone.len() >= 3 {
            openvrx_core::math::signed_distance_to_polygon(point, &self.chaperone)
        } else {
            openvrx_core::math::signed_distance_to_polygon(point, &self.play_area_corners())
        }
    }

    /// Convert a tracking-space pose into the pose the applications see,
    /// applying the tracking origin (standing/seated) and the floor height.
    ///
    /// This is the single place where "where is the floor" is resolved, which
    /// is what keeps seated and standing modes consistent across applications.
    pub fn apply_origin(&self, pose: &Pose) -> Pose {
        let mut adjusted = *pose;
        let floor = self.floor_height.unwrap_or(0.0);
        match self.origin_mode {
            TrackingOriginMode::Standing => {
                adjusted.position.y -= floor;
            }
            TrackingOriginMode::Seated => match self.seated_origin {
                // Relative to the reset head pose: the user's reset position
                // is the origin and the heading they faced is -Z.
                Some(origin) => {
                    let unyaw = Quat::from_rotation_y(-origin.yaw);
                    adjusted.position = unyaw * (pose.position - origin.position);
                    adjusted.orientation = (unyaw * pose.orientation).normalize();
                }
                // Never reset: fall back to floor-relative heights.
                None => adjusted.position.y -= floor,
            },
        }
        adjusted
    }

    /// The standing origin in the tracking space: on the floor, in the centre
    /// of the play area and turned like it.
    pub fn standing_origin(&self) -> (Vec3, Quat) {
        let center = Vec3::new(self.play_area_center.x, self.floor_height.unwrap_or(0.0), self.play_area_center.z);
        (center, Quat::from_rotation_y(self.play_area_yaw))
    }

    /// The seated origin in the tracking space.  Until the user sets one, it
    /// is at the eyes of somebody sitting in the centre of the play area.
    pub fn seated_origin_pose(&self) -> (Vec3, Quat) {
        match self.seated_origin {
            Some(origin) => (origin.position, Quat::from_rotation_y(origin.yaw)),
            None => {
                let (center, rotation) = self.standing_origin();
                (center + Vec3::Y * SEATED_EYE_HEIGHT_M, rotation)
            }
        }
    }

    /// True when the room setup is usable for room-scale applications.
    pub fn is_room_scale(&self) -> bool {
        self.floor_height.is_some() && self.play_area_size.length() > 0.1
    }

    /// Put the standing origin on the floor under `position`, turned by
    /// `yaw`.  Walls don't move with it: the boundary stays where it is, and
    /// the play area becomes the largest one around the new origin that fits
    /// into it.
    pub fn move_standing_origin(&mut self, position: Vec3, yaw: f32) {
        if self.chaperone.len() < 3 && self.is_room_scale() {
            self.chaperone = self.play_area_corners().to_vec();
        }
        self.play_area_center = Vec3::new(position.x, self.play_area_center.y, position.z);
        self.play_area_yaw = yaw;
        if self.chaperone.len() >= 3 {
            self.play_area_size = self.largest_play_area();
        }
    }

    /// Size of the largest play area around its centre that stays within the
    /// boundary; zero when the centre is outside.
    fn largest_play_area(&self) -> Vec2 {
        let center = Vec2::new(self.play_area_center.x, self.play_area_center.z);
        let seen: Vec<Vec2> = self.chaperone.iter().map(|corner| rectangle::turned(*corner - center, -self.play_area_yaw)).collect();
        rectangle::largest_around_origin(&seen)
    }
}

/// Height of the eyes of somebody who sits, above the floor.
pub const SEATED_EYE_HEIGHT_M: f32 = 1.2;

/// Distance a device may approach the boundary before a warning fires.
pub const PROXIMITY_WARNING_M: f32 = 0.25;

/// Monitors tracked devices against the boundary and emits breach warnings.
#[derive(Debug)]
pub struct BoundaryMonitor {
    setup: RoomSetup,
    /// Devices already inside the warning radius (avoid repeat events).
    inside: VecDeque<DeviceId>,
}

impl BoundaryMonitor {
    /// Create a monitor for a room setup.
    pub fn new(setup: RoomSetup) -> Self {
        Self {
            setup,
            inside: VecDeque::new(),
        }
    }

    /// Replace the room setup (user ran room setup again).
    pub fn set_setup(&mut self, setup: RoomSetup) {
        self.setup = setup;
        self.inside.clear();
    }

    /// Current setup.
    pub fn setup(&self) -> &RoomSetup {
        &self.setup
    }

    /// Evaluate one device pose.  Returns `Some(distance)` when the device
    /// has come within [`PROXIMITY_WARNING_M`] of the boundary, once until it
    /// has been away from it.  Without a boundary nothing comes close to it.
    pub fn evaluate(&mut self, device: DeviceId, pose: &Pose) -> Option<f32> {
        if !pose.result.is_valid() || self.setup.shown_boundary().is_empty() {
            self.inside.retain(|d| *d != device);
            return None;
        }
        let distance = self.setup.signed_distance(pose.position);
        // `signed_distance` is negative inside the boundary, so proximity to
        // the boundary is |distance|; the centre of a room is metres away.
        if distance.abs() < PROXIMITY_WARNING_M {
            if self.inside.contains(&device) {
                return None;
            }
            self.inside.push_back(device);
            tracing::debug!(device = device.0, distance, "device approaching the boundary");
            Some(distance)
        } else {
            self.inside.retain(|d| *d != device);
            None
        }
    }
}

/// Floor calibration: average head/controller heights while the user stands
/// still.  OpenVRX does the same thing SteamVR's floor calibration does.
#[derive(Debug, Clone)]
pub struct FloorCalibrator {
    /// Samples of tracking-space Y while the device was still.
    samples: Vec<f32>,
    /// Maximum samples to average.
    max_samples: usize,
    /// Window (seconds) over which samples are collected.
    window_secs: f32,
    first: Option<Timestamp>,
    last: Option<Timestamp>,
}

impl Default for FloorCalibrator {
    fn default() -> Self {
        Self::new(64, 2.0)
    }
}

impl FloorCalibrator {
    /// Create a calibrator.
    pub fn new(max_samples: usize, window_secs: f32) -> Self {
        Self {
            samples: Vec::with_capacity(max_samples),
            max_samples,
            window_secs,
            first: None,
            last: None,
        }
    }

    /// Add a sample of a tracked device's height.  The device must be at rest;
    /// callers check the pose velocity first.
    pub fn push(&mut self, pose: &Pose, now: Timestamp) {
        if !pose.result.is_valid() {
            return;
        }
        if self.first.is_none() {
            self.first = Some(now);
        }
        self.last = Some(now);
        self.samples.push(pose.position.y);
        if self.samples.len() > self.max_samples {
            self.samples.remove(0);
        }
    }

    /// True when enough samples were collected over the configured window.
    pub fn is_complete(&self) -> bool {
        match (self.first, self.last) {
            (Some(first), Some(last)) => {
                last.duration_since(first).as_secs_f32() >= self.window_secs
                    && self.samples.len() >= 8
            }
            _ => false,
        }
    }

    /// Current floor-height estimate (mean of the samples) and its spread.
    pub fn estimate(&self) -> Option<(f32, f32)> {
        if self.samples.len() < 4 {
            return None;
        }
        let mean = self.samples.iter().sum::<f32>() / self.samples.len() as f32;
        let variance = self
            .samples
            .iter()
            .map(|s| (s - mean) * (s - mean))
            .sum::<f32>()
            / self.samples.len() as f32;
        Some((mean, variance.sqrt()))
    }

    /// Discard all samples.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.first = None;
        self.last = None;
    }
}

/// Result of a capture workflow: the calibrated room written into a setup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureProgress {
    /// 0..1 fraction of the capture that completed.
    pub fraction: f32,
    /// True when the capture is finished and the setup can be finalized.
    pub complete: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> RoomSetup {
        RoomSetup {
            play_area_center: Vec3::new(0.0, 0.0, 0.0),
            play_area_size: Vec2::new(2.0, 3.0),
            floor_height: Some(0.0),
            ..Default::default()
        }
    }

    #[test]
    fn play_area_contains_and_distances() {
        let room = room();
        assert!(room.contains_xz(Vec3::new(0.5, 1.6, 0.5)));
        assert!(!room.contains_xz(Vec3::new(5.0, 1.6, 0.0)));
        assert!((room.signed_distance(Vec3::new(0.5, 0.0, -1.49)) - 0.01).abs() < 0.02);
        assert!((room.signed_distance(Vec3::new(0.0, 0.0, 0.0)) + 1.0).abs() < 0.01);
    }

    #[test]
    fn origins_shift_height_by_the_floor() {
        let mut room = room();
        room.floor_height = Some(1.2);
        room.origin_mode = TrackingOriginMode::Standing;
        let pose = Pose::identity_valid();
        let adjusted = room.apply_origin(&pose);
        assert_eq!(adjusted.position.y, -1.2);
    }

    #[test]
    fn seated_origin_recenters_position_and_heading() {
        let mut room = room();
        room.origin_mode = TrackingOriginMode::Seated;
        // Head at (1, 1.2, 2), turned 90 degrees left (facing -X).
        let mut head = Pose::identity_valid();
        head.position = Vec3::new(1.0, 1.2, 2.0);
        head.orientation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let origin = SeatedOrigin::from_head(&head);
        assert!((origin.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        room.seated_origin = Some(origin);
        // The head itself maps to the origin, facing -Z.
        let at_origin = room.apply_origin(&head);
        assert!(at_origin.position.length() < 1e-5);
        let forward = at_origin.orientation * Vec3::NEG_Z;
        assert!((forward - Vec3::NEG_Z).length() < 1e-5, "{forward:?}");
        // A point 1 m in front of the user (along -X in tracking space) is
        // 1 m along -Z in seated space.
        let mut ahead = head;
        ahead.position = head.position + Vec3::new(-1.0, 0.0, 0.0);
        let p = room.apply_origin(&ahead).position;
        assert!((p - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5, "{p:?}");
    }

    #[test]
    fn walls_stay_when_the_standing_origin_moves() {
        let mut room = RoomSetup { play_area_size: Vec2::new(4.0, 3.0), floor_height: Some(0.1), ..Default::default() };
        let walls = room.play_area_corners();
        let wall_distance = room.signed_distance(Vec3::new(1.5, 0.0, 0.0));

        // Half a metre from the right wall, turned towards it.
        let right = -std::f32::consts::FRAC_PI_2;
        room.move_standing_origin(Vec3::new(1.5, 1.7, 0.0), right);
        let (origin, rotation) = room.standing_origin();
        assert_eq!(origin, Vec3::new(1.5, 0.1, 0.0));
        assert!((rotation * Vec3::NEG_Z - Vec3::X).length() < 1e-5);
        assert_eq!(room.chaperone, walls);
        assert!((room.signed_distance(Vec3::new(1.5, 0.0, 0.0)) - wall_distance).abs() < 1e-5);
        assert!(room.play_area_corners().iter().all(|c| room.signed_distance(Vec3::new(c.x, 0.0, c.y)) < 1e-4), "{room:?}");
        assert!((room.play_area_size.y - 1.0).abs() < 1e-4, "half a metre to the wall on each side: {:?}", room.play_area_size);

        // Back in the middle everything is as it was.
        room.move_standing_origin(Vec3::new(0.0, 1.7, 0.0), 0.0);
        assert!((room.play_area_size - Vec2::new(4.0, 3.0)).length() < 1e-4, "{:?}", room.play_area_size);

        // Outside there is nowhere to play, but the walls are still known.
        room.move_standing_origin(Vec3::new(9.0, 1.7, 0.0), 0.0);
        assert_eq!(room.play_area_size, Vec2::ZERO);
        assert_eq!(room.chaperone, walls);
    }

    #[test]
    fn a_play_area_stays_out_of_a_corner_that_sticks_in() {
        // An L: the upper right quarter of a 4 x 4 m room is missing.
        let corners = [(-2.0, -2.0), (0.5, -2.0), (0.5, -0.5), (2.0, -0.5), (2.0, 2.0), (-2.0, 2.0)];
        let mut room = RoomSetup { floor_height: Some(0.0), ..Default::default() };
        room.chaperone = corners.iter().map(|(x, z)| Vec2::new(*x, *z)).collect();
        room.move_standing_origin(Vec3::ZERO, 0.0);
        assert!((room.play_area_size.x * room.play_area_size.y - 4.0).abs() < 1e-3, "{:?}", room.play_area_size);
        assert!(room.play_area_fits(), "{room:?}");
    }

    #[test]
    fn boundary_monitor_warns_once_per_device() {
        let room = room();
        let mut monitor = BoundaryMonitor::new(room);
        let mut near = Pose::identity_valid();
        near.position = Vec3::new(0.9, 1.6, 0.0);
        assert!(monitor.evaluate(DeviceId(1), &near).is_some());
        // Second evaluation of the same device must not re-announce.
        assert!(monitor.evaluate(DeviceId(1), &near).is_none());
        let far = Pose::identity_valid();
        assert!(monitor.evaluate(DeviceId(1), &far).is_none());
        // After leaving, the next approach warns again.
        assert!(monitor.evaluate(DeviceId(1), &near).is_some());
        // Nobody can come close to a boundary that was never set up.
        let mut nowhere = BoundaryMonitor::new(RoomSetup::default());
        assert!(nowhere.evaluate(DeviceId(1), &near).is_none());
    }

    #[test]
    fn floor_calibration_averages_still_samples() {
        let mut calibrator = FloorCalibrator::new(64, 1.0);
        let mut pose = Pose::identity_valid();
        pose.position.y = 1.4;
        for i in 0..48 {
            pose.timestamp = Timestamp::from_ns(i * 25_000_000);
            calibrator.push(&pose, pose.timestamp);
        }
        assert!(calibrator.is_complete());
        let (estimate, spread) = calibrator.estimate().unwrap();
        assert!((estimate - 1.4).abs() < 1e-6);
        assert!(spread < 1e-6);
        calibrator.reset();
        assert!(calibrator.estimate().is_none());
    }

    #[test]
    fn room_setup_serialization_round_trips() {
        let mut room = room();
        room.calibration_quality = CalibrationQuality::RoomScale;
        room.chaperone = vec![
            Vec2::new(-1.0, -1.5),
            Vec2::new(1.0, -1.5),
            Vec2::new(1.0, 1.5),
            Vec2::new(-1.0, 1.5),
        ];
        let json = serde_json::to_string(&room).unwrap();
        let decoded: RoomSetup = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, room);
        assert!(decoded.is_room_scale());
    }

    #[test]
    fn lost_poses_do_not_trigger_warnings() {
        let room = room();
        let mut monitor = BoundaryMonitor::new(room);
        let mut lost = Pose::identity_valid();
        lost.result = openvrx_core::pose::TrackingResult::Lost;
        lost.position = Vec3::new(10.0, 10.0, 10.0);
        assert!(monitor.evaluate(DeviceId(7), &lost).is_none());
    }
}