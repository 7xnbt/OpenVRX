//! `IVRSystem` and the way there, used as games use them.
//!
//! Where SteamVR's answer is fixed here, SteamVR 2.19.7 was asked the same
//! question.

#[macro_use]
mod common;

use std::ffi::{c_char, c_void};
use std::time::Duration;

use common::{text, written, Form, Interface, Library, BACKGROUND, OVERLAY, SCENE, UTILITY};
use openvrx_core::display::HeadsetDisplay;
use openvrx_core::pose::Pose;
use openvrx_core::properties::PropertyValue;
use openvrx_openvr::abi::slots;
use openvrx_openvr::types::{ControllerState, Event, Matrix34, Matrix44, TrackedPose, Vector2, Vector3, NO_DEVICE};
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET, LEFT, RIGHT};

const CURRENT: &str = "IVRSystem_026";

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Mesh {
    vertices: *const [f32; 2],
    count: u32,
}

impl Mesh {
    fn points(&self, per_item: usize) -> Vec<[f32; 2]> {
        if self.vertices.is_null() {
            return Vec::new();
        }
        // SAFETY: that is what the interface promises.
        unsafe { std::slice::from_raw_parts(self.vertices, self.count as usize * per_item) }.to_vec()
    }
}

fn next_event(system: &Interface) -> Option<Event> {
    let mut event = Event::default();
    call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool).then_some(event)
}

/// Wait for an event, and throw away those before it.
#[track_caller]
fn wait_for_event(system: &Interface, kind: u32) -> Event {
    let mut found = None;
    wait_until(&format!("event {kind}"), || {
        found = std::iter::from_fn(|| next_event(system)).find(|event| event.kind == kind);
        found.is_some()
    });
    found.expect("waited for it")
}

#[test]
fn programs_come_and_go() {
    let library = Library::load();
    let test = TestRuntime::start();
    assert!(library.is_headset_present());
    for kind in [SCENE, OVERLAY, BACKGROUND, UTILITY, 0] {
        let game = library.start(kind).unwrap_or_else(|code| panic!("type {kind}: error {code}"));
        assert_eq!(library.start(kind).err(), Some(143), "VR is in use already");
        assert_eq!(test.manager.sessions().len(), 1);
        assert_eq!(game.get("IVRSystem_999"), Err(105));
        assert_eq!(game.get("Nonsense"), Err(105));
        assert_eq!(game.get(CURRENT), game.get(CURRENT), "programs compare the addresses");
        assert_ne!(game.get(CURRENT), game.get(&format!("FnTable:{CURRENT}")));
        drop(game);
        wait_until("the session is gone", || test.manager.sessions().is_empty());
    }
    for kind in [5, 6, 12, -1] {
        assert!(library.start(kind).is_err(), "{kind}");
    }
    let nobody = test.end();
    // Without OpenVRX the answer depends on what is plugged into this PC, as
    // SteamVR's does; asking starts nothing.
    eprintln!("a headset before OpenVRX runs: {}", library.is_headset_present());
    assert_eq!(library.start(BACKGROUND).err(), Some(121), "it doesn't start the runtime");
    drop(nobody);
}

