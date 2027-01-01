//! `IVRInput` and the old way to ask for buttons, used as games use them.
//!
//! Where SteamVR's answer is fixed here, SteamVR 2.19.7 was asked the same
//! question.  The actions and bindings are made up.

#[macro_use]
mod common;

use std::ffi::{c_void, CString};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{written, Form, Game, Interface, Library, OVERLAY, SCENE};
use openvrx_client::{AppIdentity, ClientError, ConnectOptions, RuntimeLink};
use openvrx_core::components::{BoneTransform, ComponentKind, BONE_COUNT};
use openvrx_core::pose::Pose;
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppKind, AppRequest, OverlayPurpose, RegisteredApplication};
use openvrx_ipc::shared::component_bit;
use openvrx_openvr::types::input::{
    unfixed, ActiveActionSet, AnalogAction, Bone, DigitalAction, EyeTracking, InputBinding, InputOrigin, PoseAction, SkeletalAction,
    SkeletalActionUntil4, SkeletalSummary,
};
use openvrx_openvr::types::{ControllerState, Event, TrackedPose};
use openvrx_sessions::testing::{wait_until, TestRuntime, HEADSET, LEFT, RIGHT};

const CURRENT: &str = "IVRInput_010";

const MANIFEST: &str = r#"{
    "actions": [
        {"name": "/actions/Main/in/Fire", "type": "boolean"},
        {"name": "/actions/main/in/move", "type": "vector2"},
        {"name": "/actions/main/in/hand", "type": "pose"},
        {"name": "/actions/main/in/point", "type": "pose"},
        {"name": "/actions/main/in/unbound", "type": "boolean"},
        {"name": "/actions/main/in/eyes", "type": "eyetracking"},
        {"name": "/actions/main/in/fingers", "type": "skeleton", "skeleton": "/skeleton/hand/left"},
        {"name": "/actions/main/out/buzz", "type": "vibration"},
        {"name": "/actions/menu/in/select", "type": "boolean"},
    ],
    "supports_dominant_hand_setting": true,
    "default_bindings": [{"controller_type": "knuckles", "binding_url": "sub/index.json"}]
}"#;

/// `*` stands for both hands.
const BINDING: &str = r#"{"controller_type": "knuckles", "options": {"variant": "mine"}, "bindings": {
    "/actions/main": {
        "sources": [
            {"path": "/user/hand/left/input/trigger", "mode": "button", "inputs": {"click": {"output": "/actions/main/in/fire"}}},
            {"path": "/user/hand/right/input/trigger", "mode": "button", "inputs": {"click": {"output": "/actions/main/in/fire"}}},
            {"path": "/user/hand/left/input/thumbstick", "mode": "joystick", "inputs": {"position": {"output": "/actions/main/in/move"}}}
        ],
        "poses": [
            {"path": "/user/hand/left/pose/raw", "output": "/actions/main/in/hand"},
            {"path": "/user/hand/right/pose/raw", "output": "/actions/main/in/hand"},
            {"path": "/user/hand/left/pose/tip", "output": "/actions/main/in/point"}
        ],
        "haptics": [
            {"path": "/user/hand/left/output/haptic", "output": "/actions/main/out/buzz"},
            {"path": "/user/hand/right/output/haptic", "output": "/actions/main/out/buzz"}
        ],
        "skeleton": [{"path": "/user/hand/left/input/skeleton/left", "output": "/actions/main/in/fingers"}]
    },
    "/actions/menu": {"sources": [
        {"path": "/user/hand/left/input/trigger", "mode": "button", "inputs": {"click": {"output": "/actions/menu/in/select"}}}
    ]}
}}"#;

/// A folder with the actions and the binding.  It vanishes with this.
struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("openvrx-{name}-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("actions.json"), MANIFEST).unwrap();
        std::fs::write(folder.join("sub/index.json"), BINDING).unwrap();
        Self(folder)
    }

    fn manifest(&self) -> String {
        self.0.join("actions.json").to_string_lossy().into_owned()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        // What stays behind is in the folder for temporary files.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn use_actions(input: &Interface, files: &Files) {
    let path = CString::new(files.manifest()).unwrap();
    assert_eq!(call!(input, SetActionManifestPath(path.as_ptr()) -> i32), 0);
}

fn handle(input: &Interface, path: &str) -> u64 {
    let (name, mut handle) = (CString::new(path).unwrap(), 0u64);
    let code = match path.matches('/').count() {
        2 if path.starts_with("/actions") => call!(input, GetActionSetHandle(name.as_ptr(), &mut handle) -> i32),
        _ if path.starts_with("/actions") => call!(input, GetActionHandle(name.as_ptr(), &mut handle) -> i32),
        _ => call!(input, GetInputSourceHandle(name.as_ptr(), &mut handle) -> i32),
    };
    assert_eq!(code, 0, "{path}");
    handle
}

/// Use sets; `(name, priority)`.
fn update(input: &Interface, sets: &[(&str, i32)]) -> i32 {
    let sets: Vec<ActiveActionSet> =
        sets.iter().map(|(name, priority)| ActiveActionSet { set: handle(input, name), priority: *priority, ..Default::default() }).collect();
    call!(input, UpdateActionState(sets.as_ptr(), 32u32, sets.len() as u32) -> i32)
}

fn digital(input: &Interface, action: &str, place: &str) -> (i32, DigitalAction) {
    let mut data = DigitalAction { active: true, origin: 9, state: true, changed: true, time: 9.0 };
    let restrict = if place.is_empty() { 0 } else { handle(input, place) };
    let code = call!(input, GetDigitalActionData(handle(input, action), &mut data, 24u32, restrict) -> i32);
    (code, data)
}

const FIRE: &str = "/actions/main/in/fire";

