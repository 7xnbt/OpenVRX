//! Lining up the base stations' room with that of a headset that tracks
//! itself, from one end to the other: two drivers that know nothing of each
//! other, one with the headset and one with the lighthouse devices.

#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use common::{wait_until, Place, Started};
use glam::{DQuat, DVec3, EulerRot};
use openvrx_core::pose::TrackingResult;
use openvrx_core::registry::DeviceEntry;
use openvrx_core::Pose;
use openvrx_drivers::{BridgeCalibration, BridgeRefusal, BridgeSettings, BridgeState, HostEvent};
use openvrx_tracking::bridge::{Known, Lost, Mounting, Movement, Rigid};

/// The tracker on the headset, another one, and a base station.
const MOUNTED: &str = "LHR-00000001";
const OTHER: &str = "LHR-00000002";
const STATION: &str = "LHB-12345678";
fn rigid(yaw: f64, pitch: f64, roll: f64, place: [f64; 3]) -> Rigid {
    let rotation = DQuat::from_euler(EulerRot::YXZ, yaw.to_radians(), pitch.to_radians(), roll.to_radians());
    Rigid::new(rotation, DVec3::from_array(place))
}

/// What takes the base stations' room to the headset's.
fn space() -> Rigid {
    rigid(137.0, 0.8, -1.1, [1.42, -0.31, -2.07])
}

/// Where the headset is, seen from the tracker.
fn mount() -> Rigid {
    rigid(180.0, -20.0, 3.0, [0.01, 0.06, 0.12])
}

/// Where the other tracker and the base station are in the headset's room.
fn hand() -> Rigid {
    rigid(30.0, -40.0, 10.0, [0.4, 1.1, -0.5])
}

fn corner() -> Rigid {
    rigid(-45.0, -30.0, 0.0, [2.0, 2.3, 1.8])
}

fn words(place: Rigid) -> String {
    let (p, q) = (place.translation, place.rotation);
    format!("{} {} {} {} {} {} {}", p.x, p.y, p.z, q.x, q.y, q.z, q.w)
}

fn place_of(pose: &Pose) -> Rigid {
    Rigid::new(pose.orientation.as_dquat().normalize(), pose.position.as_dvec3())
}

/// Everything here happens in real time.  With all tests at once, threads wait
/// for one another between seeing where a device is and saying so.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static RUNNING: Mutex<()> = Mutex::new(());
    // A test that failed left nothing behind that matters to the next.
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Both drivers and their devices, with everything moving.
struct Room {
    started: Started,
    headset: Arc<DeviceEntry>,
    mounted: Arc<DeviceEntry>,
    other: Arc<DeviceEntry>,
    station: Arc<DeviceEntry>,
}

impl Room {
    fn install(name: &str) -> Place {
        let place = Place::new(name);
        for driver in ["inside", "lighthouse"] {
            place.install(driver, "");
        }
        place
    }

    fn start(place: &Place) -> Self {
        let started = place.start();
        started.set("inside", "devices", "headset");
        started.set("lighthouse", "devices", "wand");
        started.run("inside");
        started.run("lighthouse");
        let headset = started.device("inside-headset");
        let wand = started.device("lighthouse-wand");
        for (kind, serial) in [("tracker", MOUNTED), ("tracker", OTHER), ("station", STATION)] {
            assert_eq!(started.ask(&wand, &format!("add {kind} {serial}")), "added");
        }
        let [mounted, other, station] = [MOUNTED, OTHER, STATION].map(|serial| started.device(serial));
        let room = Self { started, headset, mounted, other, station };
        for device in [&room.mounted, &room.other, &room.station, &wand] {
            room.ask(device, "text 1000 lighthouse");
        }
        room.ask(&room.headset, "text 1000 insight");
        room.look_around(Rigid::IDENTITY);
        room.see_mounted();
        room.ask(&room.other, &format!("motion still {}", words(space().inverse() * hand())));
        // Base stations are reported once.
        room.ask(&room.station, &format!("motion still {}", words(space().inverse() * corner())));
        let raw = space().inverse() * corner();
        wait_until("the base station is reported", || is_near(&room.station.pose(), &raw));
        room.ask(&room.station, "silent 1");
        room
    }