#[test]
fn every_version_answers_in_both_forms() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    for (version, _) in slots::of("IVRSystem").expect("it is an interface").versions {
        for form in Form::BOTH {
            let system = game.interface(&format!("IVRSystem_{version:03}"), form);
            let (mut width, mut height) = (0, 0);
            call!(system, GetRecommendedRenderTargetSize(&mut width, &mut height));
            assert_eq!([width, height], test.display().geometry().recommended_size, "{version} {form:?}");
            assert_eq!(call!(system, GetTrackedDeviceClass(LEFT) -> i32), 2);

            // Versions until 14 have one more argument.
            let projection = call!(system, GetProjectionMatrix(0i32, 0.1f32, 100.0f32, 0i32) -> struct Matrix44);
            assert_eq!(projection.0[3], [0.0, 0.0, -1.0, 0.0], "{version} {form:?}");

            // Versions until 13 return the structure and take less.
            let distortion = if version <= 13 {
                call!(system, ComputeDistortion(1i32, 0.25f32, 0.75f32) -> struct [[f32; 2]; 3])
            } else {
                let mut distortion = [[0f32; 2]; 3];
                assert!(call!(system, ComputeDistortion(1i32, 0.25f32, 0.75f32, &mut distortion) -> bool));
                distortion
            };
            assert!(distortion.iter().all(|c| close(c[0], 0.25) && close(c[1], 0.75)), "{version} {form:?}: {distortion:?}");

            // Versions until 10 have smaller events and don't say so.
            test.set_connected(RIGHT, false);
            let mut event = [0xAAu8; 64];
            let size = if version <= 10 { 40 } else { 48 };
            let mut wait_for = |kind: u8| {
                wait_until("the event", || {
                    let got = if version <= 10 {
                        call!(system, PollNextEvent(event.as_mut_ptr()) -> bool)
                    } else {
                        call!(system, PollNextEvent(event.as_mut_ptr(), size as u32) -> bool)
                    };
                    got && event[0] == kind
                });
            };
            wait_for(101);
            test.set_connected(RIGHT, true);
            wait_for(100);
            assert!(event[size..].iter().all(|byte| *byte == 0xAA), "{version} {form:?}: more written than there is room for");
        }
    }
}

#[test]
fn the_views_are_those_of_the_headset() {
    let library = Library::load();
    let test = TestRuntime::start();
    let geometry = test.display().geometry();
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);
    for eye in 0..2 {
        let (mut left, mut right, mut top, mut bottom) = (0f32, 0f32, 0f32, 0f32);
        call!(system, GetProjectionRaw(eye, &mut left, &mut right, &mut top, &mut bottom));
        let fov = geometry.eyes[eye as usize].fov;
        // Up is negative, which is what everybody has got used to.
        assert_eq!([left, right, top, bottom], [fov.left, fov.right, -fov.up, -fov.down]);
        assert!(top < 0.0 && bottom > 0.0);

        // A point at the upper edge, ten metres away, is at the upper edge
        // of the image: 1 in clip space.
        let matrix = call!(system, GetProjectionMatrix(eye, 0.1f32, 100.0f32) -> struct Matrix44).0;
        let point = [0.0, fov.up * 10.0, -10.0, 1.0];
        let clip: Vec<f32> = matrix.iter().map(|row| row.iter().zip(point).map(|(a, b)| a * b).sum()).collect();
        assert!(close(clip[1] / clip[3], 1.0), "{clip:?}");
        assert!((0.0..1.0).contains(&(clip[2] / clip[3])), "depth runs from 0 to 1");

        let to_head = call!(system, GetEyeToHeadTransform(eye) -> struct Matrix34);
        assert!(close(to_head.0[0][3], if eye == 0 { -0.0315 } else { 0.0315 }));
    }
    // There are two eyes.
    assert_eq!(call!(system, GetEyeToHeadTransform(2i32) -> struct Matrix34), Matrix34::IDENTITY);

    let mut seconds = -1.0f32;
    let mut frame = 0u64;
    wait_until("a picture was shown", || call!(system, GetTimeSinceLastVsync(&mut seconds, &mut frame) -> bool));
    assert!((0.0..0.0125).contains(&seconds) && frame > 0, "{seconds} {frame}");
    assert!(call!(system, IsDisplayOnDesktop() -> bool));
    assert!(!call!(system, SetDisplayVisibility(false) -> bool));
}

