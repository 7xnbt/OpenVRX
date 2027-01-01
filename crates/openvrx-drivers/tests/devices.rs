//! What a driver's devices become in the runtime, and what comes back.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::f32::consts::FRAC_PI_2;
use std::time::{Duration, Instant};

use common::{assert_near, wait_until, Place, Started};
use glam::{Quat, Vec3};
use openvrx_core::components::{ComponentKind, HapticEvent, BONE_COUNT};
use openvrx_core::device::{BatteryStatus, DeviceClass, Handedness};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::{RuntimeEvent, TrackingResult};
use openvrx_drivers::{HostEvent, SettingValue};

/// A driver with these devices, up and running.
fn with_devices(place: &Place, devices: &str) -> Started {
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", devices);
    started.set("mine", "display", "panel");
    started.run("mine");
    started
}

/// Ask for the events a driver got until there is one like this.
#[track_caller]
fn wait_for_event(started: &Started, device: &DeviceEntry, event: &str) {
    let mut all = Vec::new();
    wait_until(&format!("the driver gets `{event}`"), || {
        all.extend(started.ask(device, "events").lines().map(str::to_owned));
        all.iter().any(|line| line == event)
    });
}

#[test]
fn steam_links_driver_finds_what_it_calls_and_steam_hears_of_it() {
    let place = Place::new("steam_links_driver_finds_what_it_calls");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "steam_link", true);
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.run("mine");
    started.assert_checked("mine", 100);
    for what in ["no application shows the scene", "reading it", "filing the connection", "whether Steam runs"] {
        wait_until(what, || started.log("mine").iter().any(|line| line.starts_with(&format!("ok: {what}"))));
    }
    let ready = HostEvent::SteamLinkReady { driver: "mine".into(), connection: "~test~".into() };
    let mut events = Vec::new();
    wait_until("Steam is to be told", || {
        events.extend(started.events());
        events.contains(&ready)
    });
    assert_eq!(events.iter().filter(|event| matches!(event, HostEvent::SteamLinkReady { .. })).count(), 1, "once, for one change");
}

#[test]
fn a_driver_finds_everything_it_expects() {
    let place = Place::new("a_driver_finds_everything_it_expects");
    let started = with_devices(&place, "headset left right tracker");
    for (number, device) in ["mine-headset", "mine-left", "mine-right", "mine-tracker"].into_iter().enumerate() {
        assert_eq!(started.device(device).tracked_index(), Some(number as u32));
    }
    started.assert_checked("mine", 150);
    let status = started.status("mine");
    assert!(status.loaded());
    assert_eq!(status.device_count, 4);
    assert_eq!(status.message, "it is running");
    assert_eq!(status.interfaces, ["IServerTrackedDeviceProvider_004", "ITrackedDeviceServerDriver_005", "IVRDisplayComponent_003"]);
    assert_eq!(status.refused_interfaces, ["IVRNothing_001", "IVRServerDriverHost_004", "IVRServerDriverHost_006 "]);
}

/// SteamVR gives a controller that fits both hands one of them, and so does
/// OpenVRX: programs see the hand, and one that a controller is made for
/// isn't given to another.
#[test]
fn a_controller_for_either_hand_is_given_one() {
    let place = Place::new("a_controller_for_either_hand_is_given_one");
    let started = with_devices(&place, "headset right wand");
    let wand = started.device("mine-wand");
    let hint = || wand.with_properties(|all| all.int32(3007));
    // The property comes first, and what programs are told right after it.
    wait_until("the wand has a hand", || matches!(wand.descriptor().handedness, Some(Handedness::Left | Handedness::Right)));
    assert_eq!(hint(), Some(1), "the right hand is taken");
    assert_eq!(wand.descriptor().handedness, Some(Handedness::Left));
    assert_eq!(started.device("mine-right").with_properties(|all| all.int32(3007)), Some(2));
}