/// Update until an action is as expected: what a driver says needs a moment.
#[track_caller]
fn wait_for_state(input: &Interface, action: &str, state: bool) -> DigitalAction {
    let mut data = None;
    wait_until(action, || {
        assert_eq!(update(input, &[("/actions/main", 0)]), 0);
        data = Some(digital(input, action, "").1).filter(|data| data.active && data.state == state);
        data.is_some()
    });
    data.unwrap()
}

#[test]
fn programs_without_actions_get_steamvrs_answers() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(SCENE).unwrap();
    let input = game.object(CURRENT);
    let source = |path: Option<&str>| {
        let (name, mut handle) = (path.map(|path| CString::new(path).unwrap()), 5u64);
        let address = name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr());
        (call!(input, GetInputSourceHandle(address, &mut handle) -> i32), handle)
    };
    let left = source(Some("/user/hand/left"));
    assert!(left.0 == 0 && left.1 != 0);
    assert_eq!(source(Some("/USER/hand/left")), left);
    assert!(source(Some("nonsense")).0 == 0 && source(Some("/unrestricted")).1 != 0);
    assert_eq!((source(Some("")).0, source(None)), (1, (4, 5)));
    let (set, action) = (handle(&input, "/actions/probe"), handle(&input, "/actions/probe/in/press"));

    for (size, rest) in [(24u32, 4usize), (28, 0)] {
        let mut bytes = [7u8; 28];
        assert_eq!(call!(input, GetDigitalActionData(action, bytes.as_mut_ptr(), size, 0u64) -> i32), 13);
        let empty = 28 - rest;
        assert!(bytes[..empty].iter().all(|byte| *byte == 0) && bytes[empty..].iter().all(|byte| *byte == 7), "{size}: {bytes:?}");
    }
    let mut room = [0u64; 80];
    let out = room.as_mut_ptr();
    assert_eq!(call!(input, GetAnalogActionData(action, out, 48u32, 0u64) -> i32), 13);
    let pose = |size: u32| call!(input, GetPoseActionDataRelativeToNow(action, 1i32, 0f32, out, size, 0u64) -> i32);
    assert_eq!((pose(96), pose(90)), (13, 4));
    let skeletal = |size: u32| call!(input, GetSkeletalActionData(action, out, size) -> i32);
    assert_eq!((skeletal(16), skeletal(24), skeletal(8)), (13, 4, 4));
    let mut count = 9u32;
    assert_eq!((call!(input, GetBoneCount(action, &mut count) -> i32), count), (3, 9));
    assert_eq!(call!(input, GetSkeletalSummaryData(action, 0i32, out) -> i32), 13);
    assert_eq!(call!(input, GetActionOrigins(set, action, out, 16u32) -> i32), 13);
    let info = |size: u32| call!(input, GetOriginTrackedDeviceInfo(left.1, out, size) -> i32);
    assert_eq!((info(144), info(100)), (13, 4));
    let mut name = [7u8; 100];
    assert_eq!(call!(input, GetOriginLocalizedName(left.1, name.as_mut_ptr(), 100u32, -1i32) -> i32), 13);
    assert_eq!(written(&name), "");
    let active = ActiveActionSet { set, ..Default::default() };
    let update = |size: u32, count: u32| call!(input, UpdateActionState(&active, size, count) -> i32);
    assert_eq!((update(32, 0), update(32, 1), update(24, 1), update(40, 1)), (8, 0, 0, 8));
    assert!(call!(input, IsUsingLegacyInput() -> bool));
    let mut hand = 9i32;
    assert_eq!((call!(input, GetDominantHand(&mut hand) -> i32), hand), (19, 9));
    assert_eq!((call!(input, GetActionBindingInfo(action, out, 544u32, 1u32, &mut count) -> i32), count), (0, 0));
    // The path has to be complete.
    assert_eq!(call!(input, SetActionManifestPath(c"actions.json".as_ptr()) -> i32), 4);
    let nowhere = if cfg!(windows) { c"C:\\no such folder\\actions.json" } else { c"/no such folder/actions.json" };
    assert_eq!(call!(input, SetActionManifestPath(nowhere.as_ptr()) -> i32), 0);
    assert!(call!(input, IsUsingLegacyInput() -> bool));
}

