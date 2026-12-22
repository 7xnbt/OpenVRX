//! `IVRChaperone`: the play area and its boundary.
//!
//! OpenVR calls the rectangle in the middle of the room the *play area*, and
//! the walls around everything, whatever shape they have, the *collision
//! bounds*.  Both are told relative to the standing origin.

use std::sync::Arc;
use std::time::Duration;

use glam::{Quat, Vec3};
use openvrx_ipc::session::{AppRequest, AppResponse, RoomDetail, RoomOrigin};
use openvrx_ipc::shared::Placement;

use super::settings;
use crate::abi::{error_codes, method, Method, Out};
use crate::program::{Known, Program};
use crate::types::{Color, Quad, Vector3};

/// The methods.
pub const METHODS: &[Method] = &[
    method("GetCalibrationState", get_calibration_state),
    method("GetPlayAreaSize", get_play_area_size),
    method("GetPlayAreaRect", get_play_area_rect),
    method("ReloadInfo", reload_info),
    method("SetSceneColor", set_scene_color),
    method("GetBoundsColor", get_bounds_color),
    method("AreBoundsVisible", are_bounds_visible),
    method("ForceBoundsVisible", force_bounds_visible),
    method("ResetZeroPose", reset_zero_pose),
];

error_codes! {
    /// How well the room is known (`ChaperoneCalibrationState`).
    pub struct CalibrationState, failed = ERROR {
        /// It was set up.
        OK = 1,
        /// Something is wrong.
        ERROR = 200,
        /// Nobody has set it up yet.
        PLAY_AREA_INVALID = 203,
    }
}

/// How long the room is the same without anything happening.
const ROOM_IS_KNOWN_FOR: Duration = Duration::from_secs(1);
/// The play area of people who only stand.  OpenVR has no word for that, and
/// programs expect a size, so SteamVR gives them a square metre too.
const STANDING_ONLY: f32 = 1.0;
/// Corners this close to where they should be, in metres, are there.
const SAME: f32 = 0.01;

/// What has to be remembered.
#[derive(Debug, Default)]
pub struct State {
    room: Known<Arc<RoomDetail>>,
}

/// The room as a program sees it, with its world scale.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Room {
    /// Somebody has set it up.
    pub calibrated: bool,
    /// The standing origin in the tracking space.
    pub standing: Placement,
    /// The seated origin in the tracking space.
    pub seated: Placement,
    /// Width and depth of the play area.
    pub play_area: [f32; 2],
    /// Corners of the boundary as x and z from the standing origin.
    pub corners: Vec<[f32; 2]>,
}

impl Room {
    pub(super) fn of(detail: &RoomDetail, scale: f32) -> Self {
        let placed = |position: Vec3, origin: &RoomOrigin| Placement::new(position, Quat::from_rotation_y(origin.yaw));
        // Everything is larger or smaller as seen from the standing origin,
        // which itself stays where it is; see `openvrx_client::space`.
        let (standing, seated) = (Vec3::from(detail.standing.position), Vec3::from(detail.seated.position));
        let only_standing = detail.calibrated && detail.play_area.contains(&0.0);
        let play_area = if only_standing { [STANDING_ONLY; 2] } else { detail.play_area }.map(|length| length * scale);
        Self {
            calibrated: detail.calibrated,
            standing: placed(standing, &detail.standing),
            seated: placed(standing + (seated - standing) * scale, &detail.seated),
            play_area,
            corners: match detail.boundary.as_slice() {
                [] if only_standing => edge(play_area),
                boundary => boundary.iter().map(|corner| corner.map(|v| v * scale)).collect(),
            },
        }
    }

