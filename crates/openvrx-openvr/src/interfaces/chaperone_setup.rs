//! `IVRChaperoneSetup`: tools that set the room up, or move the user through
//! the world by moving it.
//!
//! Such a tool changes a *working copy* of the room, one call for each part,
//! and then commits all of it at once.  It can also let the user see the
//! working copy before that.

use std::ffi::c_char;
use std::sync::Mutex;

use openvrx_ipc::session::{AppRequest, RoomDetail};
use openvrx_ipc::shared::Placement;
use serde::{Deserialize, Serialize};

use super::chaperone::{heading, live, seen, write_rect, write_size, Room};
use crate::abi::{method, In, Method, Out, Text};
use crate::program::{lock, Program};
use crate::types::{Matrix34, Quad, Vector2, Vector3};

/// The methods.  Version 5 had some for tags of walls and for the edges of
/// furniture, which later versions dropped again.  OpenVRX doesn't know
/// either and says so.
pub const METHODS: &[Method] = &[
    method("CommitWorkingCopy", commit_working_copy),
    method("RevertWorkingCopy", revert_working_copy),
    method("GetWorkingPlayAreaSize", get_working_play_area_size),
    method("GetWorkingPlayAreaRect", get_working_play_area_rect),
    method("GetWorkingCollisionBoundsInfo", get_working_collision_bounds_info),
    method("GetLiveCollisionBoundsInfo", get_live_collision_bounds_info),
    method("GetWorkingSeatedZeroPoseToRawTrackingPose", get_working_seated_zero_pose),
    method("GetWorkingStandingZeroPoseToRawTrackingPose", get_working_standing_zero_pose),
    method("SetWorkingPlayAreaSize", set_working_play_area_size),
    method("SetWorkingCollisionBoundsInfo", set_working_collision_bounds_info),
    method("SetWorkingPerimeter", set_working_perimeter),
    method("SetWorkingSeatedZeroPoseToRawTrackingPose", set_working_seated_zero_pose),
    method("SetWorkingStandingZeroPoseToRawTrackingPose", set_working_standing_zero_pose),
    method("ReloadFromDisk", reload_from_disk),
    method("GetLiveSeatedZeroPoseToRawTrackingPose", get_live_seated_zero_pose),
    method("SetWorkingCollisionBoundsTagsInfo", set_working_collision_bounds_tags_info),
    method("GetLiveCollisionBoundsTagsInfo", get_live_collision_bounds_tags_info),
    method("SetWorkingPhysicalBoundsInfo", set_working_physical_bounds_info),
    method("GetLivePhysicalBoundsInfo", get_live_physical_bounds_info),
    method("ExportLiveToBuffer", export_live_to_buffer),
    method("ImportFromBufferToWorking", import_from_buffer_to_working),
    method("ShowWorkingSetPreview", show_working_set_preview),
    method("HideWorkingSetPreview", hide_working_set_preview),
    method("RoomSetupStarting", room_setup_starting),
];

/// `EChaperoneConfigFile_Live`: for good.
const LIVE: i32 = 1;
/// `EChaperoneConfigFile_Temp`: until the runtime ends.
const TEMPORARY: i32 = 2;
/// `EChaperoneImport_BoundsOnly`: without the origins.
const BOUNDS_ONLY: u32 = 1;
/// Height of SteamVR's walls in metres.
const WALL_HEIGHT: f32 = 2.43;
/// Corners this close to each other in metres are one.
const SAME: f32 = 1e-3;

/// What has to be remembered.
#[derive(Debug, Default)]
pub struct State {
    /// The working copy.  Until the tool changes something, it is the room
    /// in force.
    working: Mutex<Option<Room>>,
    /// The room that was in force before the working copy was shown.
    before: Mutex<Option<RoomDetail>>,
}

/// The working copy.
fn working(program: &Program) -> Option<Room> {
    lock(&program.states.chaperone_setup.working).clone().or_else(|| seen(program))
}

/// Change the working copy.
fn change(program: &Program, change: impl FnOnce(&mut Room)) {
    let mut working = lock(&program.states.chaperone_setup.working);
    if working.is_none() {
        *working = seen(program);
    }
    if let Some(room) = &mut *working {
        change(room);
        room.calibrated = true;
    }
}

/// Put the working copy into force.
fn put(program: &Program, keep: bool) -> bool {
    let Some(room) = lock(&program.states.chaperone_setup.working).clone() else {
        // Nothing was changed.
        return true;
    };
    let Some(live) = live(program) else { return false };
    if !keep {
        lock(&program.states.chaperone_setup.before).get_or_insert_with(|| (*live).clone());
    }
    set(program, room.detail(&live, program.tracking().scale()), keep)
}