#[test]
fn every_version_has_the_buttons() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-versions");
    for version in 4..=12u32 {
        for form in Form::BOTH {
            let game = library.start(SCENE).unwrap();
            let input = game.interface(&format!("IVRInput_{version:03}"), form);
            use_actions(&input, &files);
            let what = format!("{version} {form:?}");
            assert!(!input.has("IsUsingLegacyInput") || !call!(input, IsUsingLegacyInput() -> bool), "{what}");
            test.set_input(RIGHT, "/input/trigger/click", 1.0);
            let fire = wait_for_state(&input, FIRE, true);
            assert!(fire.origin == handle(&input, "/user/hand/right/input/trigger") && fire.time <= 0.0, "{what}: {fire:?}");
            test.set_input(RIGHT, "/input/trigger/click", 0.0);
            let fire = wait_for_state(&input, FIRE, false);
            assert!(fire.changed, "{what}");

            let mut pose = PoseAction { active: false, origin: 0, pose: TrackedPose::NONE };
            let action = handle(&input, "/actions/main/in/hand");
            let codes = if version <= 5 {
                // 0 seconds and another number of them are two different ways.
                [0f32, 0.01].map(|seconds| call!(input, GetPoseActionData(action, 1i32, seconds, &mut pose, 96u32, 0u64) -> i32))
            } else {
                [
                    call!(input, GetPoseActionDataForNextFrame(action, 1i32, &mut pose, 96u32, 0u64) -> i32),
                    call!(input, GetPoseActionDataRelativeToNow(action, 1i32, 0f32, &mut pose, 96u32, 0u64) -> i32),
                ]
            };
            assert_eq!((codes, pose.active, pose.pose.connected), ([0, 0], true, true), "{what}");

            let fingers = handle(&input, "/actions/main/in/fingers");
            let code = if version <= 4 {
                let mut hand = SkeletalActionUntil4 { active: true, ..Default::default() };
                let code = call!(input, GetSkeletalActionData(fingers, &mut hand, 24u32, 0u64) -> i32);
                assert!(!hand.active, "{what}");
                code
            } else {
                let mut hand = SkeletalAction { active: true, ..Default::default() };
                let code = call!(input, GetSkeletalActionData(fingers, &mut hand, 16u32) -> i32);
                assert!(!hand.active, "{what}");
                code
            };
            assert_eq!(code, 0, "{what}");

            let mut name = [0u8; 100];
            let left = handle(&input, "/user/hand/left");
            if version <= 4 {
                assert_eq!(call!(input, GetOriginLocalizedName(left, name.as_mut_ptr(), 100u32) -> i32), 0);
            } else {
                assert_eq!(call!(input, GetOriginLocalizedName(left, name.as_mut_ptr(), 100u32, -1i32) -> i32), 0);
            }
            assert_eq!(written(&name), "Left Hand Index Controller", "{what}");

            if input.has("GetEyeTrackingDataForNextFrame") {
                let mut eyes = EyeTracking { active: true, ..Default::default() };
                let action = handle(&input, "/actions/main/in/eyes");
                let mut ask = |size: u32| call!(input, GetEyeTrackingDataForNextFrame(action, 1i32, &mut eyes, size) -> i32);
                let (right, wrong) = if version == 11 { (28, 40) } else { (40, 28) };
                assert_eq!((ask(wrong), ask(right), eyes.active), (4, 0, false), "{what}");
            }
        }
    }
}

#[test]
fn actions_do_what_the_binding_says() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-actions");
    let game = library.start(SCENE).unwrap();
    let input = game.object(CURRENT);
    use_actions(&input, &files);
    assert_eq!(digital(&input, FIRE, "").0, 0, "nothing is wrong before the first update");
    test.set_input(LEFT, "/input/trigger/click", 1.0);
    let fire = wait_for_state(&input, FIRE, true);
    assert_eq!(fire.origin, handle(&input, "/user/hand/left/input/trigger"));
    assert!(fire.time > -5.0);
    assert!(digital(&input, FIRE, "/user/hand/left").1.state && !digital(&input, FIRE, "/user/hand/right").1.state);
    assert!(digital(&input, FIRE, "/unrestricted").1.state, "that means every device");
    let again = digital(&input, FIRE, "").1;
    assert_eq!((again.state, again.changed), (true, fire.changed), "the same until the next update");
    update(&input, &[("/actions/main", 0)]);
    assert!(!digital(&input, FIRE, "").1.changed);

    let unbound = digital(&input, "/actions/main/in/unbound", "");
    assert_eq!((unbound.0, unbound.1.active, unbound.1.origin), (0, false, 0));
    assert_eq!(digital(&input, "/actions/main/in/nothing", "").0, 3);
    assert_eq!(digital(&input, "/actions/main/in/move", "").0, 2);

    test.set_input(LEFT, "/input/thumbstick/x", -0.5);
    test.set_input(LEFT, "/input/thumbstick/y", 1.0);
    let mut stick = AnalogAction::default();
    let action = handle(&input, "/actions/main/in/move");
    wait_until("the stick", || {
        update(&input, &[("/actions/main", 0)]);
        assert_eq!(call!(input, GetAnalogActionData(action, &mut stick, 48u32, 0u64) -> i32), 0);
        stick.value.0 == [-0.5, 1.0, 0.0]
    });
    assert!(stick.active);

    // A more important set takes the trigger away.
    assert_eq!(update(&input, &[("/actions/main", 0), ("/actions/menu", 1)]), 0);
    assert!(digital(&input, "/actions/menu/in/select", "").1.state && !digital(&input, FIRE, "").1.state);
    assert_eq!(update(&input, &[("/actions/main", 0x0200_0000)]), 18);
    assert_eq!(update(&input, &[("/actions/other", 0)]), 3);

    // A controller that is switched off does nothing.
    wait_for_state(&input, FIRE, true);
    test.set_connected(LEFT, false);
    wait_for_state(&input, FIRE, false);
    test.set_connected(LEFT, true);
    wait_for_state(&input, FIRE, true);
}

#[test]
fn poses_are_where_the_driver_says() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-poses");
    let game = library.start(SCENE).unwrap();
    let input = game.object(CURRENT);
    use_actions(&input, &files);
    let at = |x: f32, y: f32| Pose { position: glam::Vec3::new(x, y, 0.0), ..Pose::identity_valid() };
    test.set_pose(LEFT, at(-0.2, 1.0));
    test.set_pose(RIGHT, at(0.2, 1.1));
    let offset = BoneTransform { position: [0.0, 0.0, -0.1], rotation: [0.0, 0.0, 0.0, 1.0] };
    assert!(test.device(LEFT).set_component_offset(test.component(LEFT, "/pose/tip"), offset, test.runtime.now()));
    let pose = |action: &str, restrict: &str, size: u32| {
        let mut pose = PoseAction { active: false, origin: 0, pose: TrackedPose::NONE };
        let restrict = if restrict.is_empty() { 0 } else { handle(&input, restrict) };
        let code = call!(input, GetPoseActionDataRelativeToNow(handle(&input, action), 1i32, 0f32, &mut pose, size, restrict) -> i32);
        (code, pose.active, pose.pose.matrix.0.map(|row| (row[3] * 1000.0).round() / 1000.0), pose.origin)
    };
    let hand = "/actions/main/in/hand";
    wait_until("the poses", || {
        update(&input, &[("/actions/main", 0)]);
        pose(hand, "/user/hand/right", 96).2 == [0.2, 1.1, 0.0] && pose("/actions/main/in/point", "", 96).2 == [-0.2, 1.0, -0.1]
    });
    assert_eq!(pose(hand, "", 96), (0, true, [-0.2, 1.0, 0.0], handle(&input, "/user/hand/left/pose/raw")));
    assert_eq!(pose("/actions/main/in/fingers", "", 96).2, [-0.2, 1.0, 0.0], "hands are also where the controller is");
    assert_eq!((pose(hand, "", 90).0, pose(FIRE, "", 96).0), (4, 2));
    let elsewhere = pose(hand, "/user/foot/left", 96);
    assert_eq!((elsewhere.0, elsewhere.1), (0, false));
}

