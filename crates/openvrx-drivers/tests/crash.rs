//! What happens after a driver took the whole process down.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::path::PathBuf;
use std::process::Command;

use common::Place;
use openvrx_drivers::{DriverError, DriverState, Reason, Situation};

/// The folder of the test that started this program to have it crash.
const CRASH_IN: &str = "OPENVRX_TEST_CRASH_IN";

#[test]
fn a_driver_that_ended_the_process_isnt_started_again_by_itself() {
    if let Some(folder) = std::env::var_os(CRASH_IN) {
        crash(PathBuf::from(folder));
    }
    let place = Place::new("a_driver_that_ended_the_process_isnt_started_again_by_itself");
    place.install("bad", "\"alwaysActivate\": true");
    place.install("good", "\"alwaysActivate\": true");
    let mark_of_good = place.path().join("data/running/good.json");
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_driver_that_ended_the_process_isnt_started_again_by_itself"])
        .env(CRASH_IN, place.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "the driver ends the process with this: {output:?}");
    assert!(mark_of_good.is_file(), "that one had only just started");

    let started = place.start();
    let choices = started.host.choose(&Situation::default());
    let reason = |name: &str| choices.iter().find(|choice| choice.name == name).map(|choice| (choice.run, choice.reason.clone())).unwrap();
    assert_eq!(reason("bad"), (false, Reason::Crashed));
    assert_eq!(reason("good"), (true, Reason::Always), "it was the other one");
    assert!(!mark_of_good.exists());
    let crashed = DriverError::NotLoadable { driver: "bad".into(), reason: Reason::Crashed };
    assert_eq!(started.host.provider("bad").err(), Some(crashed));
    assert!(started.status("bad").message.contains("OpenVRX ended unexpectedly while this driver was starting"));
    // Turning it on isn't enough: that's what the user did before.
    let turned_on = Situation { turned_on: vec!["bad".into()], ..Situation::default() };
    assert!(started.host.choose(&turned_on).iter().any(|choice| choice.reason == Reason::Crashed));

    // What was changed in the process that ended was saved.
    assert_eq!(started.host.setting("driver_bad", "init_ends_process"), Some(true.into()));
    started.set("bad", "init_ends_process", false);
    started.host.allow_again("bad").unwrap();
    started.run("bad");
    started.assert_checked("bad", 40);
    started.run("good");
    assert_eq!(started.status("bad").state, DriverState::Running);
}

#[test]
fn who_was_starting_is_to_blame_or_else_whoever_had_just_started() {
    let place = Place::new("who_was_starting_is_to_blame_or_else_whoever_had_just_started");
    let running = place.path().join("data/running");
    std::fs::create_dir_all(&running).unwrap();
    // The numbers of processes are multiples of 4 on Windows, so these are
    // none; on Linux they are never the ones that started then.
    for (driver, stage, process) in [("a", "trial", 1), ("b", "trial", 1), ("c", "stop", 1), ("d", "trial", 2), ("e", "start", 2)] {
        place.install_without_library(driver, "");
        let note = format!("{{ \"driver\": \"{driver}\", \"stage\": \"{stage}\", \"process\": {process}, \"process_start\": 1 }}");
        std::fs::write(running.join(format!("{driver}.json")), note).unwrap();
    }
    let started = place.start();
    let choices = started.host.choose(&Situation::default());
    let blamed: Vec<_> = choices.iter().filter(|choice| choice.reason == Reason::Crashed).map(|choice| choice.name.as_str()).collect();
    assert_eq!(blamed, ["a", "b", "e"]);
    let left = |driver: &&str| running.join(format!("{driver}.json")).exists();
    assert_eq!(["a", "b", "c", "d", "e"].iter().filter(|driver| left(driver)).collect::<Vec<_>>(), [&"a", &"b", &"e"]);
}

/// Load a driver that ends this process, soon after another one.
fn crash(folder: PathBuf) -> ! {
    let place = Place::existing(folder);
    let started = place.start();
    started.set("bad", "init_ends_process", true);
    // Settings are saved a second after the first change.
    common::wait_until("the settings are saved", || place.path().join("data/drivers.vrsettings").is_file());
    started.run("good");
    started.run("bad");
    panic!("the driver should have ended this process");
}