#[test]
fn hidden_corners_are_given_from_the_bottom_up() {
    let library = Library::load();
    let test = TestRuntime::start();
    test.display().change(|geometry| {
        let (upper_left, lower_right) = ([[0.0, 0.0], [0.2, 0.0], [0.0, 0.2]], [[1.0, 1.0], [0.8, 1.0], [1.0, 0.8]]);
        geometry.eyes[0].hidden_area = [upper_left, lower_right].concat();
        geometry.eyes[1].hidden_area = upper_left.to_vec();
    });
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);
    let mesh = |eye: i32, kind: i32| call!(system, GetHiddenAreaMesh(eye, kind) -> struct Mesh);
    wait_until("the runtime knows the corners", || mesh(0, 0).count == 2);

    let left = mesh(0, 0).points(3);
    assert_eq!(left[..3], [[0.0, 1.0], [0.2, 1.0], [0.0, 0.8]], "the upper left corner");
    // As many triangles as the other eye has: engines rely on it.
    let right = mesh(1, 0);
    assert_eq!(right.count, 2);
    assert_eq!(right.points(3)[3..], [[0.0, 0.8]; 3]);

    // What can be seen, and its edge.
    let area = |points: &[[f32; 2]]| -> f32 {
        let twice = |t: &[[f32; 2]]| ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1])).abs();
        points.chunks(3).map(|t| twice(t) / 2.0).sum()
    };
    let seen = area(&mesh(0, 1).points(3));
    assert!((seen + area(&left) - 1.0).abs() < 0.005, "{seen}");
    let edge = mesh(0, 2).points(1);
    assert_eq!(edge.len() as u32, mesh(0, 1).count);

    // The same question has the same answer, at the same place.
    assert_eq!(mesh(0, 0).vertices, mesh(0, 0).vertices);
    assert_eq!((mesh(2, 0).count, mesh(0, 3).count), (0, 0));
    assert!(mesh(2, 0).vertices.is_null());
}

#[test]
fn poses_come_from_the_tracking() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);
    let poses = |origin: i32| {
        let mut poses = [TrackedPose { result: -5, ..TrackedPose::NONE }; 5];
        call!(system, GetDeviceToAbsoluteTrackingPose(origin, 0.0f32, poses.as_mut_ptr(), 4u32));
        poses
    };
    wait_until("the headset has its place", || close(poses(2)[0].matrix.0[1][3], 1.7));
    let raw = poses(2);
    assert!(raw[..3].iter().all(|pose| pose.valid && pose.connected && pose.result == 200), "{raw:?}");
    assert!(close(raw[1].matrix.0[0][3], -0.2) && close(raw[2].matrix.0[0][3], 0.2));
    // SteamVR gives places without a device a matrix that changes nothing.
    assert_eq!(raw[3], TrackedPose::NONE);
    assert_eq!(raw[3].matrix, Matrix34::IDENTITY);
    assert_eq!(raw[4].result, -5, "only as many as there is room for");

    // Sitting down: the seated origin goes to where the head is.  (Newer
    // versions have that in IVRChaperone.)
    call!(game.object("IVRSystem_019"), ResetSeatedZeroPose());
    wait_until("the head is at the origin", || close(poses(0)[0].matrix.0[1][3], 0.0));
    let seated = call!(system, GetSeatedZeroPoseToStandingAbsoluteTrackingPose() -> struct Matrix34);
    assert!(close(seated.0[1][3], 1.7), "{seated:?}");
    assert_eq!(call!(system, GetRawZeroPoseToStandingAbsoluteTrackingPose() -> struct Matrix34), Matrix34::IDENTITY);

    // Something that a controller holds, one metre ahead of it.
    let controller = TrackedPose { angular_velocity: Vector3([0.0, 1.0, 0.0]), ..raw[1] };
    let mut offset = Matrix34::IDENTITY;
    offset.0[2][3] = -1.0;
    let mut held = TrackedPose::NONE;
    call!(system, ApplyTransform(&mut held, &controller, &offset));
    assert!(close(held.matrix.0[2][3], controller.matrix.0[2][3] - 1.0) && close(held.velocity.0[0], -1.0), "{held:?}");
    call!(system, ApplyTransform(std::ptr::null_mut::<TrackedPose>(), &controller, &offset));
}