    /// What it really is, for the runtime.  `live` is the room in force.
    pub(super) fn detail(&self, live: &RoomDetail, scale: f32) -> RoomDetail {
        let origin = |position: Vec3, place: &Placement| RoomOrigin { position: position.to_array(), yaw: heading(place) };
        let standing = self.standing.translation();
        let mut detail = RoomDetail {
            calibrated: self.calibrated,
            standing: origin(standing, &self.standing),
            seated: origin(standing + (self.seated.translation() - standing) / scale, &self.seated),
            play_area: self.play_area.map(|length| length / scale),
            boundary: self.corners.iter().map(|corner| corner.map(|v| v / scale)).collect(),
        };
        // Tools that move the room hand back the square metre they were
        // given.  There still is no play area then.
        if live.play_area.contains(&0.0) && is_square(&edge(detail.play_area), STANDING_ONLY) {
            detail.play_area = [0.0; 2];
            if live.boundary.is_empty() && is_square(&detail.boundary, STANDING_ONLY) {
                detail.boundary.clear();
            }
        }
        detail
    }
}

/// The rotation about the y axis in radians.
pub(super) fn heading(place: &Placement) -> f32 {
    let forward = place.rotation() * Vec3::Z;
    forward.x.atan2(forward.z)
}

/// The corners of a rectangle around the origin, in the order SteamVR has
/// them.
fn edge([width, depth]: [f32; 2]) -> Vec<[f32; 2]> {
    let (x, z) = (width / 2.0, depth / 2.0);
    vec![[-x, -z], [-x, z], [x, z], [x, -z]]
}

/// Whether these are the corners of a square, wherever it is.
fn is_square(corners: &[[f32; 2]], side: f32) -> bool {
    let length = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let [a, b, c, d] = corners else { return false };
    let sides = [length(*a, *b), length(*b, *c), length(*c, *d), length(*d, *a)];
    sides.iter().all(|l| (l - side).abs() < SAME) && (length(*a, *c) - side * std::f32::consts::SQRT_2).abs() < SAME
}

/// The room in force, as it really is.
pub(super) fn live(program: &Program) -> Option<Arc<RoomDetail>> {
    program.states.chaperone.room.get(program.link(), ROOM_IS_KNOWN_FOR, || match program.link().app(AppRequest::GetRoom) {
        Ok(AppResponse::Room { room }) => Some(Arc::new(room)),
        other => {
            tracing::warn!(?other, "the runtime doesn't describe the room");
            None
        }
    })
}

/// The room in force, as the program is to see it.
pub(super) fn seen(program: &Program) -> Option<Room> {
    live(program).map(|detail| Room::of(&detail, program.tracking().scale()))
}

pub(super) fn write_size(room: Option<Room>, x: Out<f32>, z: Out<f32>) -> bool {
    let room = room.filter(|room| room.calibrated);
    let [width, depth] = room.as_ref().map_or([0.0; 2], |room| room.play_area);
    x.write(width);
    z.write(depth);
    room.is_some()
}

pub(super) fn write_rect(room: Option<Room>, rect: Out<Quad>) -> bool {
    let Some(room) = room.filter(|room| room.calibrated) else { return false };
    let [x, z] = room.play_area.map(|length| length / 2.0);
    rect.write(Quad([[x, -z], [-x, -z], [-x, z], [x, z]].map(|[x, z]| Vector3([x, 0.0, z]))));
    true
}

fn get_calibration_state(program: &Program) -> CalibrationState {
    match seen(program) {
        Some(room) if room.calibrated => CalibrationState::OK,
        Some(_) => CalibrationState::PLAY_AREA_INVALID,
        None => CalibrationState::ERROR,
    }
}

fn get_play_area_size(program: &Program, x: Out<f32>, z: Out<f32>) -> bool {
    write_size(seen(program), x, z)
}

fn get_play_area_rect(program: &Program, rect: Out<Quad>) -> bool {
    write_rect(seen(program), rect)
}

/// The answers always are those of the moment.
fn reload_info(_: &Program) {}

/// A hint at how bright the world is, for boundaries that adapt to it.  The
/// colour of this one is the user's.
fn set_scene_color(_: &Program, _: Color) {}

