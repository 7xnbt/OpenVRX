//! `IVRChaperone` and `IVRChaperoneSetup`: the room as games read it and
//! tools change it.
//!
//! Where SteamVR's answer is fixed here, SteamVR 2.19.7 was asked the same
//! question.

#[macro_use]
mod common;

use std::ffi::CString;

use common::{written, Form, Interface, Library, OVERLAY, SCENE};
use glam::{Vec2, Vec3};
use openvrx_openvr::types::{Color, Matrix34, Quad, TrackedPose, Vector2};
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime};

fn room() -> RoomSetup {
    RoomSetup {
        play_area_center: Vec3::new(1.0, 0.0, -2.0),
        play_area_size: Vec2::new(3.0, 2.0),
        play_area_yaw: 0.5,
        floor_height: Some(-0.25),
        ..Default::default()
    }
}

fn start(room: RoomSetup) -> TestRuntime {
    TestRuntime::with(TestOptions { room, ..Default::default() })
}

fn size(chaperone: &Interface) -> (bool, [f32; 2]) {
    let (mut x, mut z) = (9.0f32, 9.0f32);
    (call!(chaperone, GetPlayAreaSize(&mut x, &mut z) -> bool), [x, z])
}

/// Ask as programs do: first for the number of walls.
fn walls(setup: &Interface, method: &str) -> Vec<Quad> {
    let ask = |quads: *mut Quad, count: &mut u32| match method {
        "working" => call!(setup, GetWorkingCollisionBoundsInfo(quads, count as *mut u32) -> bool),
        _ => call!(setup, GetLiveCollisionBoundsInfo(quads, count as *mut u32) -> bool),
    };
    let mut count = 0;
    assert!(!ask(std::ptr::null_mut(), &mut count), "without an array it is no answer");
    let mut quads = vec![Quad::default(); count as usize];
    if count > 0 {
        let mut fewer = count - 1;
        assert!(!ask(quads.as_mut_ptr(), &mut fewer));
        assert_eq!(fewer, count, "the number that is needed");
        assert!(ask(quads.as_mut_ptr(), &mut count));
    }
    quads
}

#[test]
fn games_read_the_play_area() {
    let test = start(room());
    let library = Library::load();
    let game = library.start(SCENE).unwrap();
    for form in Form::BOTH {
        let chaperone = game.interface("IVRChaperone_004", form);
        assert_eq!(call!(chaperone, GetCalibrationState() -> i32), 1);
        assert_eq!(size(&chaperone), (true, [3.0, 2.0]));
        let mut rect = Quad::default();
        assert!(call!(chaperone, GetPlayAreaRect(&mut rect) -> bool));
        assert_eq!(rect.0.map(|corner| corner.0), [[1.5, 0.0, -1.0], [-1.5, 0.0, -1.0], [-1.5, 0.0, 1.0], [1.5, 0.0, 1.0]]);

        let mut colors = [Color([9.0; 4]); 3];
        let mut camera = Color::default();
        call!(chaperone, GetBoundsColor(colors.as_mut_ptr(), 2i32, 0.5f32, &mut camera));
        assert_eq!(colors, [Color([0.0, 1.0, 1.0, 0.0]), Color([0.0, 1.0, 1.0, 0.0]), Color([9.0; 4])]);
        assert_eq!(camera, Color([1.0, 1.0, 1.0, 0.0]));
        assert!(!call!(chaperone, AreBoundsVisible() -> bool));
        call!(chaperone, ForceBoundsVisible(true));
        call!(chaperone, ReloadInfo());
    }
    let chaperone = game.object("IVRChaperone_003");

    // Somebody sets the room up again while the game runs.
    test.set_room(RoomSetup { play_area_size: Vec2::new(4.0, 2.5), ..room() });
    assert_eq!(size(&chaperone), (true, [4.0, 2.5]));
    // For standing only, which OpenVR has no word for.
    test.set_room(RoomSetup { play_area_size: Vec2::ZERO, ..room() });
    assert_eq!((call!(chaperone, GetCalibrationState() -> i32), size(&chaperone)), (1, (true, [1.0, 1.0])));
    // Not at all.
    test.set_room(RoomSetup::default());
    assert_eq!((call!(chaperone, GetCalibrationState() -> i32), size(&chaperone)), (203, (false, [0.0, 0.0])));
    assert!(!call!(chaperone, GetPlayAreaRect(std::ptr::null_mut::<Quad>()) -> bool));
}