#[test]
fn a_controller_is_described_by_its_properties() {
    let place = Place::new("a_controller_is_described_by_its_properties");
    let started = with_devices(&place, "left right tracker");
    let left = started.device("mine-left");
    let descriptor = left.descriptor();
    assert_eq!(descriptor.class, DeviceClass::Controller);
    assert_eq!((descriptor.model.as_str(), descriptor.manufacturer.as_str()), ("Test Controller", "OpenVRX"));
    assert_eq!((descriptor.tracking_system.as_str(), descriptor.provider.as_str()), ("test", "mine"));
    assert_eq!((descriptor.firmware.as_str(), descriptor.handedness), ("1.2.3", Some(Handedness::Left)));
    assert_eq!(descriptor.appearance.render_model.as_deref(), Some("{test}controller"));
    assert_eq!(descriptor.appearance.icon_driver.as_deref(), Some("test"));
    assert_eq!(left.battery(), Some(BatteryStatus { level: Some(0.5), charging: false }));
    assert_eq!(left.with_properties(|all| all.string(7000).map(str::to_owned)).as_deref(), Some("test_controller"));
    assert_eq!(started.device("mine-right").descriptor().handedness, Some(Handedness::Right));

    let tracker = started.device("mine-tracker");
    assert_eq!((tracker.descriptor().class, tracker.battery()), (DeviceClass::GenericTracker, None));
    assert_eq!(tracker.tracked_index(), Some(3), "the headset's place stays free");
}

/// SteamVR takes the kind of controller from the input profile when the
/// driver doesn't say; games made with Unity leave out devices without one.
#[test]
fn a_device_without_a_kind_gets_the_one_of_its_input_profile() {
    let place = Place::new("a_device_without_a_kind_gets_the_one_of_its_input_profile");
    let started = with_devices(&place, "headset left");
    let kind = |serial| started.device(serial).with_properties(|all| all.string(7000).map(str::to_owned));
    assert_eq!(kind("mine-headset").as_deref(), Some("test_headset"));
    assert_eq!(kind("mine-left").as_deref(), Some("test_controller"), "the driver's own stays");
}

/// ALVR's headset has neither a kind nor an input profile.  SteamVR calls it
/// `oculus_hmd` then, after its tracking system.
#[test]
fn a_device_without_a_kind_or_a_profile_goes_by_its_tracking_system() {
    let place = Place::new("a_device_without_a_kind_or_a_profile_goes_by_its_tracking_system");
    let started = with_devices(&place, "plain-headset left");
    let headset = started.device("mine-plain-headset");
    let kind = || headset.with_properties(|all| all.string(7000).map(str::to_owned));
    wait_until("the headset has a kind", || kind().is_some());
    assert_eq!(kind().as_deref(), Some("oculus_hmd"));

    // What the driver says later counts, and an empty kind is none.
    assert_eq!(started.ask(&headset, "text 1037 {mine}/input/headset_profile.json"), "error 0");
    assert_eq!(kind().as_deref(), Some("test_headset"), "the profile's");
    assert_eq!(started.ask(&headset, "text 7000 own_headset"), "error 0");
    assert_eq!(kind().as_deref(), Some("own_headset"), "the driver's own");
    assert_eq!(started.ask(&headset, "text 7000 "), "error 0");
    assert_eq!(kind().as_deref(), Some("oculus_hmd"), "none again");
}

/// Programs that look at a device as soon as they hear of it find its kind.
#[test]
fn a_device_has_its_kind_when_programs_learn_of_it() {
    let place = Place::new("a_device_has_its_kind_when_programs_learn_of_it");
    let started = with_devices(&place, "left");
    let mut events = started.runtime.events().subscribe();
    assert_eq!(started.ask(&started.device("mine-left"), "add plain-headset mine-late"), "added");
    let mut kind = None;
    wait_until("the headset is there", || {
        while let Ok(event) = events.try_recv() {
            let RuntimeEvent::DeviceActivated { device } = event else { continue };
            let entry = started.runtime.registry().get(device).expect("it was just announced");
            // The news of the other one may still be on its way.
            if entry.descriptor().serial != "mine-late" {
                continue;
            }
            kind = Some(entry.with_properties(|all| all.string(7000).map(str::to_owned)));
        }
        kind.is_some()
    });
    assert_eq!(kind.flatten().as_deref(), Some("oculus_hmd"));
}