#[test]
fn vibrations_reach_the_hand() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-haptics");
    // The runtime ignores it from a game that isn't in front.
    let game = library.start(OVERLAY).unwrap();
    let input = game.object(CURRENT);
    use_actions(&input, &files);
    update(&input, &[("/actions/main", 0)]);
    let buzz = |start: f32, restrict: u64| {
        let action = handle(&input, "/actions/main/out/buzz");
        call!(input, TriggerHapticVibrationAction(action, start, 0.5f32, 100f32, 0.75f32, restrict) -> i32)
    };
    assert_eq!(buzz(0.0, handle(&input, "/user/hand/right")), 0);
    wait_until("the vibration", || test.vibrations().len() == 1);
    let vibration = test.vibrations()[0];
    assert_eq!((vibration.device, vibration.component), (RIGHT, Some(test.component(RIGHT, "/output/haptic"))));
    let event = vibration.event;
    assert_eq!((event.duration_secs, event.frequency_hz, event.amplitude), (0.5, 100.0, 0.75));
    // A little later, in both hands.
    assert_eq!(buzz(0.05, 0), 0);
    update(&input, &[("/actions/main", 0)]);
    assert_eq!(test.vibrations().len(), 1, "not yet");
    wait_until("both hands", || {
        update(&input, &[("/actions/main", 0)]);
        test.vibrations().len() == 3
    });
    let action = handle(&input, FIRE);
    assert_eq!(call!(input, TriggerHapticVibrationAction(action, 0f32, 0f32, 0f32, 1f32, 0u64) -> i32), 2);
}

#[test]
fn hands_have_fingers() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-hands");
    let (index, _) = test.device(LEFT).components().create("/input/skeleton/left", ComponentKind::Skeleton);
    let bones = |bend: f32| {
        let turn = glam::Quat::from_rotation_z(bend).to_array();
        [BoneTransform { position: [0.03, 0.0, 0.0], rotation: turn }; BONE_COUNT]
    };
    let game = library.start(SCENE).unwrap();
    let input = game.object(CURRENT);
    use_actions(&input, &files);
    let action = handle(&input, "/actions/main/in/fingers");
    let mut count = 0u32;
    update(&input, &[("/actions/main", 0)]);
    assert_eq!(call!(input, GetBoneCount(action, &mut count) -> i32), 10, "the driver hasn't said anything yet");
    test.device(LEFT).set_skeleton(index, true, &bones(0.2), test.runtime.now());
    test.device(LEFT).set_skeleton(index, false, &bones(1.0), test.runtime.now());
    let mut hand = SkeletalAction::default();
    wait_until("the hand", || {
        update(&input, &[("/actions/main", 0)]);
        assert_eq!(call!(input, GetSkeletalActionData(action, &mut hand, 16u32) -> i32), 0);
        hand.active
    });
    assert_eq!(hand.origin, handle(&input, "/user/hand/left/input/skeleton/left"));
    assert_eq!((call!(input, GetBoneCount(action, &mut count) -> i32), count), (0, 31));

    let none = Bone { position: [0.0; 4], orientation: [0.0; 4] };
    let ask = |space: i32, range: i32, count: u32| {
        let mut bones = [none; BONE_COUNT];
        (call!(input, GetSkeletalBoneData(action, space, range, bones.as_mut_ptr(), count) -> i32), bones)
    };
    wait_until("both ranges", || ask(1, 1, 31).1[3].orientation[0] < 0.9 && ask(1, 0, 31).1[3].orientation[0] > 0.9);
    let (code, parent) = ask(1, 1, 31);
    assert_eq!((code, parent[3].position), (0, [0.03, 0.0, 0.0, 1.0]));
    assert!((parent[3].orientation[0] - 0.5f32.cos()).abs() < 1e-5, "the real part comes first: {:?}", parent[3]);
    assert!(ask(0, 1, 31).1[3].position != parent[3].position, "relative to the hand");
    assert_eq!((ask(1, 1, 30).0, ask(1, 7, 31).0, ask(7, 1, 31).0), (11, 4, 4));

    let mut summary = SkeletalSummary::default();
    assert_eq!(call!(input, GetSkeletalSummaryData(action, 0i32, &mut summary) -> i32), 0);
    assert!(summary.curl.iter().all(|curl| *curl > 0.5), "{summary:?}");

    let (mut packed, mut needed) = ([0u8; 1000], 0u32);
    let mut pack = |room: u32| call!(input, GetSkeletalBoneDataCompressed(action, 1i32, packed.as_mut_ptr(), room, &mut needed) -> i32);
    assert_eq!((pack(10), pack(1000)), (14, 0));
    let mut again = [none; BONE_COUNT];
    assert_eq!(call!(input, DecompressSkeletalBoneData(packed.as_ptr(), needed, 1i32, again.as_mut_ptr(), 31u32) -> i32), 0);
    assert!((again[3].orientation[0] - parent[3].orientation[0]).abs() < 1e-3);
    packed[0] = 0;
    assert_eq!(call!(input, DecompressSkeletalBoneData(packed.as_ptr(), needed, 1i32, again.as_mut_ptr(), 31u32) -> i32), 12);

    let (mut parents, mut name, mut level) = ([0i32; BONE_COUNT], [0u8; 64], 9i32);
    assert_eq!(call!(input, GetBoneHierarchy(action, parents.as_mut_ptr(), 31u32) -> i32), 0);
    assert_eq!(parents[..4], [-1, 0, 1, 2]);
    assert_eq!(call!(input, GetBoneName(action, 1i32, name.as_mut_ptr(), 64u32) -> i32), 0);
    assert_eq!(written(&name), "wrist_l");
    assert_eq!(call!(input, GetBoneName(action, 31i32, name.as_mut_ptr(), 64u32) -> i32), 17);
    assert_eq!((call!(input, GetSkeletalTrackingLevel(action, &mut level) -> i32), level), (0, 1));
    assert_eq!(call!(input, GetSkeletalReferenceTransforms(action, 1i32, 0i32, again.as_mut_ptr(), 31u32) -> i32), 16);
}