#[test]
fn a_giant_has_a_larger_play_area() {
    let mut options = TestOptions { room: room(), ..Default::default() };
    // A world half as large.
    options.config.compositor.world_scale = 0.5;
    let _test = TestRuntime::with(options);
    let library = Library::load();
    let game = library.start(SCENE).unwrap();
    assert_eq!(size(&game.object("IVRChaperone_004")), (true, [6.0, 4.0]));
}

#[test]
fn the_origins_can_be_reset() {
    let test = start(room());
    let library = Library::load();
    let game = library.start(SCENE).unwrap();
    let chaperone = game.object("IVRChaperone_004");
    assert_eq!(test.room().seated_origin, None);
    call!(chaperone, ResetZeroPose(0i32));
    let seated = test.room().seated_origin.expect("where the head is");
    assert!(seated.position.distance(Vec3::new(0.0, 1.7, 0.0)) < 1e-3, "{seated:?}");
    call!(chaperone, ResetZeroPose(2i32));
    assert_eq!(test.room().play_area_center, room().play_area_center);
    call!(chaperone, ResetZeroPose(1i32));
    let standing = test.room().standing_origin().0;
    assert!(standing.distance(Vec3::new(0.0, -0.25, 0.0)) < 1e-3, "{standing:?}");
}

#[test]
fn tools_read_the_room() {
    let _test = start(room());
    let library = Library::load();
    let tool = library.start(OVERLAY).unwrap();
    let setup = tool.object("IVRChaperoneSetup_006");
    let walls = [walls(&setup, "working"), walls(&setup, "live")];
    assert_eq!(walls[0], walls[1]);
    assert_eq!(walls[0].len(), 4, "the edge of the play area");
    for (wall, next) in walls[0].iter().zip(walls[0].iter().cycle().skip(1)) {
        let [low, high, next_high, next_low] = wall.0.map(|corner| corner.0);
        assert_eq!((low[1], high[1], [low[0], low[2]]), (0.0, 2.43, [high[0], high[2]]));
        assert_eq!((next_low, next_low[0]), (next.0[0].0, next_high[0]));
        assert!((low[0].abs() - 1.5).abs() < 1e-5 && (low[2].abs() - 1.0).abs() < 1e-5, "{low:?}");
    }

    // The standing origin is where the runtime says it is.
    let mut standing = Matrix34::IDENTITY;
    assert!(call!(setup, GetWorkingStandingZeroPoseToRawTrackingPose(&mut standing) -> bool));
    assert_eq!(standing.position(), Vec3::new(1.0, -0.25, -2.0));
    assert!((standing.0[0][2] - 0.5f32.sin()).abs() < 1e-6, "{standing:?}");
    let system = tool.object("IVRSystem_022");
    let same = call!(system, GetRawZeroPoseToStandingAbsoluteTrackingPose() -> struct Matrix34);
    let product = standing.times(&same);
    assert!(product.0.iter().flatten().zip(Matrix34::IDENTITY.0.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-5), "{product:?}");
    let (mut working, mut live) = (Matrix34::IDENTITY, Matrix34::IDENTITY);
    assert!(call!(setup, GetWorkingSeatedZeroPoseToRawTrackingPose(&mut working) -> bool));
    assert!(call!(setup, GetLiveSeatedZeroPoseToRawTrackingPose(&mut live) -> bool));
    assert_eq!(working, live);

    // As a file.
    let mut length = 0u32;
    assert!(!call!(setup, ExportLiveToBuffer(std::ptr::null_mut::<u8>(), &mut length) -> bool));
    let mut text = vec![7u8; length as usize];
    let mut shorter = length - 1;
    assert!(!call!(setup, ExportLiveToBuffer(text.as_mut_ptr(), &mut shorter) -> bool));
    assert_eq!((shorter, text[0]), (length, 0));
    assert!(call!(setup, ExportLiveToBuffer(text.as_mut_ptr(), &mut length) -> bool));
    let text = written(&text);
    assert_eq!(text.len() + 1, length as usize);
    assert!(text.contains("\"chaperone_info\"") && text.contains("\"play_area\""), "{text}");

    // What only version 5 had.
    let old = tool.object("IVRChaperoneSetup_005");
    let mut count = 9u32;
    assert!(!call!(old, GetLivePhysicalBoundsInfo(std::ptr::null_mut::<Quad>(), &mut count) -> bool));
    assert_eq!(count, 0);
}