fn set(program: &Program, room: RoomDetail, keep: bool) -> bool {
    match program.link().tell(AppRequest::SetRoom { room, keep }) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(keep, "the room can't be changed: {error}");
            false
        }
    }
}

// ------------------------------------------------------ Walls as OpenVR has them

/// The walls between these corners: rectangles from the floor up.
fn walls(corners: &[[f32; 2]], height: f32) -> Vec<Quad> {
    let next = corners.iter().cycle().skip(1);
    let between = |(&[x, z], &[next_x, next_z]): (&[f32; 2], &[f32; 2])| {
        Quad([[x, 0.0, z], [x, height, z], [next_x, height, next_z], [next_x, 0.0, next_z]].map(Vector3))
    };
    corners.iter().zip(next).map(between).collect()
}

/// The corners of these walls.  Their height doesn't count: the boundary is
/// as high as the user wants it.
fn corners(walls: &[Quad]) -> Vec<[f32; 2]> {
    let is_same = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < SAME;
    let mut corners: Vec<[f32; 2]> = Vec::new();
    for Quad(wall) in walls {
        // Its lower edge, in the order the program has it.
        let mut lowest = [0, 1, 2, 3];
        lowest.sort_by(|a, b| wall[*a].0[1].total_cmp(&wall[*b].0[1]));
        let mut ends = [lowest[0], lowest[1]];
        ends.sort_unstable();
        for corner in ends.map(|i| [wall[i].0[0], wall[i].0[2]]) {
            if !corners.last().is_some_and(|last| is_same(*last, corner)) {
                corners.push(corner);
            }
        }
    }
    if corners.len() > 1 && is_same(corners[0], corners[corners.len() - 1]) {
        corners.pop();
    }
    corners
}

/// Programs ask for the number first, without an array.
fn write_walls(program: &Program, room: Option<Room>, out: Out<Quad>, count: Out<u32>) -> bool {
    let room = room.filter(|room| room.calibrated);
    let walls = room.map(|room| walls(&room.corners, WALL_HEIGHT * program.tracking().scale())).unwrap_or_default();
    let space = if out.is_wanted() { count.read().unwrap_or(0) as usize } else { 0 };
    count.write(walls.len() as u32);
    if walls.is_empty() || space < walls.len() {
        return false;
    }
    out.write_all(walls, space);
    true
}

// ------------------------------------------------------------- The working copy

fn commit_working_copy(program: &Program, file: i32) -> bool {
    let keep = match file {
        LIVE => true,
        TEMPORARY => false,
        _ => {
            tracing::warn!(file, "the program saves the room to a file that OpenVR doesn't have");
            return false;
        }
    };
    let done = put(program, keep);
    if done && keep {
        lock(&program.states.chaperone_setup.before).take();
    }
    done
}

fn revert_working_copy(program: &Program) {
    lock(&program.states.chaperone_setup.working).take();
}

/// What is on the disk is what is in force, apart from what this tool is
/// trying out.
fn reload_from_disk(program: &Program, _file: i32) {
    hide_working_set_preview(program);
    revert_working_copy(program);
}

fn show_working_set_preview(program: &Program) {
    put(program, false);
}

fn hide_working_set_preview(program: &Program) {
    let before = lock(&program.states.chaperone_setup.before).take();
    if let Some(before) = before {
        set(program, before, false);
    }
}

/// For tracking systems that want to prepare for it, of which OpenVRX has
/// none.
fn room_setup_starting(_: &Program) {
    tracing::info!("the program begins to set the room up");
}

fn get_working_play_area_size(program: &Program, x: Out<f32>, z: Out<f32>) -> bool {
    write_size(working(program), x, z)
}

fn get_working_play_area_rect(program: &Program, rect: Out<Quad>) -> bool {
    write_rect(working(program), rect)
}

fn set_working_play_area_size(program: &Program, x: f32, z: f32) {
    change(program, |room| room.play_area = [x, z]);
}

fn get_working_collision_bounds_info(program: &Program, out: Out<Quad>, count: Out<u32>) -> bool {
    write_walls(program, working(program), out, count)
}

fn set_working_collision_bounds_info(program: &Program, quads: In<Quad>, count: u32) {
    let corners = corners(&quads.read_all(count as usize));
    change(program, |room| room.corners = corners);
}