#[test]
fn programs_can_say_what_is_bound_to_what() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let files = Files::new("input-origins");
    let game = library.start(SCENE).unwrap();
    let input = game.object(CURRENT);
    use_actions(&input, &files);
    update(&input, &[("/actions/main", 0)]);
    let (set, action) = (handle(&input, "/actions/main"), handle(&input, FIRE));
    let mut origins = [9u64; 16];
    assert_eq!(call!(input, GetActionOrigins(set, action, origins.as_mut_ptr(), 16u32) -> i32), 0);
    let expected = ["left", "right"].map(|side| handle(&input, &format!("/user/hand/{side}/input/trigger")));
    assert_eq!((&origins[..2], origins[2]), (&expected[..], 0));
    assert_eq!(call!(input, GetActionOrigins(set, action, origins.as_mut_ptr(), 1u32) -> i32), 14);

    let mut info = InputOrigin { place: 0, device: 0, part: [1; 128] };
    assert_eq!(call!(input, GetOriginTrackedDeviceInfo(expected[1], &mut info, 144u32) -> i32), 0);
    assert_eq!((info.place, info.device), (handle(&input, "/user/hand/right"), RIGHT));
    assert_eq!(call!(input, GetOriginTrackedDeviceInfo(handle(&input, "/user/head"), &mut info, 144u32) -> i32), 0);
    assert_eq!(info.device, HEADSET);
    assert_eq!(call!(input, GetOriginTrackedDeviceInfo(handle(&input, "/user/waist"), &mut info, 144u32) -> i32), 3);
    let name = |sections: i32, room: u32| {
        let mut name = [0u8; 100];
        let code = call!(input, GetOriginLocalizedName(expected[0], name.as_mut_ptr(), room, sections) -> i32);
        (code, written(&name))
    };
    assert_eq!(name(-1, 100), (0, "Left Hand Index Controller Trigger".to_owned()));
    assert_eq!((name(1 | 4, 100), name(-1, 10).0), ((0, "Left Hand Trigger".to_owned()), 14));

    let empty = InputBinding { place: [0; 128], part: [0; 128], mode: [0; 128], slot: [0; 128], source_type: [0; 32] };
    let (mut bindings, mut count) = ([empty; 4], 0u32);
    assert_eq!(call!(input, GetActionBindingInfo(action, bindings.as_mut_ptr(), 544u32, 4u32, &mut count) -> i32), 0);
    let first = &bindings[0];
    let texts = [&first.place[..], &first.part, &first.mode, &first.slot, &first.source_type].map(unfixed);
    assert_eq!((count, texts), (2, ["/user/hand/left", "/input/trigger", "button", "click", "trigger"].map(str::to_owned)));
    let mut variant = [0u8; 32];
    assert_eq!(call!(input, GetBindingVariant(handle(&input, "/user/hand/left"), variant.as_mut_ptr(), 32u32) -> i32), 0);
    assert_eq!(written(&variant), "mine");

    // There is no page to show.
    assert_eq!(call!(input, ShowActionOrigins(set, action) -> i32), 5);
    assert_eq!(call!(input, OpenBindingUI(std::ptr::null::<i8>(), 0u64, 0u64, false) -> i32), 5);
}

/// The key this program has for the runtime.
fn own_key(game: &Game<'_>) -> String {
    let (applications, mut key) = (game.object("IVRApplications_007"), [0u8; 128]);
    let pid = std::process::id();
    assert_eq!(call!(applications, GetApplicationKeyByProcessId(pid, key.as_mut_ptr(), 128u32) -> i32), 0);
    written(&key)
}

#[test]
fn the_list_of_actions_can_come_from_three_places() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-places");
    let startup = format!("{{\"action_manifest_path\": \"{}\"}}", files.manifest().replace('\\', "\\\\"));
    let game = library.start_with(SCENE, &startup).unwrap();
    assert!(!call!(game.object(CURRENT), IsUsingLegacyInput() -> bool));
    test.set_input(LEFT, "/input/trigger/click", 1.0);
    wait_for_state(&game.object(CURRENT), FIRE, true);
    let key = own_key(&game);
    drop(game);

    let game = library.start_with(SCENE, "not JSON").unwrap();
    assert!(call!(game.object(CURRENT), IsUsingLegacyInput() -> bool));
    drop(game);
    test.set_applications(vec![RegisteredApplication { key, action_manifest: files.manifest(), ..Default::default() }]);
    let game = library.start(SCENE).unwrap();
    assert!(!call!(game.object(CURRENT), IsUsingLegacyInput() -> bool));
}