/// ALVR lets its user choose which headset and controllers the icons show,
/// and gives the files themselves.
#[test]
fn the_status_icons_a_driver_names_are_known() {
    let place = Place::new("the_status_icons_a_driver_names_are_known");
    let started = with_devices(&place, "plain-headset left");
    let headset = started.device("mine-plain-headset");
    let icons = || headset.descriptor().appearance.status_icons;
    wait_until("the icons are known", || icons().len() == 4);
    let icon = |state| icons().get(&format!("Prop_NamedIconPathDevice{state}_String")).cloned();
    assert_eq!(icon("Off").as_deref(), Some("{oculus}/icons/quest_headset_off.png"));
    assert_eq!(icon("Ready").as_deref(), Some("{oculus}/icons/quest_headset_ready.png"));
    assert_eq!(icon("StandbyAlert").as_deref(), Some("{oculus}/icons/quest_headset_standby_alert.gif"));
    assert_eq!(headset.descriptor().appearance.icon_driver.as_deref(), Some("oculus"));

    // A driver may change them while the device is in use.
    assert_eq!(started.ask(&headset, "text 5007 {oculus}/icons/quest_headset_standby.png"), "error 0");
    assert_eq!(icon("Standby").as_deref(), Some("{oculus}/icons/quest_headset_standby.png"));
    assert_eq!(started.ask(&headset, "text 5001 "), "error 0");
    assert_eq!(icon("Off"), None);
}

#[test]
fn components_have_the_values_the_driver_gave_them() {
    let place = Place::new("components_have_the_values_the_driver_gave_them");
    let started = with_devices(&place, "left");
    let left = started.device("mine-left");
    let components = left.components();
    assert_eq!(components.len(), 6, "the ones that were refused aren't there");
    for (path, kind, value) in [
        ("/input/a/click", ComponentKind::Boolean, 1.0),
        ("/input/trigger/value", ComponentKind::ScalarOneSided, 0.75),
        ("/input/joystick/x", ComponentKind::ScalarTwoSided, -0.5),
    ] {
        let component = components.find(path).unwrap();
        assert_eq!((component.kind, component.value()), (kind, value), "{path}");
    }
    assert_eq!(components.find("/output/haptic").unwrap().kind, ComponentKind::Haptic);

    let hand = components.find("/input/skeleton/left").unwrap().skeleton().unwrap();
    assert_eq!((hand.with_controller.len(), hand.without_controller.len()), (BONE_COUNT, BONE_COUNT));
    assert_near(hand.with_controller[30].position, [0.3, 0.0, 0.0]);
    assert_near(hand.without_controller[30].position, [0.6, 0.0, 0.0]);
    // The driver's order is w, x, y, z; here w comes last.
    for (bone, rotation) in [(4, [0.0, 0.0, 0.0, 1.0]), (5, [1.0, 0.0, 0.0, 0.0]), (6, [0.0, 1.0, 0.0, 0.0]), (7, [0.0, 0.0, 1.0, 0.0])] {
        assert_eq!(hand.with_controller[bone].rotation, rotation);
    }

    let tip = components.find("/pose/tip").unwrap().offset().unwrap();
    assert_near(tip.position, [0.01, 0.02, 0.03]);
    assert!(Quat::from_array(tip.rotation).dot(Quat::from_rotation_x(FRAC_PI_2)).abs() > 0.9999, "{tip:?}");

    assert_eq!(started.ask(&left, "press 0"), "error 0");
    assert_eq!(started.ask(&left, "pull 0.25"), "error 0");
    assert_eq!(components.find("/input/a/click").unwrap().value(), 0.0);
    assert_eq!(components.find("/input/trigger/value").unwrap().value(), 0.25);
}

