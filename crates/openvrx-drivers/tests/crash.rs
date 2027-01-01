//! What happens after OpenVRX ended while a driver was starting.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use common::{Place, Started};
use openvrx_core::crash_report::CrashReport;
use openvrx_drivers::{DriverError, DriverState, Reason, Situation};
use serde_json::{json, Value};

/// The folder of the test that started this program to have it end.
const END_IN: &str = "OPENVRX_TEST_CRASH_IN";

/// If this program is the one that is to end, do `run` with the folder it is
/// to use.
fn if_this_is_to_end(run: impl FnOnce(&Place, &Started)) {
    if let Some(folder) = std::env::var_os(END_IN) {
        let place = Place::existing(PathBuf::from(folder));
        run(&place, &place.start());
        panic!("this process should have ended");
    }
}

/// Start this program again to end in `place`.  Returns its exit code.
fn let_one_end(test: &str, place: &Place) -> Option<i32> {
    let this = std::env::current_exe().unwrap();
    let output = Command::new(this).args(["--exact", test]).env(END_IN, place.path()).output().unwrap();
    assert!(!String::from_utf8_lossy(&output.stdout).contains("panicked"), "{output:?}");
    output.status.code()
}

/// Load a driver that ends this process, soon after another one.
fn end_in_a_driver(place: &Place, started: &Started) {
    started.set("bad", "init_ends_process", true);
    // Settings are saved a second after the first change.
    common::wait_until("the settings are saved", || place.path().join("data/drivers.vrsettings").is_file());
    started.run("good");
    started.run("bad");
}

fn note_of(place: &Place, driver: &str) -> PathBuf {
    place.path().join(format!("data/running/{driver}.json"))
}

/// The note about a driver, if there is one.
fn note(place: &Place, driver: &str) -> Option<Value> {
    std::fs::read(note_of(place, driver)).ok().map(|text| serde_json::from_slice(&text).unwrap())
}

fn failures(place: &Place, driver: &str) -> Option<(u64, u64)> {
    let note = note(place, driver)?;
    let count = |what: &str| note["failures"][what].as_u64().unwrap();
    Some((count("crashes"), count("unclear")))
}

/// Whether a driver runs, and why.
fn choice(started: &Started, driver: &str) -> (bool, Reason) {
    let choices = started.host.choose(&Situation::default());
    choices.into_iter().find(|choice| choice.name == driver).map(|choice| (choice.run, choice.reason)).unwrap()
}

/// What the process that left the note about `driver` might have written down.
fn report(place: &Place, driver: &str, code_at: &str, callers: &[&str]) -> CrashReport {
    let note = note(place, driver).unwrap();
    CrashReport {
        process: note["process"].as_u64().unwrap().try_into().unwrap(),
        started: note["process_start"].as_u64(),
        code: 0xC000_0005,
        ending: false,
        place: Some(code_at.into()),
        callers: callers.iter().map(|caller| (*caller).to_owned()).collect(),
    }
}

/// A place in a driver's library, as crash reports have it.
fn place_in(driver: &str) -> String {
    let library = common::library(driver);
    format!("{}+0x10", library.rsplit('/').next().unwrap())
}

#[test]
fn a_driver_during_whose_start_openvrx_ends_is_left_out_after_the_third_time() {
    let test = "a_driver_during_whose_start_openvrx_ends_is_left_out_after_the_third_time";
    if_this_is_to_end(end_in_a_driver);
    let place = Place::new(test);
    place.install("bad", "\"alwaysActivate\": true");
    place.install("good", "\"alwaysActivate\": true");
    for time in 1..=3 {
        assert_eq!(let_one_end(test, &place), Some(3), "the driver ends the process with this");
        assert!(note(&place, "good").is_some(), "that one had only just started");
        // Nobody knows more than that it ended.
        let started = place.start();
        let bad = if time < 3 { (true, Reason::Always) } else { (false, Reason::NeverStarted) };
        assert_eq!((choice(&started, "bad"), failures(&place, "bad")), (bad, Some((0, time))));
        assert_eq!((choice(&started, "good"), note(&place, "good")), ((true, Reason::Always), None), "it was the other one");
        // A start is only counted once.
        drop(started);
        drop(place.start());
        assert_eq!(failures(&place, "bad"), Some((0, time)));
    }

    let started = place.start();
    let left_out = DriverError::NotLoadable { driver: "bad".into(), reason: Reason::NeverStarted };
    assert_eq!(started.host.provider("bad").err(), Some(left_out));
    let said = started.status("bad").message;
    assert!(said.contains("OpenVRX closed several times while it was starting") && !said.contains("crash"), "{said}");
    // That it is turned on isn't enough: that's what the user did before.
    let turned_on = Situation { turned_on: vec!["bad".into()], ..Situation::default() };
    assert!(started.host.choose(&turned_on).iter().any(|choice| choice.reason == Reason::NeverStarted));

    // What was changed in the process that ended was saved.
    assert_eq!(started.host.setting("driver_bad", "init_ends_process"), Some(true.into()));
    started.set("bad", "init_ends_process", false);
    started.host.allow_again("bad").unwrap();
    assert_eq!(note(&place, "bad"), None);
    started.run("bad");
    started.assert_checked("bad", 40);
    started.run("good");
    assert_eq!(started.status("bad").state, DriverState::Running);
}