#[test]
fn the_users_choices_count() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-choice");
    // The trigger of the left hand does nothing in this one.
    let chosen = files.0.join("my own.json");
    std::fs::write(&chosen, BINDING.replace("left/input/trigger", "left/input/a")).unwrap();
    let game = library.start(SCENE).unwrap();
    let (input, settings) = (game.object(CURRENT), game.object("IVRSettings_003"));
    let section = CString::new(own_key(&game)).unwrap();
    let url = format!("file:///{}", chosen.to_string_lossy().replace('\\', "/").replace(' ', "%20"));
    let url = CString::new(url).unwrap();
    let mut error = 9i32;
    call!(settings, SetString(section.as_ptr(), c"knuckles_CurrentURL".as_ptr(), url.as_ptr(), &mut error));
    assert_eq!(error, 0);
    use_actions(&input, &files);
    test.set_input(LEFT, "/input/a/click", 1.0);
    let fire = wait_for_state(&input, FIRE, true);
    assert_eq!(fire.origin, handle(&input, "/user/hand/left/input/a"));

    let mut hand = 0i32;
    assert_eq!((call!(input, GetDominantHand(&mut hand) -> i32), hand), (0, 2));
    assert_eq!((call!(input, SetDominantHand(1i32) -> i32), call!(input, SetDominantHand(3i32) -> i32)), (0, 4));
    assert_eq!((call!(input, GetDominantHand(&mut hand) -> i32), hand), (0, 1));
}

/// A driver may not say what kind its controller is.  It then goes by the
/// name of its tracking system, and gets what is meant for generic ones.
#[test]
fn a_controller_without_a_kind_is_a_generic_one() {
    let library = Library::load();
    let test = TestRuntime::start();
    let system = test.device(LEFT).descriptor().tracking_system;
    let kind = PropertyValue::string(&format!("{system}_controller"));
    test.set_property(LEFT, prop::CONTROLLER_TYPE, kind);
    let files = Files::new("input-nameless");
    // The program has a binding for generic controllers, besides another.
    let defaults = r#""default_bindings": [{"controller_type": "generic", "binding_url": "generic.json"}, "#;
    std::fs::write(files.manifest(), MANIFEST.replace(r#""default_bindings": ["#, defaults)).unwrap();
    std::fs::write(files.0.join("generic.json"), BINDING.replace("left/input/trigger", "left/input/b")).unwrap();
    let game = library.start(SCENE).unwrap();
    let (input, settings) = (game.object(CURRENT), game.object("IVRSettings_003"));
    use_actions(&input, &files);
    test.set_input(LEFT, "/input/b/click", 1.0);
    let fire = wait_for_state(&input, FIRE, true);
    assert_eq!(fire.origin, handle(&input, "/user/hand/left/input/b"));
    test.set_input(LEFT, "/input/b/click", 0.0);
    wait_for_state(&input, FIRE, false);

    // So does the user's choice for generic controllers.
    let chosen = files.0.join("chosen.json");
    std::fs::write(&chosen, BINDING.replace("left/input/trigger", "left/input/a")).unwrap();
    let (section, url) = (CString::new(own_key(&game)).unwrap(), CString::new(chosen.to_string_lossy().into_owned()).unwrap());
    let mut error = 9i32;
    call!(settings, SetString(section.as_ptr(), c"generic_CurrentURL".as_ptr(), url.as_ptr(), &mut error));
    assert_eq!(error, 0);
    test.set_input(LEFT, "/input/a/click", 1.0);
    let fire = wait_for_state(&input, FIRE, true);
    assert_eq!(fire.origin, handle(&input, "/user/hand/left/input/a"));
}

#[test]
fn a_running_program_takes_up_a_new_choice_and_a_changed_file() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-live");
    let game = library.start(SCENE).unwrap();
    let (input, settings) = (game.object(CURRENT), game.object("IVRSettings_003"));
    use_actions(&input, &files);
    test.set_input(LEFT, "/input/trigger/click", 1.0);
    wait_for_state(&input, FIRE, true);
    test.set_input(LEFT, "/input/trigger/click", 0.0);
    wait_for_state(&input, FIRE, false);

    // The user chooses a binding of their own while the program runs.
    let chosen = files.0.join("chosen.json");
    std::fs::write(&chosen, BINDING.replace("left/input/trigger", "left/input/a")).unwrap();
    let (section, url) = (CString::new(own_key(&game)).unwrap(), CString::new(chosen.to_string_lossy().into_owned()).unwrap());
    let mut error = 9i32;
    call!(settings, SetString(section.as_ptr(), c"knuckles_CurrentURL".as_ptr(), url.as_ptr(), &mut error));
    assert_eq!(error, 0);
    test.set_input(LEFT, "/input/a/click", 1.0);
    let fire = wait_for_state(&input, FIRE, true);
    assert_eq!(fire.origin, handle(&input, "/user/hand/left/input/a"));
    test.set_input(LEFT, "/input/a/click", 0.0);
    wait_for_state(&input, FIRE, false);

    // Then changes the file: now the stick's click fires.
    std::fs::write(&chosen, BINDING.replace("left/input/trigger", "left/input/thumbstick")).unwrap();
    test.set_input(LEFT, "/input/thumbstick/click", 1.0);
    let fire = wait_for_state(&input, FIRE, true);
    assert_eq!(fire.origin, handle(&input, "/user/hand/left/input/thumbstick"));
}

#[test]
fn old_programs_have_numbered_buttons() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(OVERLAY).unwrap();
    let system = game.object("IVRSystem_022");
    let ask = |device: u32| {
        let mut state = ControllerState::default();
        (call!(system, GetControllerState(device, &mut state, 64u32) -> bool), state)
    };
    assert!(ask(LEFT).0 && !ask(HEADSET).0);
    let before = ask(LEFT).1;
    assert_eq!(ask(LEFT).1.packet, before.packet, "nothing has changed");
    test.set_input(LEFT, "/input/trigger/value", 1.0);
    test.set_input(LEFT, "/input/a/click", 1.0);
    test.set_input(LEFT, "/input/thumbstick/x", -1.0);
    let expected = 1 << 2 | 1 << 32 | 1 << 33;
    wait_until("the buttons", || ask(LEFT).1.pressed == expected);
    let after = ask(LEFT).1;
    assert_ne!(after.packet, before.packet);
    assert_eq!((after.axes[0].x, after.axes[1].x), (-1.0, 1.0));
    assert_eq!({ ask(RIGHT).1.pressed }, 0);

    // With actions, buttons are nobody's business but theirs.
    let files = Files::new("input-old");
    use_actions(&game.object(CURRENT), &files);
    let (there, state) = ask(LEFT);
    assert_eq!((there, state.pressed, state.axes[1].x), (true, 0, 0.0));
}

