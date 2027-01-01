//! SteamVR's own drivers, on PCs that have SteamVR.
//!
//! Only the one that needs no hardware: it makes up a headset.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{library, wait_until, Place, Started};
use openvrx_core::display::HeadsetOutput;
use openvrx_core::TrackingResult;
use openvrx_drivers::{DriverPlaces, DriverState, HostOptions, Reason, Situation};

#[test]
fn the_null_driver_makes_up_a_headset() {
    let Some(steamvr) = DriverPlaces::discover().steamvr.filter(|folder| folder.join("drivers/null").join(library("null")).is_file()) else {
        eprintln!("skipped: there is no SteamVR here");
        return;
    };
    let place = Place::new("the_null_driver_makes_up_a_headset");
    null_headset(&place, steamvr);
}

/// OpenVRX's own copy of SteamVR's drivers works as SteamVR does: the copy is
/// all that drivers see of SteamVR, and `gamepad` finds SteamVR's `SDL2.dll`
/// in it.
#[test]
fn steamvrs_drivers_work_from_openvrxs_copy() {
    let Some(real) = openvrx_assets::steamvr::real_steamvr_folder(None).filter(|folder| folder.join("drivers/null").join(library("null")).is_file()) else {
        eprintln!("skipped: there is no SteamVR here");
        return;
    };
    let place = Place::new("steamvrs_drivers_work_from_openvrxs_copy");
    let copy = place.path().join("steamvr");
    let done = openvrx_assets::own_steamvr::mirror(&real, &copy);
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    #[cfg(windows)]
    assert!(copy.join("bin/win64/SDL2.dll").is_file());

    let (sender, events) = mpsc::channel();
    let options = HostOptions {
        places: DriverPlaces { steamvr: Some(copy.clone()), ..DriverPlaces::default() },
        data_dir: place.path().join("data-gamepad"),
        events: Some(sender),
        crashes: Vec::new(),
    };
    let started = Started::new(options, events);
    let gamepad = started.host.installed().find(|driver| driver.name == "gamepad").expect("gamepad is in the copy").root.clone();
    assert!(gamepad.starts_with(&copy), "{}", gamepad.display());
    started.run("gamepad");
    wait_until("gamepad has started", || started.status("gamepad").state == DriverState::Running);
    assert!(started.runtime.remove_provider("gamepad"));
    drop(started);

    null_headset(&place, copy);
}

fn null_headset(place: &Place, steamvr: std::path::PathBuf) {
    let (sender, events) = mpsc::channel();
    let options = HostOptions {
        places: DriverPlaces { steamvr: Some(steamvr), ..DriverPlaces::default() },
        data_dir: place.path().join("data"),
        events: Some(sender),
        crashes: Vec::new(),
    };
    let started = Started::new(options, events);

    // It's turned off in SteamVR's defaults, and only turned on here.
    let reason = || started.host.choose(&Situation::default()).into_iter().find(|choice| choice.name == "null").unwrap().reason;
    assert_eq!(reason(), Reason::TurnedOffInSteamVr);
    started.set("null", "enable", true);
    assert_eq!(reason(), Reason::TurnedOn);
    assert!(started.host.provider("null").unwrap().is_simulation());
    started.run("null");
    wait_until("there is a headset", || started.runtime.registry().get_by_index(0).is_some_and(|device| device.activated()));
    let headset = started.runtime.registry().get_by_index(0).unwrap();
    wait_until("it has a display", || headset.display().is_some());
    let geometry = headset.display().unwrap().geometry();
    geometry.validate().unwrap();
    assert!(matches!(headset.display().unwrap().output(), HeadsetOutput::Display));
    // Its window and its refresh rate are settings of its own.
    let setting = |key| started.host.setting("driver_null", key);
    assert_eq!(setting("windowWidth"), Some((geometry.window.width as i32).into()));
    assert_eq!(setting("windowHeight"), Some((geometry.window.height as i32).into()));

    wait_until("it has a pose", || headset.pose().result == TrackingResult::Valid);
    let (before, start) = (headset.pose_updates(), Instant::now());
    std::thread::sleep(Duration::from_millis(500));
    let rate = (headset.pose_updates() - before) as f32 / start.elapsed().as_secs_f32();
    assert!(rate > 30.0, "{rate} poses a second");

    let end = Instant::now();
    assert!(started.runtime.remove_provider("null"));
    assert!(end.elapsed() < Duration::from_secs(5), "it took {:?} to stop", end.elapsed());
    let status = started.status("null");
    assert_eq!((status.state, status.message.as_str()), (DriverState::Stopped, "it isn't running"));
}