#[test]
fn a_driver_that_crashes_is_left_out_after_the_second_time_and_only_for_its_own_crashes() {
    let test = "a_driver_that_crashes_is_left_out_after_the_second_time_and_only_for_its_own_crashes";
    if_this_is_to_end(end_in_a_driver);
    let place = Place::new(test);
    place.install("bad", "\"alwaysActivate\": true");
    place.install("good", "\"alwaysActivate\": true");
    let crash_and_start = |code_at: &str, callers: &[&str]| {
        assert_eq!(let_one_end(test, &place), Some(3));
        let mut other_run = report(&place, "bad", &place_in("bad"), &[]);
        other_run.started = other_run.started.map(|started| started - 1);
        let reports = vec![other_run, report(&place, "bad", code_at, callers)];
        let started = place.start_after(reports);
        (choice(&started, "bad"), failures(&place, "bad"))
    };
    let runs = (true, Reason::Always);
    // The graphics driver, or another driver that had started before.
    assert_eq!(crash_and_start("graphics.dll+0x1", &["openvrx.exe+0x2"]), (runs.clone(), None));
    assert_eq!(crash_and_start(&place_in("good"), &[&place_in("bad")]), (runs.clone(), None));
    assert_eq!(failures(&place, "good"), Some((1, 0)), "it was that one");

    assert_eq!(crash_and_start("somewhere+0x1", &[&place_in("bad")]), (runs.clone(), Some((1, 0))));
    // That doesn't make good what went wrong before, nor is it worse.
    assert_eq!(crash_and_start("graphics.dll+0x1", &[]), (runs, Some((1, 0))));
    assert_eq!(crash_and_start(&place_in("bad"), &[]), ((false, Reason::Crashed), Some((2, 0))));
    let started = place.start();
    assert!(started.status("bad").message.ends_with("it crashed twice while starting"), "{:?}", started.status("bad"));

    // Another version of the driver may do better.
    let library = place.path().join("drivers/bad").join(common::library("bad"));
    let mut bytes = std::fs::read(&library).unwrap();
    bytes.push(0);
    std::fs::write(&library, bytes).unwrap();
    assert_eq!(choice(&started, "bad"), (true, Reason::Always));
    drop(started);
    let started = place.start();
    assert_eq!((choice(&started, "bad"), note(&place, "bad")), ((true, Reason::Always), None));
}

#[test]
fn a_start_that_goes_well_makes_good_for_those_that_didnt() {
    let test = "a_start_that_goes_well_makes_good_for_those_that_didnt";
    if_this_is_to_end(end_in_a_driver);
    let place = Place::new(test);
    place.install("bad", "\"alwaysActivate\": true");
    place.install("good", "\"alwaysActivate\": true");
    for stop in [true, false] {
        for _ in 0..2 {
            assert_eq!(let_one_end(test, &place), Some(3));
        }
        let started = place.start();
        assert_eq!(failures(&place, "bad"), Some((0, 2)));
        started.set("bad", "init_ends_process", false);
        started.run("bad");
        assert_eq!(failures(&place, "bad"), Some((0, 2)), "it hasn't run for long");
        if !stop {
            common::wait_until("it has run for long enough", || note(&place, "bad").is_none());
        }
        drop(started);
        assert_eq!(note(&place, "bad"), None);
    }
}