/// Buttons as events, which some old programs prefer.
#[test]
fn old_programs_hear_about_buttons() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(OVERLAY).unwrap();
    let system = game.object("IVRSystem_022");
    let next_button = || {
        let mut found = None;
        wait_until("a button", || {
            let mut event = Event::default();
            while found.is_none() && call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool) {
                found = (200..=203).contains(&event.kind).then_some((event.kind, event.device, event.data[0] as u32));
            }
            found.is_some()
        });
        found.unwrap()
    };
    test.set_input(RIGHT, "/input/b/click", 1.0);
    assert_eq!(next_button(), (200, RIGHT, 1));
    test.set_input(RIGHT, "/input/b/click", 0.0);
    assert_eq!(next_button(), (201, RIGHT, 1));
}

/// The connection of a program like the dashboard, which may do more than
/// others.
fn connect_dashboard() -> Arc<RuntimeLink> {
    let mut options = ConnectOptions::application(AppIdentity { app_key: "dashboard".into(), ..AppIdentity::current() }, false);
    options.client = ClientKind::ControlPanel;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match RuntimeLink::connect(&options) {
            Err(ClientError::NotRunning) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => break other.unwrap(),
        }
    }
}

/// The user points at a screen in the room with the right hand: its trigger
/// is for that, and everything else for the game.
#[test]
fn a_trigger_the_dashboard_took_is_at_rest_for_the_game_only() {
    const TRIGGER: u64 = 1 << 33;
    const GRIP: u64 = 1 << 2;
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-taken");
    let dashboard = connect_dashboard();
    let part = |path: &str| component_bit(test.component(RIGHT, path) as usize);
    let trigger = part("/input/trigger/click") | part("/input/trigger/value") | part("/input/trigger/touch");
    let take = |taken: &[(u32, u64)]| dashboard.tell(AppRequest::TakeInputs { taken: taken.to_vec() }).unwrap();
    let pull = |device: u32, value: f32| {
        for part in ["touch", "value", "click"] {
            test.set_input(device, &format!("/input/trigger/{part}"), value);
        }
        test.set_input(device, "/input/a/click", value);
    };
    let old = |system: &Interface, device: u32| {
        let (mut state, mut same, mut pose) = (ControllerState::default(), ControllerState::default(), TrackedPose::NONE);
        assert!(call!(system, GetControllerState(device, &mut state, 64u32) -> bool));
        assert!(call!(system, GetControllerStateWithPose(1i32, device, &mut same, 64u32, &mut pose) -> bool));
        assert_eq!((same.pressed, same.touched, same.axes[1].x), (state.pressed, state.touched, state.axes[1].x), "both forms agree");
        assert!(pose.valid, "where it is, the game always knows");
        (state.pressed, state.touched, state.axes[1].x)
    };
    let heard = |system: &Interface| {
        let (mut event, mut heard) = (Event::default(), Vec::new());
        while call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool) {
            if (200..=203).contains(&event.kind) {
                heard.push((event.kind, event.device, event.data[0]));
            }
        }
        heard
    };
    for device in [LEFT, RIGHT] {
        test.set_pose(device, Pose::identity_valid());
    }

    let game = library.start(SCENE).unwrap();
    let (input, system) = (game.object(CURRENT), game.object("IVRSystem_022"));
    take(&[(RIGHT, trigger)]);
    let rest = old(&system, RIGHT);
    assert_eq!((rest, heard(&system)), ((0, 0, 0.0), Vec::new()), "taken before anything was pressed");
    pull(LEFT, 1.0);
    pull(RIGHT, 1.0);
    assert_eq!(old(&system, RIGHT), (GRIP, 0, 0.0));
    let (pressed, _, pulled) = old(&system, LEFT);
    assert_eq!((pressed, pulled), (GRIP | TRIGGER, 1.0));
    let events = heard(&system);
    assert!(events.contains(&(200, LEFT, 33)) && events.contains(&(200, RIGHT, 2)), "{events:?}");
    assert!(!events.iter().any(|(_, device, button)| (*device, *button) == (RIGHT, 33)), "{events:?}");
    // Given back while it is held, it is pressed; taken then, it lets go.
    take(&[]);
    assert_eq!((old(&system, RIGHT).0, heard(&system)[..].contains(&(200, RIGHT, 33))), (GRIP | TRIGGER, true));
    take(&[(RIGHT, trigger)]);
    assert_eq!((old(&system, RIGHT).0, heard(&system)[..].contains(&(201, RIGHT, 33))), (GRIP, true));

    // The same for actions.
    use_actions(&input, &files);
    let [left, right] = ["/user/hand/left", "/user/hand/right"];
    let fire = |place: &str| {
        assert_eq!(update(&input, &[("/actions/main", 0)]), 0);
        let (code, data) = digital(&input, FIRE, place);
        assert_eq!((code, data.active), (0, true));
        (data.state, data.changed)
    };
    assert_eq!(fire(right), (false, false));
    let since = digital(&input, FIRE, right).1.time;
    pull(RIGHT, 0.0);
    pull(RIGHT, 1.0);
    assert_eq!(fire(right), (false, false));
    assert!(digital(&input, FIRE, right).1.time <= since, "nothing says that it was pulled again");
    assert!(fire(left).0 && fire("").0, "the other hand goes on");
    let mut pose = PoseAction { active: false, origin: 0, pose: TrackedPose::NONE };
    let hand = (handle(&input, "/actions/main/in/hand"), handle(&input, right));
    assert_eq!(call!(input, GetPoseActionDataRelativeToNow(hand.0, 1i32, 0.0f32, &mut pose, size_of::<PoseAction>() as u32, hand.1) -> i32), 0);
    assert!(pose.active && pose.pose.valid);
    take(&[]);
    assert_eq!(fire(right), (true, true));
    assert_eq!(fire(right), (true, false));
    take(&[(RIGHT, trigger)]);
    assert_eq!(fire(right), (false, true));

    // A program that only shows something in the room hears everything.
    drop(game);
    let tool = library.start(OVERLAY).unwrap();
    assert_eq!(old(&tool.object("IVRSystem_022"), RIGHT).0, GRIP | TRIGGER);
    drop(tool);
    // The dashboard ends without a word.
    let game = library.start(SCENE).unwrap();
    let system = game.object("IVRSystem_022");
    assert_eq!(old(&system, RIGHT).0, GRIP);
    drop(dashboard);
    // Asked in both forms, it could be given back between the two questions.
    let mut state = ControllerState::default();
    wait_until("it is given back", || call!(system, GetControllerState(RIGHT, &mut state, 64u32) -> bool) && state.pressed == GRIP | TRIGGER);
    assert_eq!(old(&system, RIGHT).0, GRIP | TRIGGER);
}