fn set_working_perimeter(program: &Program, points: In<Vector2>, count: u32) {
    let corners = points.read_all(count as usize).into_iter().map(|point| point.0).collect();
    change(program, |room| room.corners = corners);
}

fn write_place(place: Option<Placement>, out: Out<Matrix34>) -> bool {
    out.write(place.map(Matrix34::from).unwrap_or_default());
    place.is_some()
}

fn get_working_seated_zero_pose(program: &Program, out: Out<Matrix34>) -> bool {
    write_place(working(program).map(|room| room.seated), out)
}

fn get_working_standing_zero_pose(program: &Program, out: Out<Matrix34>) -> bool {
    write_place(working(program).map(|room| room.standing), out)
}

/// A place a program passes, if it is one.
fn place(matrix: In<Matrix34>) -> Option<Placement> {
    let place = matrix.read().and_then(|matrix| matrix.placement());
    if place.is_none() {
        tracing::warn!("the program moves an origin to nowhere");
    }
    place
}

fn set_working_seated_zero_pose(program: &Program, matrix: In<Matrix34>) {
    if let Some(place) = place(matrix) {
        change(program, |room| room.seated = place);
    }
}

fn set_working_standing_zero_pose(program: &Program, matrix: In<Matrix34>) {
    if let Some(place) = place(matrix) {
        change(program, |room| room.standing = place);
    }
}

// ------------------------------------------------------------ The room in force

fn get_live_collision_bounds_info(program: &Program, out: Out<Quad>, count: Out<u32>) -> bool {
    write_walls(program, seen(program), out, count)
}

fn get_live_seated_zero_pose(program: &Program, out: Out<Matrix34>) -> bool {
    write_place(seen(program).map(|room| room.seated), out)
}

fn set_working_collision_bounds_tags_info(_: &Program, _: In<u8>, _count: u32) {}

fn get_live_collision_bounds_tags_info(_: &Program, _: Out<u8>, count: Out<u32>) -> bool {
    count.write(0);
    false
}

fn set_working_physical_bounds_info(_: &Program, _: In<Quad>, _count: u32) -> bool {
    false
}

fn get_live_physical_bounds_info(_: &Program, _: Out<Quad>, count: Out<u32>) -> bool {
    count.write(0);
    false
}

// ------------------------------------------------------------------- As a file

/// The room in the format of SteamVR's `chaperone_info.vrchap`.
#[derive(Debug, Serialize, Deserialize)]
struct RoomFile {
    jsonid: String,
    universes: Vec<Universe>,
    version: u32,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Universe {
    collision_bounds: Vec<[[f32; 3]; 4]>,
    play_area: Option<[f32; 2]>,
    seated: Option<Origin>,
    standing: Option<Origin>,
}

/// An origin as the file has it: the position with the sign turned round.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Origin {
    translation: [f32; 3],
    yaw: f32,
}

impl From<Placement> for Origin {
    fn from(place: Placement) -> Self {
        Self { translation: place.position.map(|v| 0.0 - v), yaw: heading(&place) }
    }
}

impl From<Origin> for Placement {
    fn from(origin: Origin) -> Self {
        Self::new(-glam::Vec3::from(origin.translation), glam::Quat::from_rotation_y(origin.yaw))
    }
}

fn export(room: &Room, height: f32) -> Result<String, serde_json::Error> {
    let universe = Universe {
        collision_bounds: walls(&room.corners, height).iter().map(|wall| wall.0.map(|corner| corner.0)).collect(),
        play_area: Some(room.play_area),
        seated: Some(room.seated.into()),
        standing: Some(room.standing.into()),
    };
    serde_json::to_string_pretty(&RoomFile { jsonid: "chaperone_info".into(), universes: vec![universe], version: 5 })
}

fn import(text: &str, flags: u32, room: &mut Room) -> Result<(), String> {
    let file: RoomFile = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let universe = file.universes.into_iter().next().ok_or("there is no room in it")?;
    let walls: Vec<Quad> = universe.collision_bounds.iter().map(|wall| Quad(wall.map(Vector3))).collect();
    room.play_area = universe.play_area.unwrap_or(room.play_area);
    room.corners = corners(&walls);
    if flags & BOUNDS_ONLY == 0 {
        room.standing = universe.standing.map_or(room.standing, Into::into);
        room.seated = universe.seated.map_or(room.seated, Into::into);
    }
    Ok(())
}