#[test]
fn poses_are_those_of_the_hand_in_the_room() {
    let place = Place::new("poses_are_those_of_the_hand_in_the_room");
    let started = with_devices(&place, "headset left tracker");
    let left = started.device("mine-left");
    wait_until("the controller has a pose", || left.pose().result == TrackingResult::Valid);
    // The driver's numbers are in `Device::pose` of the test driver.  The
    // hand is half a metre behind the measured point, at (0, 1, -1.5) in the
    // driver's space.  A quarter turn about y takes -z to -x.
    let pose = left.pose();
    assert_near(pose.position.to_array(), [8.5, 1.0, 0.0]);
    let turned = Quat::from_rotation_y(FRAC_PI_2) * Quat::from_rotation_z(FRAC_PI_2);
    assert!(pose.orientation.dot(turned).abs() > 0.9999, "{pose:?}");
    // The measured point moves by (0, 0, -1), and turning takes the hand
    // another metre a second along x.
    assert_near(pose.linear_velocity.to_array(), [-1.0, 0.0, -1.0]);
    assert_near(pose.angular_velocity.to_array(), [0.0, 2.0, 0.0]);

    let tracker = started.device("mine-tracker");
    wait_until("the tracker has a pose", || tracker.pose().result == TrackingResult::OutOfRange);
    assert!(tracker.connected());
    let headset = started.device("mine-headset");
    wait_until("the headset has a pose", || headset.pose().position == Vec3::new(0.0, 1.7, 0.0));

    let (before, start) = (left.pose_updates(), Instant::now());
    std::thread::sleep(Duration::from_millis(300));
    let rate = (left.pose_updates() - before) as f32 / start.elapsed().as_secs_f32();
    assert!(rate > 50.0, "{rate} poses a second; the driver sends up to 500");
}

#[test]
fn drivers_see_the_poses_of_all_devices() {
    let place = Place::new("drivers_see_the_poses_of_all_devices");
    let started = with_devices(&place, "headset left tracker");
    let (headset, left) = (started.device("mine-headset"), started.device("mine-left"));
    for device in [&headset, &left, &started.device("mine-tracker")] {
        wait_until("every device has a pose", || device.pose_updates() > 0);
    }
    let answer = started.ask(&headset, "poses");
    let poses: Vec<&str> = answer.lines().collect();
    assert!(poses[0].contains("matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 1.7], [0.0, 0.0, 1.0, 0.0]]"), "{answer}");
    for (pose, end) in poses.iter().zip([
        "result: 200, valid: true, connected: true }",
        "result: 200, valid: true, connected: true }",
        "result: 201, valid: false, connected: true }",
        "valid: false, connected: false }",
    ]) {
        assert!(pose.ends_with(end), "{answer}");
    }
    assert!(poses[1].contains("angular_velocity: [0.0, 2.0"), "{answer}");
}

#[test]
fn a_vibration_reaches_the_motor_it_is_for() {
    let place = Place::new("a_vibration_reaches_the_motor_it_is_for");
    let started = with_devices(&place, "left right tracker");
    let (left, right) = (started.device("mine-left"), started.device("mine-right"));
    let driver = started.host.provider("mine").unwrap();
    let pulse = HapticEvent { duration_secs: 0.25, frequency_hz: 150.0, amplitude: 0.5 };
    assert!(driver.trigger_haptic(left.id(), None, pulse));
    wait_for_event(&started, &left, "vibrate mine-left true 0.25 150 0.5");
    let motor = right.components().all().iter().position(|c| c.kind == ComponentKind::Haptic).unwrap() as u32;
    assert!(driver.trigger_haptic(right.id(), Some(motor), pulse));
    wait_for_event(&started, &left, "vibrate mine-right true 0.25 150 0.5");

    assert!(!driver.trigger_haptic(right.id(), Some(motor + 1), pulse), "that one can't vibrate");
    assert!(!driver.trigger_haptic(started.device("mine-tracker").id(), None, pulse), "it has no motor");
}

#[test]
fn a_device_that_is_away_comes_back_as_the_same_one() {
    let place = Place::new("a_device_that_is_away_comes_back_as_the_same_one");
    let started = with_devices(&place, "left");
    let left = started.device("mine-left");
    wait_until("it has a pose", || left.pose().result == TrackingResult::Valid);
    started.ask(&left, "connected 0");
    wait_until("it's away", || !left.connected());
    assert_eq!(left.pose().result, TrackingResult::OutOfRange);
    assert_eq!(started.runtime.registry().get_by_serial("mine-left").map(|device| device.id()), Some(left.id()));
    started.ask(&left, "connected 1");
    wait_until("it's back", || left.connected() && left.pose().result == TrackingResult::Valid);
}

