//! The room as programs see and change it.

use glam::{Quat, Vec2, Vec3};
use openvrx_compositor::api::{BoundaryShape, DrawnLine};
use openvrx_core::pose::Pose;
use openvrx_ipc::events;
use openvrx_ipc::session::{AppErrorCode, AppResponse, RoomDetail, RoomOrigin};
use openvrx_room_setup::{RoomSetup, SeatedOrigin};

use super::{are_numbers, refuse, Answer, ApiError, SessionManager};
use crate::lock;

/// Most corners a boundary may have.
const MAX_CORNERS: usize = 1024;
/// Nobody plays further away from the middle of the tracking space than
/// this, in metres.
const FARTHEST_M: f32 = 1000.0;
/// Places this close to each other in metres, and headings in radians, are
/// the same.
const SAME: f32 = 1e-4;

impl SessionManager {
    /// The room was set up anew, or one of its origins was moved.
    pub fn set_room(&self, room: &RoomSetup) {
        let boundary = {
            let mut inner = lock(&self.inner);
            let corners = walls(room).iter().map(|c| c.to_array()).collect();
            inner.boundary = BoundaryShape { floor: room.standing_origin().0.y, corners, drawing: inner.boundary.drawing.take() };
            inner.corners = describe(room).boundary;
            inner.room = room.clone();
            inner.boundary.clone()
        };
        self.publisher.set_room(room);
        if let Some(compositor) = self.compositor() {
            compositor.set_boundary(boundary);
        }
    }

    /// Show the line of somebody who is drawing the boundary; `None` when
    /// they are done.
    pub fn draw_room(&self, drawing: Option<DrawnLine>) {
        let boundary = {
            let mut inner = lock(&self.inner);
            if inner.boundary.drawing == drawing {
                return;
            }
            inner.boundary.drawing = drawing;
            inner.boundary.clone()
        };
        if let Some(compositor) = self.compositor() {
            compositor.set_boundary(boundary);
        }
    }

    /// The headset's pose, if it is being tracked.
    fn head(&self) -> Result<Pose, ApiError> {
        let headset = self.runtime.registry().get_by_index(0).filter(|headset| headset.connected());
        headset
            .map(|headset| headset.pose())
            .filter(|pose| pose.result.is_valid())
            .ok_or_else(|| refuse(AppErrorCode::NoHeadset, "no headset is being tracked, so there is no position to reset to"))
    }

    /// Make the headset's position the seated origin.
    pub fn reset_seated_origin(&self) -> Result<(), ApiError> {
        let origin = SeatedOrigin::from_head(&self.head()?);
        self.host.edit_room(true, &|room| room.seated_origin = Some(origin))?;
        tracing::info!(position = ?origin.position, yaw = origin.yaw, "seated position reset");
        Ok(())
    }

    /// Make the floor under the headset the standing origin.
    pub fn reset_standing_origin(&self) -> Result<(), ApiError> {
        let origin = SeatedOrigin::from_head(&self.head()?);
        self.host.edit_room(true, &|room| {
            // A seated origin that was never set is above the standing one,
            // and would go with it.
            let (position, yaw) = (room.seated_origin_pose().0, seated_yaw(room));
            room.seated_origin = Some(SeatedOrigin { position, yaw });
            room.move_standing_origin(origin.position, origin.yaw);
        })?;
        self.publisher.announce_kind(events::STANDING_ORIGIN_RESET);
        tracing::info!(position = ?origin.position, yaw = origin.yaw, "standing position reset");
        Ok(())
    }

    pub(super) fn describe_room(&self) -> RoomDetail {
        describe(&lock(&self.inner).room)
    }

    pub(super) fn change_room(&self, detail: &RoomDetail, keep: bool) -> Answer {
        check(detail)?;
        self.host.edit_room(keep, &|room| apply(detail, room))?;
        Ok(AppResponse::Done)
    }
}

fn seated_yaw(room: &RoomSetup) -> f32 {
    room.seated_origin.map_or(room.play_area_yaw, |s| s.yaw)
}

/// The boundary that is shown, in the tracking space: the one that was
/// drawn, or else the edge of the play area.
fn walls(room: &RoomSetup) -> Vec<Vec2> {
    if room.chaperone.len() >= 3 {
        room.chaperone.clone()
    } else if room.is_room_scale() {
        room.play_area_corners().to_vec()
    } else {
        Vec::new()
    }
}

fn describe(room: &RoomSetup) -> RoomDetail {
    let (standing, rotation) = room.standing_origin();
    let boundary = walls(room).into_iter().map(|corner| {
        let seen = rotation.inverse() * (Vec3::new(corner.x, standing.y, corner.y) - standing);
        [seen.x, seen.z]
    });
    RoomDetail {
        calibrated: room.floor_height.is_some(),
        standing: RoomOrigin { position: standing.to_array(), yaw: room.play_area_yaw },
        seated: RoomOrigin { position: room.seated_origin_pose().0.to_array(), yaw: seated_yaw(room) },
        play_area: if room.is_room_scale() { room.play_area_size.to_array() } else { [0.0; 2] },
        boundary: boundary.collect(),
    }
}