    #[track_caller]
    fn ask(&self, device: &DeviceEntry, request: &str) {
        assert_eq!(self.started.ask(device, request), "error 0", "{request}");
    }

    /// The headset sees its room, which it may have re-centred.
    fn look_around(&self, recentred: Rigid) {
        self.ask(&self.headset, &format!("motion head {} {}", words(recentred), words(Rigid::IDENTITY)));
    }

    fn see_mounted(&self) {
        self.ask(&self.mounted, &format!("motion head {} {}", words(space().inverse()), words(mount().inverse())));
    }

    fn state(&self) -> BridgeState {
        self.started.host.bridge_status().state
    }

    #[track_caller]
    fn wait_for(&self, state: &BridgeState) {
        wait_until(&format!("the state is {state:?}"), || self.state() == *state);
    }

    /// The next calibration that is to be kept, with the device within this
    /// many metres of where it is.
    #[track_caller]
    fn next_calibration(&self, mount: Rigid, metres: f64) -> BridgeSettings {
        let mut kept = None;
        wait_until("there is a calibration", || {
            kept = self.started.events().into_iter().find_map(|event| match event {
                HostEvent::BridgeCalibrated { settings } => Some(settings),
                _ => None,
            });
            kept.is_some()
        });
        let kept: BridgeSettings = kept.unwrap();
        assert!(kept.enabled && kept.device.as_deref() == Some(MOUNTED));
        let calibration = kept.calibration.as_ref().unwrap();
        assert_eq!(calibration.headset_system, "insight");
        let (angle, off) = calibration.known.mounting.mount.apart(&mount);
        assert!(off < metres && angle.to_degrees() < 100.0 * metres, "{off} m, {}°: {calibration:?}", angle.to_degrees());
        kept
    }

    /// Everything is where it is in the headset's room, within 1 cm and 1°,
    /// once the first corrections are over.
    #[track_caller]
    fn assert_lined_up(&self, recentred: Rigid) {
        std::thread::sleep(Duration::from_millis(1500));
        for (what, device, place) in [("other", &self.other, hand()), ("station", &self.station, corner())] {
            let pose = device.pose();
            let (angle, metres) = place_of(&pose).apart(&(recentred * place));
            assert!(metres < 0.01 && angle.to_degrees() < 1.0, "{what} is off by {metres:.4} m, {:.3}°", angle.to_degrees());
            assert_eq!(pose.result, TrackingResult::Valid);
        }
    }

    /// Everything is where its driver says.
    #[track_caller]
    fn assert_untouched(&self) {
        for (device, place) in [(&self.other, hand()), (&self.station, corner())] {
            let raw = space().inverse() * place;
            wait_until("the pose is the driver's", || is_near(&device.pose(), &raw));
        }
    }
}

/// The same but for rounding.
fn is_near(pose: &Pose, place: &Rigid) -> bool {
    let (angle, metres) = place_of(pose).apart(place);
    angle < 1e-3 && metres < 1e-5
}

#[test]
fn it_calibrates_itself_and_that_is_used_again_after_a_restart() {
    let _alone = one_at_a_time();
    let place = Room::install("it_calibrates_itself_and_that_is_used_again_after_a_restart");
    let kept = {
        let room = Room::start(&place);
        let status = room.started.host.bridge_status();
        assert_eq!(status.state, BridgeState::Off);
        let serials: Vec<&str> = status.devices.iter().map(|device| device.serial.as_str()).collect();
        assert_eq!(serials, [MOUNTED, OTHER, "lighthouse-wand"], "no base station, and nothing of the headset's");
        room.assert_untouched();

        // Nobody does anything but turn it on.
        room.started.host.set_bridge(BridgeSettings { enabled: true, device: Some(MOUNTED.into()), calibration: None });
        let BridgeState::Calibrating { progress, .. } = room.state() else { panic!("{:?}", room.state()) };
        assert!(progress < 0.9);
        room.assert_untouched();
        let kept = room.next_calibration(mount(), 0.01);

        room.wait_for(&BridgeState::Working);
        room.assert_lined_up(Rigid::IDENTITY);
        // The tracker is on the headset, and the headset is left alone.
        let status = room.started.host.bridge_status();
        assert!(status.disagreement.unwrap().millimetres < 10.0, "{status:?}");
        kept
    };

    let room = Room::start(&place);
    room.assert_untouched();
    room.started.host.set_bridge(kept.clone());
    room.wait_for(&BridgeState::Working);
    room.assert_lined_up(Rigid::IDENTITY);

    room.started.host.set_bridge(BridgeSettings { enabled: false, ..kept });
    assert_eq!(room.state(), BridgeState::Off);
    room.assert_untouched();
}

