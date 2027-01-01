//! What trackers are worn for, and the dead zone of thumbsticks.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::sync::mpsc;
use std::sync::Arc;

use common::{assert_near, wait_until, Place, Started};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::RuntimeEvent;
use openvrx_drivers::{DriverPlaces, HostOptions, SettingValue, TrackerRole};

/// What SteamVR's file says about the trackers of the tests.
const STEAMVR_SETTINGS: &str = r#"{
    "trackers": {
        "/devices/htc/vive_trackermine-tracker": "TrackerRole_LeftFoot",
        "/devices/ALVR/tracker/left_knee": "TrackerRole_LeftKnee",
        "/devices/00liv_virtualcamera/LIV mine-cam": "TrackerRole_Camera"
    }
}"#;

/// A driver with these devices and a SteamVR whose settings have roles for
/// trackers.
fn with_steamvr(place: &Place, devices: &str) -> Started {
    place.install("mine", "");
    let config = place.path().join("steamvr-config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("steamvr.vrsettings"), STEAMVR_SETTINGS).unwrap();
    let (sender, events) = mpsc::channel();
    let options = HostOptions {
        places: DriverPlaces { own: vec![place.path().join("drivers")], steamvr_config: Some(config), ..DriverPlaces::default() },
        data_dir: place.path().join("data"),
        events: Some(sender),
        crashes: Vec::new(),
    };
    let started = Started::new(options, events);
    started.set("mine", "devices", devices);
    started.set("mine", "display", "panel");
    started.run("mine");
    started
}

/// The kind of controller programs see.
fn kind(device: &DeviceEntry) -> Option<String> {
    device.with_properties(|all| all.string(7000).map(str::to_owned))
}

#[track_caller]
fn wait_for_kind(device: &DeviceEntry, wanted: Option<&str>) {
    wait_until(&format!("the kind is {wanted:?}; it is {:?}", kind(device)), || kind(device).as_deref() == wanted);
}

/// Give a tracker a role through the host, by its serial number, as the
/// control panel does.
fn choose(started: &Started, serial: &str, role: TrackerRole) {
    started.host.set_setting("trackers", serial, SettingValue::String(role.setting().to_owned())).unwrap();
}

fn role(started: &Started, serial: &str) -> Option<String> {
    match started.host.setting("trackers", serial)? {
        SettingValue::String(text) => Some(text),
        other => panic!("a role that isn't a text: {other:?}"),
    }
}

#[test]
fn the_roles_from_steamvr_count_and_changes_apply_at_once() {
    let place = Place::new("the_roles_from_steamvr_count_and_changes_apply_at_once");
    let started = with_steamvr(&place, "headset tracker");
    let tracker = started.device("mine-tracker");
    // Before its driver has described it, it's found by its serial number.
    wait_for_kind(&tracker, Some("vive_tracker_left_foot"));

    // As Valve's driver describes a Vive tracker.
    assert_eq!(started.ask(&tracker, "text 1035 htc"), "error 0");
    assert_eq!(started.ask(&tracker, "text 7000 vive_tracker"), "error 0");
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker_left_foot"), "the role from SteamVR's file, under its full name");
    assert_eq!(role(&started, "mine-tracker").as_deref(), Some("TrackerRole_LeftFoot"));

    let mut events = started.runtime.events().subscribe();
    choose(&started, "mine-tracker", TrackerRole::Waist);
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker_waist"), "at once");
    let changed = |event| matches!(event, RuntimeEvent::PropertyChanged { device, property: 7000 } if device == tracker.id());
    wait_until("programs hear of it", || events.try_recv().is_ok_and(changed));
    assert_eq!(started.host.setting("trackers", "/devices/htc/vive_trackermine-tracker"), Some(SettingValue::String("TrackerRole_Waist".into())));

    // The driver's kind is kept aside, and comes back without a role.
    assert_eq!(started.ask(&tracker, "text 7000 vive_tracker"), "error 0");
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker_waist"), "the driver writes its kind again");
    choose(&started, "mine-tracker", TrackerRole::None);
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker"));
    choose(&started, "mine-tracker", TrackerRole::Handed);
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker_handed"));

    // OpenVRX's choice goes into its own file, never into SteamVR's.
    let own = place.path().join("data").join("drivers.vrsettings");
    wait_until("the choice is saved", || std::fs::read_to_string(&own).is_ok_and(|text| text.contains("TrackerRole_Handed")));
    let theirs = std::fs::read_to_string(place.path().join("steamvr-config").join("steamvr.vrsettings")).unwrap();
    assert_eq!(theirs, STEAMVR_SETTINGS);
}

#[test]
fn a_tracker_is_found_under_every_name_steamvr_uses() {
    let place = Place::new("a_tracker_is_found_under_every_name_steamvr_uses");
    let started = with_steamvr(&place, "headset tracker");
    let first = started.device("mine-tracker");
    assert_eq!(started.ask(&first, "add tracker mine-knee"), "added");
    assert_eq!(started.ask(&first, "add tracker mine-cam"), "added");
    assert_eq!(started.ask(&first, "add tracker mine-spare"), "added");
    let (knee, cam, spare) = (started.device("mine-knee"), started.device("mine-cam"), started.device("mine-spare"));

    // ALVR names its trackers by their registered type.
    assert_eq!(started.ask(&knee, "text 7000 alvr_tracker"), "error 0");
    assert_eq!(kind(&knee).as_deref(), Some("alvr_tracker"));
    assert_eq!(started.ask(&knee, "text 1036 ALVR/tracker/left_knee"), "error 0");
    assert_eq!(kind(&knee).as_deref(), Some("vive_tracker_left_knee"));

    // A name that only ends with the serial number, and a tracker without
    // a kind of its own.
    wait_for_kind(&cam, Some("vive_tracker_camera"));
    assert_eq!(role(&started, "mine-cam").as_deref(), Some("TrackerRole_Camera"));
    choose(&started, "mine-cam", TrackerRole::Keyboard);
    assert_eq!(kind(&cam).as_deref(), Some("vive_tracker_keyboard"));
    let found = started.host.setting("trackers", "/devices/00liv_virtualcamera/LIV mine-cam");
    assert_eq!(found, Some(SettingValue::String("TrackerRole_Keyboard".into())), "the role stays under the name it had");

    // A tracker without a role gets the name SteamVR would give it, and a
    // kind made from its tracking system's name, which here is the driver's.
    wait_for_kind(&spare, Some("mine_tracker"));
    assert_eq!(role(&started, "mine-spare"), None);
    choose(&started, "mine-spare", TrackerRole::Chest);
    assert_eq!(kind(&spare).as_deref(), Some("vive_tracker_chest"));
    assert_eq!(started.host.setting("trackers", "/devices/mine/mine-spare"), Some(SettingValue::String("TrackerRole_Chest".into())));

    // Nothing else is touched by roles.
    let headset = started.device("mine-headset");
    assert_eq!(kind(&headset).as_deref(), Some("test_headset"));
    assert!(started.host.set_setting("trackers", "mine-headset", "TrackerRole_Waist".into()).is_err(), "it isn't a tracker");
    assert!(started.host.set_setting("trackers", "nobody", "TrackerRole_Waist".into()).is_err());
    assert_eq!(started.host.setting("trackers", "nobody"), None);
}

#[test]
fn a_role_stands_in_for_the_kind_from_the_input_profile() {
    let place = Place::new("a_role_stands_in_for_the_kind_from_the_input_profile");
    let started = with_steamvr(&place, "headset tracker");
    let tracker = started.device("mine-tracker");
    choose(&started, "mine-tracker", TrackerRole::RightAnkle);
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker_right_ankle"));
    // Like Oasis: an input profile and no kind.  Its kind counts as the
    // driver's own.
    assert_eq!(started.ask(&tracker, "text 1037 {mine}/input/headset_profile.json"), "error 0");
    assert_eq!(kind(&tracker).as_deref(), Some("vive_tracker_right_ankle"), "the role stays");
    assert_eq!(role(&started, "mine-tracker").as_deref(), Some("TrackerRole_RightAnkle"), "under the name it was chosen under");
    choose(&started, "mine-tracker", TrackerRole::None);
    assert_eq!(kind(&tracker).as_deref(), Some("test_headset"), "the profile's kind");
    started.host.remove_setting("trackers", "mine-tracker").unwrap();
    assert_eq!(kind(&tracker).as_deref(), Some("test_headset"));
}

/// The two axes of the thumbstick the test driver makes for a device.
fn thumbstick(device: &Arc<DeviceEntry>) -> [f32; 2] {
    let components = device.components();
    ["/input/thumbstick/x", "/input/thumbstick/y"].map(|path| components.find(path).map_or(f32::NAN, |component| component.value()))
}

#[test]
fn thumbsticks_rest_within_the_dead_zone() {
    let place = Place::new("thumbsticks_rest_within_the_dead_zone");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "left");
    started.run("mine");
    let left = started.device("mine-left");
    let joystick = || left.components().find("/input/joystick/x").unwrap().value();
    assert_eq!(joystick(), -0.5, "the driver's first value");

    // The joystick of the test driver has no y: its x alone counts.  It
    // changes at once, although the driver sends nothing new.
    started.host.set_stick_deadzone(0.2);
    assert!((joystick() + 0.375).abs() < 1e-5, "{}", joystick());

    assert_eq!(started.ask(&left, "stick 0.1 0.1"), "error 0");
    assert_eq!(thumbstick(&left), [0.0, 0.0], "within the dead zone");
    assert_eq!(started.ask(&left, "stick 0 -0.6"), "error 0");
    assert_near(thumbstick(&left), [0.0, -0.5]);
    // Only x is new, but the stick's distance from the middle is, too.
    assert_eq!(started.ask(&left, "stick-x 0.6"), "error 0");
    let distance = 0.6f32.hypot(0.6);
    let scale = (distance - 0.2) / 0.8 / distance;
    assert_near(thumbstick(&left), [0.6 * scale, -0.6 * scale]);
    assert_eq!(started.ask(&left, "stick 0.6 0.8"), "error 0");
    assert_near(thumbstick(&left), [0.6, 0.8]);

    // Other axes stay as they are.
    assert_eq!(started.ask(&left, "pull 0.1"), "error 0");
    assert_eq!(left.components().find("/input/trigger/value").unwrap().value(), 0.1);

    // Without a dead zone the driver's values come back at once.
    assert_eq!(started.ask(&left, "stick 0.1 -0.1"), "error 0");
    assert_eq!(thumbstick(&left), [0.0, 0.0]);
    started.host.set_stick_deadzone(0.0);
    assert_eq!(thumbstick(&left), [0.1, -0.1]);
    assert_eq!(joystick(), -0.5);
    // Nonsense counts as none.
    started.host.set_stick_deadzone(f32::NAN);
    assert_eq!(thumbstick(&left), [0.1, -0.1]);
}