#[test]
fn tools_change_the_room() {
    let test = start(room());
    let library = Library::load();
    let tool = library.start(OVERLAY).unwrap();
    let setup = tool.object("IVRChaperoneSetup_006");
    assert!(call!(setup, CommitWorkingCopy(1i32) -> bool), "without any change");
    assert_eq!(test.room(), room());

    // One call for each part, and nothing happens before the last.
    call!(setup, SetWorkingPlayAreaSize(2.0f32, 1.5f32));
    let corners = [[-1.0f32, -1.0], [-1.0, 1.0], [2.0, 0.0]].map(Vector2);
    call!(setup, SetWorkingPerimeter(corners.as_ptr(), 3u32));
    let origin = Matrix34([[1.0, 0.0, 0.0, 0.5], [0.0, 1.0, 0.0, 0.1], [0.0, 0.0, 1.0, -0.5]]);
    call!(setup, SetWorkingStandingZeroPoseToRawTrackingPose(&origin));
    assert_eq!(test.room(), room());
    let (mut x, mut z) = (0.0f32, 0.0f32);
    assert!(call!(setup, GetWorkingPlayAreaSize(&mut x, &mut z) -> bool));
    assert_eq!(([x, z], walls(&setup, "working").len(), walls(&setup, "live").len()), ([2.0, 1.5], 3, 4));
    assert!(!call!(setup, CommitWorkingCopy(3i32) -> bool), "there is no such file");
    assert!(call!(setup, CommitWorkingCopy(1i32) -> bool));
    let changed = test.room();
    assert_eq!((changed.play_area_size, changed.play_area_yaw, changed.floor_height), (Vec2::new(2.0, 1.5), 0.0, Some(0.1)));
    assert_eq!(changed.chaperone, [Vec2::new(-0.5, -1.5), Vec2::new(-0.5, 0.5), Vec2::new(2.5, -0.5)]);
    assert_eq!(walls(&setup, "live").len(), 3);
    assert_eq!(size(&tool.object("IVRChaperone_004")), (true, [2.0, 1.5]));

    // Walls that were read can be written back.
    let quads = walls(&setup, "live");
    call!(setup, SetWorkingCollisionBoundsInfo(quads.as_ptr(), quads.len() as u32));
    assert!(call!(setup, CommitWorkingCopy(1i32) -> bool));
    let same = test.room().chaperone.iter().zip(&changed.chaperone).all(|(a, b)| a.distance(*b) < 1e-4);
    assert!(same && test.room().chaperone.len() == 3, "{:?}", test.room().chaperone);

    // What can't be is left alone.
    let nowhere = Matrix34([[f32::NAN; 4]; 3]);
    call!(setup, SetWorkingStandingZeroPoseToRawTrackingPose(&nowhere));
    call!(setup, SetWorkingPlayAreaSize(f32::NAN, 1.0f32));
    assert!(!call!(setup, CommitWorkingCopy(1i32) -> bool));
    assert_eq!(test.room().play_area_size, Vec2::new(2.0, 1.5));
    call!(setup, RevertWorkingCopy());
    assert!(call!(setup, GetWorkingPlayAreaSize(&mut x, &mut z) -> bool));
    assert_eq!([x, z], [2.0, 1.5]);

    // A room from a file.
    let file = r#"{"jsonid": "chaperone_info", "universes": [{"collision_bounds": [], "play_area": [2.5, 2.5],
        "standing": {"translation": [-1, 0, 0], "yaw": 0}}], "version": 5}"#;
    let text = CString::new(file).unwrap();
    assert!(!call!(setup, ImportFromBufferToWorking(c"nonsense".as_ptr(), 0u32) -> bool));
    assert!(call!(setup, ImportFromBufferToWorking(text.as_ptr(), 0u32) -> bool));
    assert!(call!(setup, CommitWorkingCopy(1i32) -> bool));
    assert_eq!((test.room().play_area_size, test.room().play_area_center.x), (Vec2::new(2.5, 2.5), 1.0));
}