#[test]
fn devices_have_hands_and_an_order() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);
    let role = |role: i32| call!(system, GetTrackedDeviceIndexForControllerRole(role) -> u32);
    assert_eq!((role(1), role(2), role(0), role(3)), (LEFT, RIGHT, NO_DEVICE, NO_DEVICE));
    assert_eq!(call!(system, GetControllerRoleForTrackedDeviceIndex(RIGHT) -> i32), 2);
    assert_eq!(call!(system, GetControllerRoleForTrackedDeviceIndex(HEADSET) -> i32), 0);
    for (device, class) in [(HEADSET, 1), (LEFT, 2), (3, 0), (63, 0), (64, 0), (NO_DEVICE, 0)] {
        assert_eq!(call!(system, GetTrackedDeviceClass(device) -> i32), class, "{device}");
        assert_eq!(call!(system, IsTrackedDeviceConnected(device) -> bool), class != 0, "{device}");
    }

    // From right to left, seen from the headset.
    let sorted = |from: u32, room: u32| {
        let mut devices = [99u32; 4];
        let count = call!(system, GetSortedTrackedDeviceIndicesOfClass(2i32, devices.as_mut_ptr(), room, from) -> u32);
        (count, devices)
    };
    wait_until("the controllers have their places", || sorted(HEADSET, 4) == (2, [RIGHT, LEFT, 99, 99]));
    assert_eq!(sorted(HEADSET, 1), (2, [RIGHT, 99, 99, 99]), "the number there would be");
    assert_eq!(sorted(NO_DEVICE, 4).0, 2);
    // Somebody who looks the other way has them the other way round.
    let behind = Pose { orientation: glam::Quat::from_rotation_y(std::f32::consts::PI), ..Pose::identity_valid() };
    test.set_pose(HEADSET, behind);
    wait_until("the user has turned round", || sorted(HEADSET, 4).1 == [LEFT, RIGHT, 99, 99]);

    let activity = |device: u32| call!(system, GetTrackedDeviceActivityLevel(device) -> i32);
    assert_eq!((activity(3), activity(64)), (0, -1));

    test.set_connected(LEFT, false);
    assert_eq!(wait_for_event(&system, 101).device, LEFT);
    assert_eq!(role(1), NO_DEVICE, "it isn't there");
}

#[test]
fn properties_have_types_and_sizes() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);

    let string = |device: u32, property: i32, room: u32| {
        let (mut buffer, mut error) = ([0xAAu8; 64], -1);
        let size = call!(system, GetStringTrackedDeviceProperty(device, property, buffer.as_mut_ptr().cast::<c_char>(), room, &mut error) -> u32);
        (error, size, if room == 0 { String::new() } else { written(&buffer) })
    };
    const SERIAL: i32 = 1002;
    const IS_WIRELESS: i32 = 1010;
    assert_eq!(string(LEFT, SERIAL, 64), (0, 10, "TEST-LEFT".into()));
    assert_eq!(string(LEFT, SERIAL, 10), (0, 10, "TEST-LEFT".into()));
    assert_eq!(string(LEFT, SERIAL, 9), (3, 10, String::new()), "too little room: how much is needed");
    assert_eq!(string(LEFT, SERIAL, 0), (3, 10, String::new()));
    assert_eq!(string(LEFT, 9999, 64), (4, 0, String::new()));
    assert_eq!(string(7, SERIAL, 64), (5, 0, String::new()));
    assert_eq!(string(64, SERIAL, 64), (5, 0, String::new()));

    let float = |device: u32, property: i32| {
        let mut error = -1;
        (call!(system, GetFloatTrackedDeviceProperty(device, property, &mut error) -> f32), error)
    };
    assert_eq!(float(HEADSET, 2002), (90.0, 0), "refresh rate");
    let (ipd, error) = float(HEADSET, 2003);
    assert!(close(ipd, 0.063) && error == 0, "{ipd} {error}");
    assert_eq!(float(LEFT, SERIAL), (0.0, 3), "text is larger than a number");
    // `Prop_SecondsFromVsyncToPhotons_Float`: ALVR's driver says 0.
    assert_eq!(float(HEADSET, 2001), (0.011, 0));
    test.set_property(HEADSET, 2001, PropertyValue::float(0.004));
    wait_until("the driver's delay counts", || float(HEADSET, 2001) == (0.004, 0));
    test.set_property(HEADSET, 2001, PropertyValue::float(0.0));
    wait_until("0 isn't a delay", || float(HEADSET, 2001) == (0.011, 0));
    let mut error = -1;
    assert_eq!(call!(system, GetInt32TrackedDeviceProperty(LEFT, 3007i32, &mut error) -> i32), 1, "its hand");
    assert_eq!(error, 0);
    call!(system, GetInt32TrackedDeviceProperty(HEADSET, 2002i32, &mut error) -> i32);
    assert_eq!(error, 1, "it has another type");
    assert!(!call!(system, GetBoolTrackedDeviceProperty(LEFT, IS_WIRELESS, std::ptr::null_mut::<i32>()) -> bool), "no interest in the error");

    let array = |property: i32, tag: u32, room: u32| {
        let (mut buffer, mut error) = ([0u8; 64], -1);
        let size = call!(system, GetArrayTrackedDeviceProperty(LEFT, property, tag, buffer.as_mut_ptr().cast::<c_void>(), room, &mut error) -> u32);
        (size, error, buffer[..size as usize].to_vec())
    };
    assert_eq!(array(SERIAL, 5, 64), (10, 0, b"TEST-LEFT\0".to_vec()));
    assert_eq!(array(SERIAL, 5, 4), (0, 3, Vec::new()));
    assert_eq!(array(SERIAL, 1, 64), (0, 1, Vec::new()));

    assert_eq!(text(call!(system, GetPropErrorNameFromEnum(4i32) -> *const c_char)), "TrackedProp_UnknownProperty");
    assert_eq!(text(call!(system, GetEventTypeNameFromEnum(100i32) -> *const c_char)), "VREvent_TrackedDeviceActivated");
    assert_eq!(text(call!(system, GetButtonIdNameFromEnum(33i32) -> *const c_char)), "k_EButton_Axis1");
}