/// What a calibration of these made-up devices finds.
fn known() -> BridgeSettings {
    let known = Known { mounting: Mounting { mount: mount(), delay: 0.0 }, unsure_mm: 1.0, unsure_degrees: 0.1 };
    let calibration = BridgeCalibration { known, headset_system: "insight".into(), error_mm: 1.0, error_degrees: 0.1 };
    BridgeSettings { enabled: true, device: Some(MOUNTED.into()), calibration: Some(calibration) }
}

#[test]
fn a_device_that_slipped_is_calibrated_again_by_itself() {
    let _alone = one_at_a_time();
    let place = Room::install("a_device_that_slipped_is_calibrated_again_by_itself");
    let room = Room::start(&place);
    let slipped = mount() * rigid(12.0, 6.0, 0.0, [0.03, 0.0, 0.02]);
    room.ask(&room.mounted, &format!("motion head {} {}", words(space().inverse()), words(slipped.inverse())));
    room.started.host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.next_calibration(slipped, 0.02);
    // It gets better while the head moves.
    std::thread::sleep(Duration::from_secs(6));
    room.assert_lined_up(Rigid::IDENTITY);
}

#[test]
fn a_device_that_is_lost_changes_nothing_and_nothing_jumps() {
    let _alone = one_at_a_time();
    let place = Room::install("a_device_that_is_lost_changes_nothing_and_nothing_jumps");
    let room = Room::start(&place);
    room.started.host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.assert_lined_up(Rigid::IDENTITY);
    let largest_step = |during: &dyn Fn()| {
        let (mut last, mut largest) = (room.other.pose().position, 0.0f32);
        during();
        for _ in 0..500 {
            let now = room.other.pose().position;
            largest = largest.max(now.distance(last));
            last = now;
            std::thread::sleep(Duration::from_millis(2));
        }
        largest
    };
    for (device, lost) in [(&room.mounted, Lost::Device), (&room.headset, Lost::Headset)] {
        let step = largest_step(&|| room.ask(device, "motion lost"));
        assert!(step < 0.005, "it jumped by {step} m when {lost:?} was lost");
        assert_eq!(room.state(), BridgeState::Holding { lost });
        room.assert_lined_up(Rigid::IDENTITY);
        let step = largest_step(&|| if lost == Lost::Device { room.see_mounted() } else { room.look_around(Rigid::IDENTITY) });
        assert!(step < 0.005, "it jumped by {step} m when {lost:?} came back");
        room.wait_for(&BridgeState::Working);
        room.assert_lined_up(Rigid::IDENTITY);
    }
}

#[test]
fn a_recentred_headset_takes_the_devices_along() {
    let _alone = one_at_a_time();
    let place = Room::install("a_recentred_headset_takes_the_devices_along");
    let room = Room::start(&place);
    room.started.host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.assert_lined_up(Rigid::IDENTITY);
    let recentred = rigid(75.0, 0.0, 0.0, [0.8, 0.0, -0.6]);
    room.look_around(recentred);
    std::thread::sleep(Duration::from_millis(2500));
    room.assert_lined_up(recentred);
}

#[test]
fn with_another_headset_it_is_calibrated_anew() {
    let _alone = one_at_a_time();
    let place = Room::install("with_another_headset_it_is_calibrated_anew");
    let room = Room::start(&place);
    room.started.host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.ask(&room.headset, "text 1000 other");
    wait_until("it begins anew", || matches!(room.state(), BridgeState::Calibrating { .. }));
    room.assert_untouched();
    room.wait_for(&BridgeState::Working);
    assert_eq!(room.started.host.bridge_status().settings.calibration.unwrap().headset_system, "other");
    // Base stations track this one itself.
    room.ask(&room.headset, "text 1000 lighthouse");
    room.wait_for(&BridgeState::NotNeeded);
    room.assert_untouched();
    assert_eq!(room.started.host.calibrate_bridge(MOUNTED), Err(BridgeRefusal::LighthouseHeadset));
}