/// The boundary's colour, for programs that want to draw something like it.
/// Its opacity is that of this moment, and nobody says when the boundary is
/// visible: as with SteamVR, it is 0.
fn get_bounds_color(program: &Program, colors: Out<Color>, count: i32, _fade_distance: f32, camera: Out<Color>) {
    let channel = |name: char, otherwise: f32| {
        let set = settings::number(program, "collisionBounds", &format!("CollisionBoundsColorGamma{name}"));
        (set.unwrap_or(otherwise) / 255.0).clamp(0.0, 1.0).powf(2.2)
    };
    // SteamVR's own colour, where nothing is set.
    let color = Color([channel('R', 0.0), channel('G', 255.0), channel('B', 255.0), 0.0]);
    let count = usize::try_from(count).unwrap_or(0);
    colors.write_all(std::iter::repeat_n(color, count), count);
    camera.write(Color([1.0, 1.0, 1.0, 0.0]));
}

fn are_bounds_visible(_: &Program) -> bool {
    false
}

fn force_bounds_visible(_: &Program, force: bool) {
    tracing::debug!(force, "the program wants the boundary shown all the time, which OpenVRX can't do yet");
}

fn reset_zero_pose(program: &Program, origin: i32) {
    let request = match origin {
        0 => AppRequest::ResetSeatedOrigin,
        1 => AppRequest::ResetStandingOrigin,
        // The tracking system's own origin is where it is.
        _ => return,
    };
    if let Err(error) = program.link().tell(request) {
        tracing::warn!(origin, "the origin can't be reset: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> RoomDetail {
        RoomDetail {
            calibrated: true,
            standing: RoomOrigin { position: [1.0, -0.5, 2.0], yaw: 0.5 },
            seated: RoomOrigin { position: [1.0, 0.75, 1.0], yaw: -2.0 },
            play_area: [3.0, 2.0],
            boundary: vec![[-2.0, -1.0], [-1.5, 1.0], [1.5, 1.0]],
        }
    }

    fn assert_same(a: &RoomDetail, b: &RoomDetail) {
        let numbers = |room: &RoomDetail| -> Vec<f32> {
            let origins = [&room.standing, &room.seated];
            let places = origins.into_iter().flat_map(|o| o.position.into_iter().chain([o.yaw]));
            places.chain(room.play_area).chain(room.boundary.iter().flatten().copied()).collect()
        };
        assert_eq!(a.boundary.len(), b.boundary.len());
        for (x, y) in numbers(a).into_iter().zip(numbers(b)) {
            assert!((x - y).abs() < 1e-4, "{a:?} and {b:?}");
        }
    }

    #[test]
    fn a_room_goes_there_and_back() {
        let only_standing = RoomDetail { play_area: [0.0; 2], boundary: Vec::new(), ..room() };
        for detail in [room(), only_standing] {
            for scale in [1.0, 0.5, 3.0] {
                assert_same(&Room::of(&detail, scale).detail(&detail, scale), &detail);
            }
        }
    }

    #[test]
    fn a_giant_has_a_larger_room() {
        let seen = Room::of(&room(), 2.0);
        assert_eq!((seen.play_area, seen.corners[0]), ([6.0, 4.0], [-4.0, -2.0]));
        assert_eq!((seen.standing.position, seen.seated.position), ([1.0, -0.5, 2.0], [1.0, 2.0, 0.0]));
    }

    #[test]
    fn who_only_stands_has_a_square_metre() {
        let detail = RoomDetail { play_area: [0.0; 2], boundary: Vec::new(), ..room() };
        let mut seen = Room::of(&detail, 1.0);
        assert_eq!((seen.play_area, seen.corners.len()), ([1.0; 2], 4));
        // A tool moves the origin, and the walls so that they stay.
        seen.standing.position[0] += 0.25;
        for corner in &mut seen.corners {
            corner[0] -= 0.25;
        }
        let back = seen.detail(&detail, 1.0);
        assert_eq!((back.play_area, back.boundary.len(), back.standing.position[0]), ([0.0; 2], 0, 1.25));
        // But it can give the user a play area.
        seen.play_area = [2.0, 2.0];
        seen.corners = edge(seen.play_area);
        let back = seen.detail(&detail, 1.0);
        assert_eq!((back.play_area, back.boundary.len()), ([2.0; 2], 4));

        let unknown = RoomDetail { calibrated: false, ..detail };
        assert_eq!((Room::of(&unknown, 1.0).play_area, Room::of(&unknown, 1.0).corners.len()), ([0.0; 2], 0));
    }
}