/// A driver whose radio has trouble says for a moment that the headset isn't
/// connected.  Its picture mustn't go away for that.
#[test]
fn a_headset_that_is_away_for_a_moment_keeps_its_picture() {
    let place = Place::new("a_headset_that_is_away_for_a_moment_keeps_its_picture");
    let started = with_devices(&place, "headset left");
    let headset = started.device("mine-headset");
    wait_until("it is tracked", || headset.pose().result == TrackingResult::Valid);
    let mut events = started.runtime.events().subscribe();
    started.ask(&headset, "connected 0");
    std::thread::sleep(Duration::from_millis(300));
    assert!(headset.connected());
    started.ask(&headset, "connected 1");
    wait_until("it is tracked again", || headset.pose().result == TrackingResult::Valid);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, RuntimeEvent::DeviceUpdated { device, .. } if device == headset.id()), "nobody hears of it");
    }

    // One that stays away is gone, and can come back.
    let away = Instant::now();
    started.ask(&headset, "connected 0");
    std::thread::sleep(Duration::from_millis(100));
    started.ask(&headset, "silent 1");
    wait_until("it is disconnected", || !headset.connected());
    assert!(away.elapsed() > Duration::from_secs(8), "{:?}", away.elapsed());
    started.ask(&headset, "silent 0");
    started.ask(&headset, "connected 1");
    wait_until("it is back", || headset.connected() && headset.pose().result == TrackingResult::Valid);
}

#[test]
fn a_device_that_rests_stays_connected() {
    let place = Place::new("a_device_that_rests_stays_connected");
    let started = with_devices(&place, "left");
    let left = started.device("mine-left");
    wait_until("it has a pose", || left.pose().result == TrackingResult::Valid);
    started.ask(&left, "silent 1");
    // The runtime drops other devices after a second without news.
    std::thread::sleep(Duration::from_millis(1500));
    let before = left.pose_updates();
    started.runtime.housekeeping_tick();
    std::thread::sleep(Duration::from_millis(100));
    assert!(left.connected() && left.activated());
    assert_eq!(left.pose_updates(), before, "it was silent");
}

#[test]
fn devices_can_be_added_at_any_time_but_not_twice() {
    let place = Place::new("devices_can_be_added_at_any_time_but_not_twice");
    let started = with_devices(&place, "headset left");
    let left = started.device("mine-left");
    assert_eq!(started.ask(&left, "add tracker late-1"), "added");
    let late = started.device("late-1");
    assert_eq!(late.tracked_index(), Some(2));

    assert_eq!(started.ask(&left, "add tracker late-1"), "refused");
    let message = started.status("mine").message;
    assert!(message.contains("the device `late-1` is left out: the serial number `late-1` is taken by a device of `mine`"), "{message}");
    assert_eq!(started.ask(&left, "add headset second"), "refused");
    let message = started.status("mine").message;
    assert!(message.contains("there is a headset already"), "{message}");
    assert_eq!(started.status("mine").device_count, 3);
}

#[test]
fn a_serial_number_of_another_driver_is_taken_too() {
    let place = Place::new("a_serial_number_of_another_driver_is_taken_too");
    place.install("other", "");
    let started = with_devices(&place, "left");
    started.set("other", "devices", "left");
    started.run("other");
    let theirs = started.device("other-left");
    assert_eq!(started.ask(&theirs, "add tracker mine-left"), "refused");
    assert!(started.status("other").message.contains("is taken by a device of `mine`"));
    assert_eq!(started.device("mine-left").descriptor().provider, "mine");
}