#[test]
fn another_driver_that_does_the_same_is_left_to_it() {
    let _alone = one_at_a_time();
    let place = Room::install("another_driver_that_does_the_same_is_left_to_it");
    place.install("beaconbridge", "");
    let room = Room::start(&place);
    room.started.host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.started.run("beaconbridge");
    room.wait_for(&BridgeState::OtherDriver { driver: "beaconbridge".into() });
    room.assert_untouched();
    let refusal = room.started.host.bridge_refusal().unwrap();
    assert_eq!(refusal.to_string(), "The driver beaconbridge already lines up the base stations with the headset. Turn that driver off first.");
    assert_eq!(room.started.host.calibrate_bridge(MOUNTED), Err(refusal));
}

#[test]
fn only_real_lighthouse_devices_are_moved_and_mounted() {
    let _alone = one_at_a_time();
    let place = Room::install("only_real_lighthouse_devices_are_moved_and_mounted");
    place.install("made_up", "");
    let room = Room::start(&place);
    room.started.set("made_up", "devices", "wand");
    room.started.run("made_up");
    let copy = room.started.device("made_up-wand");
    room.ask(&copy, "text 1000 lighthouse");
    room.ask(&copy, &format!("motion still {}", words(hand())));
    // It works out its poses from those of the others.
    room.started.ask(&copy, "poses");
    room.started.host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.assert_lined_up(Rigid::IDENTITY);
    assert!(is_near(&copy.pose(), &hand()), "it follows devices that are lined up already");
    let devices = room.started.host.bridge_status().devices;
    assert!(!devices.iter().any(|device| device.serial == "made_up-wand"), "{devices:?}");
    let refused = |serial: &str| room.started.host.calibrate_bridge(serial).unwrap_err();
    for serial in ["made_up-wand", STATION, "inside-headset", "LHR-00000009"] {
        assert_eq!(refused(serial), BridgeRefusal::UnknownDevice(serial.into()));
    }
    room.ask(&room.other, "connected 0");
    wait_until("it is off", || !room.other.connected());
    assert_eq!(refused(OTHER).to_string(), "LHR-00000002 is off. Turn it on first.");
}

#[test]
fn it_waits_for_movement_and_can_be_given_up() {
    let _alone = one_at_a_time();
    let place = Room::install("it_waits_for_movement_and_can_be_given_up");
    let room = Room::start(&place);
    let host = &room.started.host;
    // The head doesn't move.
    room.ask(&room.headset, &format!("motion still {}", words(hand())));
    room.ask(&room.mounted, &format!("motion still {}", words(space().inverse() * hand())));
    host.calibrate_bridge(MOUNTED).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let BridgeState::Calibrating { missing, waiting_for, .. } = room.state() else { panic!("{:?}", room.state()) };
    assert_eq!((missing, waiting_for), (Movement::ALL.to_vec(), None));
    room.assert_untouched();
    // Given up, there is nothing to go on with.
    host.cancel_bridge_calibration();
    let status = host.bridge_status();
    assert!(status.state == BridgeState::Off && !status.settings.enabled && status.problem.is_none(), "{status:?}");
    room.assert_untouched();

    // What was known is used until there is something better, and after that
    // was given up.
    room.look_around(Rigid::IDENTITY);
    room.see_mounted();
    host.set_bridge(known());
    room.wait_for(&BridgeState::Working);
    room.assert_lined_up(Rigid::IDENTITY);
    host.calibrate_bridge(MOUNTED).unwrap();
    assert!(matches!(room.state(), BridgeState::Calibrating { .. }));
    let stays = || {
        for _ in 0..200 {
            let (_, off) = place_of(&room.other.pose()).apart(&hand());
            assert!(off < 0.015, "{off}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    stays();
    host.cancel_bridge_calibration();
    assert_eq!((room.state(), host.bridge_status().settings), (BridgeState::Working, known()));
    stays();

    // On without a device, it says what it needs.
    host.set_bridge(BridgeSettings { enabled: true, ..BridgeSettings::default() });
    assert_eq!(room.state(), BridgeState::NeedsDevice);
    room.assert_untouched();
}