fn check(detail: &RoomDetail) -> Result<(), ApiError> {
    let origins = [&detail.standing, &detail.seated];
    let lengths = || origins.into_iter().flat_map(|o| &o.position).chain(&detail.play_area).chain(detail.boundary.iter().flatten());
    let possible = are_numbers(lengths().chain(origins.map(|o| &o.yaw)))
        && lengths().all(|n| n.abs() <= FARTHEST_M)
        && detail.play_area.iter().all(|s| *s >= 0.0);
    if !possible {
        return Err(refuse(AppErrorCode::Invalid, "there can't be a room like that"));
    }
    if !matches!(detail.boundary.len(), 0 | 3..=MAX_CORNERS) {
        return Err(refuse(AppErrorCode::Invalid, format!("a boundary with {} corners", detail.boundary.len())));
    }
    Ok(())
}

/// Change a room into what a program described.
fn apply(detail: &RoomDetail, room: &mut RoomSetup) {
    let before = describe(room);
    let standing = Vec3::from(detail.standing.position);
    room.play_area_center = Vec3::new(standing.x, room.play_area_center.y, standing.z);
    room.floor_height = Some(standing.y);
    room.play_area_yaw = detail.standing.yaw;
    if detail.play_area != before.play_area {
        room.play_area_size = Vec2::from(detail.play_area);
    }
    let rotation = Quat::from_rotation_y(detail.standing.yaw);
    let corners: Vec<Vec2> = detail
        .boundary
        .iter()
        .map(|[x, z]| {
            let place = standing + rotation * Vec3::new(*x, 0.0, *z);
            Vec2::new(place.x, place.z)
        })
        .collect();
    // Nobody has drawn a boundary that is just the edge of the play area,
    // and it shouldn't stay behind when that changes.
    room.chaperone = Vec::new();
    let edge = walls(room);
    if corners.len() != edge.len() || corners.iter().zip(&edge).any(|(a, b)| a.distance(*b) > SAME) {
        room.chaperone = corners;
    }
    // One that was never set follows the standing origin, but not away from
    // where the program wants it.
    room.seated_origin = None;
    if !is_same(&detail.seated, &describe(room).seated) {
        room.seated_origin = Some(SeatedOrigin { position: detail.seated.position.into(), yaw: detail.seated.yaw });
    }
}

fn is_same(a: &RoomOrigin, b: &RoomOrigin) -> bool {
    Vec3::from(a.position).distance(b.position.into()) < SAME && (a.yaw - b.yaw).abs() < SAME
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> RoomSetup {
        RoomSetup {
            play_area_center: Vec3::new(1.0, 0.0, -2.0),
            play_area_size: Vec2::new(3.0, 2.0),
            play_area_yaw: 0.5,
            floor_height: Some(-0.1),
            ..Default::default()
        }
    }

    #[test]
    fn writing_a_room_back_changes_nothing() {
        let room = room();
        let mut same = room.clone();
        apply(&describe(&room), &mut same);
        assert_eq!(same, room);

        let mut drawn = room.clone();
        drawn.chaperone = [(0.0, 0.0), (2.0, 0.0), (1.0, 2.0)].map(|(x, z)| Vec2::new(x, z)).to_vec();
        drawn.seated_origin = Some(SeatedOrigin { position: Vec3::new(0.0, 1.0, 0.0), yaw: 1.0 });
        let mut same = drawn.clone();
        apply(&describe(&drawn), &mut same);
        for (a, b) in same.chaperone.iter().zip(&drawn.chaperone) {
            assert!(a.distance(*b) < 1e-5);
        }
        assert_eq!(RoomSetup { chaperone: drawn.chaperone.clone(), ..same }, drawn);
    }

    #[test]
    fn a_tool_can_move_the_standing_origin() {
        let mut room = room();
        let mut detail = describe(&room);
        detail.standing = RoomOrigin { position: [0.0, 0.2, 0.0], yaw: 0.0 };
        apply(&detail, &mut room);
        assert_eq!(room.standing_origin().0, Vec3::new(0.0, 0.2, 0.0));
        assert!(room.chaperone.is_empty(), "the boundary still is the edge of the play area");
        assert!(is_same(&describe(&room).seated, &detail.seated), "the seated origin stays where it was");

        // Walls that stay where they are move as seen from the origin.
        let mut detail = describe(&room);
        detail.standing.position[0] = 0.5;
        for corner in &mut detail.boundary {
            corner[0] -= 0.5;
        }
        apply(&detail, &mut room);
        assert_eq!(room.chaperone.len(), 4);
        assert!(room.chaperone.iter().all(|c| (c.x.abs() - 1.5).abs() < 1e-5), "{:?}", room.chaperone);
    }

    #[test]
    fn impossible_rooms_are_refused() {
        let good = describe(&room());
        assert!(check(&good).is_ok());
        let spoil = |change: &dyn Fn(&mut RoomDetail)| {
            let mut bad = good.clone();
            change(&mut bad);
            check(&bad).is_err()
        };
        assert!(spoil(&|r| r.standing.yaw = f32::NAN));
        assert!(spoil(&|r| r.boundary.truncate(2)));
        assert!(spoil(&|r| r.play_area[1] = -1.0));
        assert!(spoil(&|r| r.seated.position[0] = 1e9));
    }
}