#[test]
fn news_goes_in_both_directions() {
    let place = Place::new("news_goes_in_both_directions");
    place.install("other", "");
    let started = with_devices(&place, "headset");
    started.set("other", "devices", "tracker");
    started.run("other");
    let (headset, other) = (started.device("mine-headset"), started.device("other-tracker"));
    let mut runtime_events = started.runtime.events().subscribe();

    // What one driver changes, all others hear of.
    assert_eq!(started.ask(&headset, "ipd 0.07"), "error 0");
    for (device, name) in [(&headset, "the driver itself"), (&other, "the other driver")] {
        let mut all = Vec::new();
        wait_until(&format!("{name} hears of the pupil distance"), || {
            all.extend(started.ask(device, "events").lines().map(str::to_owned));
            ["property 0 0x100000000 2003", "ipd 0.07"].iter().all(|event| all.iter().any(|line| line == event))
        });
    }
    let property = |event| matches!(event, RuntimeEvent::PropertyChanged { device, property: 2003, .. } if device == headset.id());
    wait_until("the runtime hears of it", || runtime_events.try_recv().is_ok_and(property));

    // Settings: `VREvent_SteamVRSectionSettingChanged` is 857, and one of a
    // driver 872.
    assert_eq!(started.ask(&headset, "setting 3"), "error 0");
    wait_for_event(&started, &other, "event 872 -1");
    assert_eq!(started.host.setting("driver_mine", "asked").and_then(|value| as_number(&value)), Some(3.0));
    started.host.set_setting("steamvr", "something", true.into()).unwrap();
    wait_for_event(&started, &headset, "event 857 -1");

    assert_eq!(started.ask(&headset, "battery 0.1"), "error 0");
    assert_eq!(headset.battery(), Some(BatteryStatus { level: Some(0.1), charging: false }));
}

/// SteamVR tells its drivers with `VREvent_StatusUpdate` (900) that VR is
/// ready once there is a headset; the PS VR2's driver waits for it.  State 3
/// is `VRState_Ready`.  Every driver hears it, the headset's own too.
#[test]
fn drivers_hear_that_vr_is_ready_once_there_is_a_headset() {
    let place = Place::new("drivers_hear_that_vr_is_ready_once_there_is_a_headset");
    place.install("other", "");
    let started = with_devices(&place, "headset");
    started.set("other", "devices", "tracker");
    started.run("other");
    let (headset, other) = (started.device("mine-headset"), started.device("other-tracker"));
    wait_for_event(&started, &headset, "status 3");
    wait_for_event(&started, &other, "status 3");
    // Only once, as long as nothing changes.
    std::thread::sleep(Duration::from_millis(100));
    assert!(!started.ask(&other, "events").lines().any(|line| line.starts_with("status ")));
}

/// Without a headset nobody is told anything.
#[test]
fn without_a_headset_vr_is_not_said_to_be_ready() {
    let place = Place::new("without_a_headset_vr_is_not_said_to_be_ready");
    let started = with_devices(&place, "tracker");
    let tracker = started.device("mine-tracker");
    let mut all = Vec::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        all.extend(started.ask(&tracker, "events").lines().map(str::to_owned));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!all.iter().any(|line| line.starts_with("status ")), "{all:?}");
}

fn as_number(value: &SettingValue) -> Option<f32> {
    match value {
        SettingValue::Int32(value) => Some(*value as f32),
        SettingValue::Float(value) => Some(*value),
        _ => None,
    }
}

#[test]
fn a_device_that_cant_be_activated_is_left_out() {
    let place = Place::new("a_device_that_cant_be_activated_is_left_out");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "tracker left");
    started.set("mine", "activate_error", 108);
    started.run("mine");
    started.device("mine-left");
    assert!(started.runtime.registry().get_by_serial("mine-tracker").is_none());
    let status = started.status("mine");
    assert_eq!(status.device_count, 1);
    assert!(status.message.contains("the device mine-tracker couldn't be activated"), "{}", status.message);
}