#[test]
fn limits_of_the_user_change_what_is_drawn() {
    let library = Library::load();
    let mut options = TestOptions::default();
    options.config.compositor.render_scale = 0.5;
    // A world half as large, so the user has twice their size.
    options.config.compositor.world_scale = 0.5;
    options.config.compositor.field_of_view = 0.5;
    let test = TestRuntime::with(options);
    let geometry = test.display().geometry();
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);

    let (mut left, mut right, mut top, mut bottom) = (0f32, 0f32, 0f32, 0f32);
    call!(system, GetProjectionRaw(0i32, &mut left, &mut right, &mut top, &mut bottom));
    let lens = geometry.eyes[0].fov;
    let half = |edge: f32| (edge.atan() / 2.0).tan();
    assert!(close(left, half(lens.left)) && close(right, half(lens.right)), "{left} {right}");

    // Half as many pixels for each angle, and less to draw.
    let (mut width, mut height) = (0u32, 0u32);
    call!(system, GetRecommendedRenderTargetSize(&mut width, &mut height));
    let expected = geometry.recommended_size[0] as f32 * 0.5 * (right - left) / (lens.right - lens.left);
    assert!((width as f32 - expected).abs() <= 2.0, "{width} instead of {expected}");

    // A user of twice the size: eyes further apart, and everything further
    // away than it is.
    let to_head = call!(system, GetEyeToHeadTransform(1i32) -> struct Matrix34);
    assert!(close(to_head.0[0][3], 0.063));
    let mut error = -1;
    assert!(close(call!(system, GetFloatTrackedDeviceProperty(HEADSET, 2003i32, &mut error) -> f32), 0.126));
    wait_until("the controller has its place", || {
        let mut poses = [TrackedPose::NONE; 2];
        call!(system, GetDeviceToAbsoluteTrackingPose(2i32, 0.0f32, poses.as_mut_ptr(), 2u32));
        close(poses[1].matrix.0[0][3], -0.4) && close(poses[1].matrix.0[1][3], 2.2)
    });

    // The middle of the lens shows the middle of the image, its edge
    // nothing.
    let middle = [-lens.left / (lens.right - lens.left), 0.5f32];
    let mut distorted = [[0f32; 2]; 3];
    assert!(call!(system, ComputeDistortion(0i32, middle[0], middle[1], &mut distorted) -> bool));
    assert!(close(distorted[1][0], -left / (right - left)) && close(distorted[1][1], 0.5), "{distorted:?}");
    let places = [Vector2(middle), Vector2([0.0, 0.0])];
    let mut set = [Vector2([9.0; 2]); 2];
    assert!(call!(system, ComputeDistortionSet(0i32, 1u32, true, 2u32, places.as_ptr(), set.as_mut_ptr()) -> bool));
    assert!(close(set[0].0[1], 0.0) && set[1].0[0] < -1.0 && set[1].0[1] > 1.0, "{set:?}");
}