#[test]
fn nothing_is_pressed_behind_the_dashboard() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-dashboard");
    let game = library.start(SCENE).unwrap();
    let (input, system) = (game.object(CURRENT), game.object("IVRSystem_022"));
    let old = || {
        let mut state = ControllerState::default();
        assert!(call!(system, GetControllerState(LEFT, &mut state, 64u32) -> bool));
        state.pressed
    };
    let session = connect_dashboard().open_session(AppApi::OpenXr, AppKind::Overlay, None).unwrap();
    let _panel = session.create_overlay("openvrx.dashboard", "Dashboard", OverlayPurpose::Dashboard).unwrap();

    test.set_input(LEFT, "/input/trigger/click", 1.0);
    test.set_input(LEFT, "/input/b/click", 1.0);
    wait_until("the button", || old() == 2);
    test.manager.show_dashboard(true).unwrap();
    wait_until("the dashboard", || old() == 0);
    use_actions(&input, &files);
    assert_eq!(update(&input, &[("/actions/main", 0)]), 0);
    assert!(!digital(&input, FIRE, "").1.state);
    test.manager.show_dashboard(false).unwrap();
    wait_for_state(&input, FIRE, true);
}

/// A part as `GetComponentStateForDevicePath` describes it: two matrices and
/// what it is like.
type PartState = ([[[f32; 4]; 3]; 2], u32);

#[test]
fn parts_move_with_the_controller() {
    let library = Library::load();
    let test = TestRuntime::start();
    let files = Files::new("input-parts");
    let game = library.start(SCENE).unwrap();
    let (input, models) = (game.object(CURRENT), game.object("IVRRenderModels_006"));
    let model = c"{indexcontroller}valve_controller_knu_1_0_left";
    if !call!(models, RenderModelHasComponent(model.as_ptr(), c"trigger".as_ptr()) -> bool) {
        eprintln!("skipped: the models of SteamVR aren't on this PC");
        return;
    }
    let left = handle(&input, "/user/hand/left");
    let ask = || {
        let mut state: PartState = Default::default();
        let mode = std::ptr::null::<c_void>();
        assert!(call!(models, GetComponentStateForDevicePath(model.as_ptr(), c"trigger".as_ptr(), left, mode, &mut state) -> bool));
        state
    };
    let rest = ask();
    test.set_input(LEFT, "/input/trigger/value", 1.0);
    wait_until("the trigger", || ask() != rest);
    let pulled = ask();
    assert_ne!(pulled.0[0], rest.0[0], "it moves");
    assert_eq!(pulled.1 & 12, 12, "touched and pressed");

    // The same with a binding, and for programs with actions.
    use_actions(&input, &files);
    assert_eq!(update(&input, &[("/actions/main", 0)]), 0);
    let empty = InputBinding { place: [0; 128], part: [0; 128], mode: [0; 128], slot: [0; 128], source_type: [0; 32] };
    let (mut bindings, mut count) = ([empty; 4], 0u32);
    let fire = handle(&input, FIRE);
    assert_eq!(call!(input, GetActionBindingInfo(fire, bindings.as_mut_ptr(), 544u32, 4u32, &mut count) -> i32), 0);
    let mut state: PartState = Default::default();
    let mut bound = |part: &std::ffi::CStr| {
        call!(input, GetComponentStateForBinding(model.as_ptr(), part.as_ptr(), bindings.as_ptr(), 544u32, count, &mut state) -> i32)
    };
    assert_eq!((bound(c"trigger"), bound(c"nose")), (0, 20));
    assert_eq!(ask(), pulled);
}