fn export_live_to_buffer(program: &Program, out: Out<c_char>, length: Out<u32>) -> bool {
    let Some(room) = seen(program).filter(|room| room.calibrated) else {
        length.write(0);
        return false;
    };
    let text = match export(&room, WALL_HEIGHT * program.tracking().scale()) {
        Ok(text) => text,
        Err(error) => {
            tracing::error!(%error, "the room can't be written down");
            return false;
        }
    };
    let space = if out.is_wanted() { length.read().unwrap_or(0) } else { 0 };
    let needed = out.write_text(&text, space);
    length.write(needed);
    needed <= space
}

fn import_from_buffer_to_working(program: &Program, text: Text, flags: u32) -> bool {
    let Some(mut room) = working(program) else { return false };
    if let Err(error) = import(text.or_empty(), flags, &mut room) {
        tracing::warn!(error, "the program brings a room that can't be read");
        return false;
    }
    change(program, |working| *working = room);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walls_stand_between_the_corners() {
        let shape = [[-0.5, -0.5], [-0.5, 0.5], [0.5, 0.5], [0.5, -0.5]];
        let walls = walls(&shape, 2.0);
        assert_eq!(walls[0].0.map(|corner| corner.0), [[-0.5, 0.0, -0.5], [-0.5, 2.0, -0.5], [-0.5, 2.0, 0.5], [-0.5, 0.0, 0.5]]);
        assert_eq!((walls.len(), walls[3].0[3].0), (4, [-0.5, 0.0, -0.5]));
        assert_eq!(corners(&walls), shape);

        // Other programs begin with the lower edge, or have it in the air.
        let raised = |v: Vector3| Vector3([v.0[0], v.0[1] + 1.0, v.0[2]]);
        let turned: Vec<Quad> = walls.iter().map(|Quad([a, b, c, d])| Quad([*a, *d, *c, *b].map(raised))).collect();
        assert_eq!(corners(&turned), shape);
        assert!(corners(&[]).is_empty());
    }

    /// The format of a file that SteamVR wrote.  Its matrix for the same
    /// origin had the sine of the yaw in the upper right corner, and the
    /// position with the other sign.
    #[test]
    fn steamvrs_file_is_understood() {
        let text = r#"{
            "jsonid" : "chaperone_info",
            "universes" : [ {
                "collision_bounds" : [ [ [ -0.5, 0, -0.5 ], [ -0.5, 2.43, -0.5 ], [ -0.5, 2.43, 0.5 ], [ -0.5, 0, 0.5 ] ],
                                       [ [ -0.5, 0, 0.5 ], [ -0.5, 2.43, 0.5 ], [ 0.5, 2.43, 0.5 ], [ 0.5, 0, 0.5 ] ],
                                       [ [ 0.5, 0, 0.5 ], [ 0.5, 2.43, 0.5 ], [ -0.5, 2.43, -0.5 ], [ -0.5, 0, -0.5 ] ] ],
                "play_area" : [ 1.5, 2 ],
                "seated" : { "translation" : [ 0.5, -0.25, 0 ], "yaw" : 0.5 },
                "standing" : { "translation" : [ 1.25, 1.5, -2 ], "yaw" : -2.0 },
                "time" : "Sat Jan 01 12:00:00 2022",
                "universeID" : "12345678901234567890"
            } ],
            "version" : 5
        }"#;
        let nowhere = Room {
            calibrated: true,
            standing: Placement::default(),
            seated: Placement::default(),
            play_area: [0.0; 2],
            corners: Vec::new(),
        };
        let mut room = nowhere.clone();
        import(text, 0, &mut room).unwrap();
        assert_eq!((room.play_area, room.corners.len()), ([1.5, 2.0], 3));
        assert_eq!((room.standing.position, room.seated.position), ([-1.25, -1.5, 2.0], [-0.5, 0.25, 0.0]));
        let rows = room.standing.rows();
        assert!((rows[0][2] - (-2.0f32).sin()).abs() < 1e-6 && (rows[0][0] - (-2.0f32).cos()).abs() < 1e-6, "{rows:?}");

        let mut bounds = nowhere.clone();
        import(text, BOUNDS_ONLY, &mut bounds).unwrap();
        assert_eq!((bounds.corners.len(), bounds.standing), (3, nowhere.standing));

        let mut again = nowhere;
        import(&export(&room, 2.43).unwrap(), 0, &mut again).unwrap();
        assert_eq!(again.corners, room.corners);
        assert!(again.standing.translation().distance(room.standing.translation()) < 1e-6);
        assert!(import("{}", 0, &mut again).is_err() && import("", 0, &mut again).is_err());
    }
}