#[test]
fn old_programs_make_controllers_vibrate() {
    let library = Library::load();
    let test = TestRuntime::start();
    // (The runtime ignores it from a game that isn't in front.)
    let game = library.start(OVERLAY).expect("VR");
    let system = game.object("IVRSystem_019");
    call!(system, TriggerHapticPulse(RIGHT, 0u32, 2000u16));
    call!(system, TriggerHapticPulse(RIGHT, 0u32, 0u16));
    call!(system, TriggerHapticPulse(77u32, 0u32, 2000u16));
    wait_until("a vibration", || !test.vibrations().is_empty());
    std::thread::sleep(Duration::from_millis(20));
    let vibrations = test.vibrations();
    assert_eq!(vibrations.len(), 1, "{vibrations:?}");
    assert_eq!(vibrations[0].device, RIGHT);
    assert_eq!((vibrations[0].event.duration_secs, vibrations[0].event.amplitude), (0.005, 0.5));

    // No controller, no state; and nothing is written for impossible ones.
    let mut state = ControllerState { packet: 7, ..Default::default() };
    assert!(!call!(system, GetControllerState(3u32, &mut state, 64u32) -> bool));
    assert_eq!(state.packet, 0);
    state.packet = 7;
    assert!(!call!(system, GetControllerState(64u32, &mut state, 64u32) -> bool));
    assert_eq!(state.packet, 7);
}

#[test]
fn programs_are_told_to_quit_and_to_pause() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let system = game.object(CURRENT);
    assert!(next_event(&system).is_none(), "what was there before is no news");
    assert!(call!(system, ShouldApplicationPause() -> bool), "it doesn't draw yet");
    assert!(!call!(system, IsInputAvailable() -> bool));

    let session = test.manager.sessions()[0].session;
    test.manager.quit_session(session).expect("it is there");
    let quit = wait_for_event(&system, 700);
    assert_eq!(quit.data[0] as u32, std::process::id());
    call!(system, AcknowledgeQuit_Exiting());
    assert!(next_event(&system).is_none(), "once is enough");
}

#[test]
fn a_game_may_leave_vr_while_it_loads_and_come_back() {
    let library = Library::load();
    let test = TestRuntime::start();
    for visit in 1..=4 {
        let game = library.start(SCENE).unwrap_or_else(|code| panic!("visit {visit}: error {code}"));
        let (system, compositor) = (game.object(CURRENT), game.object("IVRCompositor_029"));
        let mut pose = TrackedPose::NONE;
        for _ in 0..3 {
            assert_eq!(call!(compositor, WaitGetPoses(&mut pose, 1u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 0);
        }
        let quit = std::iter::from_fn(|| next_event(&system)).find(|event| event.kind == 700);
        assert!(quit.is_none(), "visit {visit}: nobody asks it to quit");
        assert_eq!(test.manager.sessions().len(), 1, "visit {visit}");
        assert!(test.manager.closing_by_user().is_empty());
        drop(game);
        wait_until("the session is gone", || test.manager.sessions().is_empty());
    }
}

#[test]
fn files_and_versions_are_named() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(UTILITY).expect("VR");
    let system = game.object(CURRENT);
    let mut paths = [0u8; 2048];
    let size = call!(system, GetAppContainerFilePaths(paths.as_mut_ptr().cast::<c_char>(), paths.len() as u32) -> u32);
    let paths = written(&paths);
    assert_eq!(size as usize, paths.len() + 1);
    assert!(paths.split(';').any(|path| path.ends_with(if cfg!(windows) { "openvrx_openvr.dll" } else { "openvrx_openvr.so" })), "{paths}");
    assert_eq!(text(call!(system, GetRuntimeVersion() -> *const c_char)), env!("CARGO_PKG_VERSION"));

    // The graphics card with the headset, for every interface that has a
    // name for it.
    let mut index = -5;
    call!(system, GetDXGIOutputInfo(&mut index));
    assert_eq!(index >= 0, cfg!(windows), "{index}");
    let device = |kind: i32| {
        let mut device = 1u64;
        call!(system, GetOutputDevice(&mut device, kind, std::ptr::null_mut::<c_void>()));
        device
    };
    assert_eq!(device(0) != 0, cfg!(windows), "there is no Direct3D on Linux");
    assert_eq!((device(1), device(4)), (device(0), device(0)));
    assert_eq!((device(2), device(3), device(77)), (0, 0, 0), "Vulkan needs the program's instance");
}