/// Tools that let the user fly move the room with every frame.
#[test]
fn tools_show_what_they_do_before_it_counts() {
    let test = start(room());
    let library = Library::load();
    let tool = library.start(OVERLAY).unwrap();
    let setup = tool.object("IVRChaperoneSetup_006");
    let system = tool.object("IVRSystem_022");
    let height = || {
        let mut pose = TrackedPose::NONE;
        call!(system, GetDeviceToAbsoluteTrackingPose(1i32, 0.0f32, &mut pose, 1u32));
        pose.matrix.position().y
    };
    wait_until("the headset is tracked", || (height() - 1.95).abs() < 1e-3);
    let mut origin = Matrix34::IDENTITY;
    assert!(call!(setup, GetWorkingStandingZeroPoseToRawTrackingPose(&mut origin) -> bool));
    for step in 1..=3 {
        origin.0[1][3] = -0.25 - step as f32;
        call!(setup, SetWorkingStandingZeroPoseToRawTrackingPose(&origin));
        call!(setup, ShowWorkingSetPreview());
        assert!((height() - 1.95 - step as f32).abs() < 1e-3, "{}", height());
    }
    call!(setup, HideWorkingSetPreview());
    assert!((height() - 1.95).abs() < 1e-3, "{}", height());
    assert_eq!(test.room(), room());
    // The working copy is still there, and can be committed for the time
    // OpenVRX runs.
    assert!(call!(setup, CommitWorkingCopy(2i32) -> bool));
    assert!((height() - 4.95).abs() < 1e-3);
    call!(setup, ReloadFromDisk(1i32));
    assert!((height() - 1.95).abs() < 1e-3);
    call!(setup, RoomSetupStarting());
}

#[test]
fn moving_the_room_gives_nobody_a_play_area() {
    let standing = RoomSetup { play_area_size: Vec2::ZERO, ..room() };
    let test = start(standing.clone());
    let library = Library::load();
    let tool = library.start(OVERLAY).unwrap();
    let setup = tool.object("IVRChaperoneSetup_006");
    let mut quads = walls(&setup, "working");
    assert_eq!(quads.len(), 4, "SteamVR's square metre");
    for corner in quads.iter_mut().flat_map(|quad| &mut quad.0) {
        corner.0[0] -= 0.5;
    }
    let mut origin = Matrix34::IDENTITY;
    assert!(call!(setup, GetWorkingStandingZeroPoseToRawTrackingPose(&mut origin) -> bool));
    origin.0[0][3] += 0.5;
    call!(setup, SetWorkingStandingZeroPoseToRawTrackingPose(&origin));
    call!(setup, SetWorkingCollisionBoundsInfo(quads.as_ptr(), 4u32));
    assert!(call!(setup, CommitWorkingCopy(1i32) -> bool));
    let moved = test.room();
    assert_eq!((moved.play_area_size, moved.chaperone.len(), moved.play_area_center.x), (Vec2::ZERO, 0, 1.5));
}