#[test]
fn what_a_driver_wants_from_the_program_is_passed_on() {
    let place = Place::new("what_a_driver_wants_from_the_program_is_passed_on");
    let started = with_devices(&place, "headset");
    let headset = started.device("mine-headset");
    started.events();
    started.ask(&headset, "restart");
    started.ask(&headset, "quit");
    let events = started.events();
    let driver = || "mine".to_owned();
    assert!(events.contains(&HostEvent::RestartRequested {
        driver: driver(),
        reason: "a new mode".into(),
        executable: "C:\\mode.exe".into(),
        arguments: "-fast".into(),
        folder: "C:\\".into(),
    }));
    assert!(events.contains(&HostEvent::QuitRequested { driver: driver() }), "{events:?}");
    assert!(events.contains(&HostEvent::DeviceEvent { driver: driver(), device: headset.id(), event: 704, data: [0; 48] }));
}

#[test]
fn a_single_device_can_be_turned_off() {
    let place = Place::new("a_single_device_can_be_turned_off");
    let started = with_devices(&place, "left right");
    let left = started.device("mine-left");
    started.device("mine-right");
    started.host.turn_off(left.id()).unwrap();
    // Answered after what came before.
    started.ask(&left, "events");
    started.time_of("mine", "Standby mine-left");
    assert!(!started.log("mine").iter().any(|line| line.contains("Standby mine-right")));
}

#[test]
fn a_device_its_driver_can_turn_off_goes_off_through_its_provider() {
    let place = Place::new("a_device_its_driver_can_turn_off_goes_off_through_its_provider");
    let started = with_devices(&place, "headset left tracker");
    let (left, tracker) = (started.device("mine-left"), started.device("mine-tracker"));
    let can = |device: &DeviceEntry| device.property(1027).and_then(|value| value.as_bool()) == Some(true);
    wait_until("the controller says it can be turned off", || can(&left));
    assert!(!can(&tracker), "the tracker says nothing about it");
    let provider = started.runtime.providers().into_iter().find(|provider| provider.provider_id() == "mine").unwrap();
    assert!(left.connected());
    assert!(provider.turn_off(left.id()), "the request is passed on");
    wait_until("the controller is off", || !left.connected());
    // A device of nobody's isn't turned off.
    assert!(!provider.turn_off(openvrx_core::device::DeviceId(9999)));
    // The tracker hears it too, but this driver leaves its trackers on.
    assert!(provider.turn_off(tracker.id()));
    started.ask(&tracker, "events");
    started.time_of("mine", "Standby mine-tracker");
    assert!(tracker.connected(), "nothing pretends it went off");
}

#[test]
fn moves_of_the_headsets_own_ipd_are_told() {
    let place = Place::new("moves_of_the_headsets_own_ipd_are_told");
    let started = with_devices(&place, "headset");
    let headset = started.device("mine-headset");
    let moves = |events: Vec<HostEvent>| events.into_iter().filter_map(|event| match event {
        HostEvent::HeadsetIpd { metres } => Some(metres),
        _ => None,
    });
    // A distance far from the last one has to stay for a moment first.
    let wait_for_moves = || {
        let mut all = Vec::new();
        wait_until("the move is told", || {
            all.extend(moves(started.events()));
            !all.is_empty()
        });
        all
    };
    wait_until("the headset reports its first IPD", || started.host.headset_ipd() == Some(0.064));
    assert_eq!(moves(started.events()).count(), 0, "the first value isn't a move");
    assert_eq!(started.ask(&headset, "ipd 0.0655"), "error 0");
    assert_eq!(wait_for_moves(), [0.0655]);
    // While the override stands in, the knob still counts, and the host
    // knows the headset's own value.
    started.host.set_ipd_override(Some(0.07));
    assert_eq!(moves(started.events()).count(), 0, "the override is no move of the headset");
    assert_eq!(started.ask(&headset, "ipd 0.062"), "error 0");
    assert_eq!(wait_for_moves(), [0.062]);
    assert_eq!(started.host.headset_ipd(), Some(0.062));
    assert_eq!(headset.ipd(), Some(0.07), "programs see the override");
    // A small one is told at once.
    assert_eq!(started.ask(&headset, "ipd 0.0625"), "error 0");
    assert_eq!(moves(started.events()).collect::<Vec<_>>(), [0.0625]);
}