#[test]
fn an_end_that_the_user_wanted_doesnt_count_but_a_driver_that_hangs_does() {
    /// Whether this process waits for the driver until it has to end without.
    const WAITS: &str = "OPENVRX_TEST_WAITS";
    let test = "an_end_that_the_user_wanted_doesnt_count_but_a_driver_that_hangs_does";
    if_this_is_to_end(|place, started| {
        started.set("slow", "init_seconds", 60.0);
        started.add("slow");
        common::wait_until("the driver is in `Init`", || note(place, "slow").is_some());
        started.host.note_ending();
        if std::env::var_os(WAITS).is_some() {
            // Its library is loaded by then.
            std::thread::sleep(Duration::from_secs(1));
            started.host.note_forced_end();
        }
        std::process::exit(3);
    });
    let place = Place::new(test);
    place.install("slow", "\"alwaysActivate\": true");
    assert_eq!(let_one_end(test, &place), Some(3));
    assert_eq!(note(&place, "slow").unwrap()["asked_to_end"], true);
    drop(place.start());
    assert_eq!(note(&place, "slow"), None);

    let this = std::env::current_exe().unwrap();
    for time in 1..=3 {
        let ended = Command::new(&this).args(["--exact", test]).env(END_IN, place.path()).env(WAITS, "1").output().unwrap();
        assert_eq!(ended.status.code(), Some(3), "{ended:?}");
        let started = place.start();
        assert_eq!((choice(&started, "slow").0, failures(&place, "slow")), (time < 3, Some((0, time))));
    }
}

#[test]
fn a_note_that_cant_be_removed_at_first_is_removed_later() {
    let place = Place::new("a_note_that_cant_be_removed_at_first_is_removed_later");
    place.install("good", "\"alwaysActivate\": true");
    // A folder in its place can't be removed as a file, as with one that a
    // virus scanner holds.
    let (file, aside) = (note_of(&place, "good"), place.path().join("aside.json"));
    let hold = || {
        std::fs::rename(&file, &aside).unwrap();
        std::fs::create_dir(&file).unwrap();
    };
    let let_go = || {
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&aside, &file).unwrap();
    };
    let started = place.start();
    started.run("good");
    common::wait_until("it is on trial", || note(&place, "good").is_some_and(|note| note["stage"] == "trial"));
    hold();
    // Longer than a driver is on trial.
    std::thread::sleep(Duration::from_secs(6));
    let_go();
    common::wait_until("it is tried again", || !file.exists());

    drop(started);

    // The same at the end, which waits a moment for it.
    let started = place.start();
    started.run("good");
    common::wait_until("it is on trial again", || note(&place, "good").is_some_and(|note| note["stage"] == "trial"));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(600));
            // What the end couldn't write or remove meanwhile.
            std::fs::remove_dir(&file).unwrap();
            write_note(&place, "good", &json!({ "driver": "good", "stage": "stop", "process": 1, "process_start": 1 }));
        });
        started.host.shutdown();
    });
    assert_eq!(note(&place, "good"), None);
}

/// Write a note as a process that is gone would have left it.
fn write_note(place: &Place, driver: &str, note: &Value) {
    let file = note_of(place, driver);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, note.to_string()).unwrap();
}

#[test]
fn who_was_starting_is_to_blame_or_else_whoever_had_just_started() {
    let place = Place::new("who_was_starting_is_to_blame_or_else_whoever_had_just_started");
    // The numbers of processes are multiples of 4 on Windows, so these are
    // none; on Linux they are never the ones that started then.
    for (driver, stage, process) in [("a", "trial", 1), ("b", "trial", 1), ("c", "stop", 1), ("d", "trial", 2), ("e", "start", 2)] {
        place.install_without_library(driver, "");
        let version = openvrx_core::logging::build_id();
        let mut note = json!({ "driver": driver, "stage": stage, "process": process, "process_start": 1, "version": version });
        note["failures"] = json!({ "crashes": 0, "unclear": 2 });
        write_note(&place, driver, &note);
    }
    let started = place.start();
    let choices = started.host.choose(&Situation::default());
    let blamed: Vec<_> = choices.iter().filter(|choice| choice.reason == Reason::NeverStarted).map(|choice| choice.name.as_str()).collect();
    assert_eq!(blamed, ["a", "b", "e"]);
    assert_eq!(["a", "b", "c", "d", "e"].map(|driver| failures(&place, driver).unwrap().1), [3, 3, 2, 2, 3]);
}

#[test]
fn notes_from_before_openvrx_counted_are_forgotten() {
    let place = Place::new("notes_from_before_openvrx_counted_are_forgotten");
    for (driver, stage) in [("a", "start"), ("b", "trial"), ("c", "stop")] {
        place.install(driver, "\"alwaysActivate\": true");
        write_note(&place, driver, &json!({ "driver": driver, "stage": stage, "process": 1, "process_start": 1 }));
    }
    let started = place.start();
    for driver in ["a", "b", "c"] {
        assert_eq!((choice(&started, driver), note(&place, driver)), ((true, Reason::Always), None), "{driver}");
    }
}
