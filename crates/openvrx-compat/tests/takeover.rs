//! OpenVRX in front of the OpenVR runtimes while it runs, in files of the
//! tests.  The PC's own registration is never touched: every test points
//! `VR_PATHREG_OVERRIDE` at a file of its own.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::Pc;
use openvrx_compat::{data_folder, registration, repair, runtime_files, same_folder, Role, Takeover, TakeoverState};

/// Name of the variable with which this program, started again, plays a part
/// of OpenVRX that holds the registration and then crashes.
const CRASHING_HOLDER: &str = "OPENVRX_COMPAT_TEST_CRASHING_HOLDER";

fn takeover() -> Takeover {
    Takeover::new(Role::Test, runtime_files(), data_folder())
}

fn first() -> Option<std::path::PathBuf> {
    registration(&runtime_files(), &data_folder()).first
}

#[test]
fn openvrx_is_in_front_while_it_holds_and_everything_is_back_afterwards() {
    let pc = Pc::new("hold");
    let mut takeover = takeover();
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    let now = registration(&runtime_files(), &data_folder());
    assert!(now.is_openvrx, "{now:?}");
    assert_eq!(now.holders.len(), 1);
    // The other entries are still there, behind it.
    assert!(pc.paths().contains("D:\\\\Driver") && pc.paths().contains("SteamVR"));
    // Looking again changes nothing.
    let text = pc.paths();
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    assert_eq!(pc.paths(), text);

    assert_eq!(takeover.release(), Ok(Some(openvrx_apps::Restored::AsItWas)));
    assert_eq!(pc.paths(), pc.original, "byte for byte as it was");
    assert!(registration(&runtime_files(), &data_folder()).holders.is_empty());
}

#[test]
fn turning_the_setting_off_puts_the_runtime_back_at_once() {
    let pc = Pc::new("off");
    let mut takeover = takeover();
    takeover.update(true, false);
    assert_eq!(takeover.update(false, false), &TakeoverState::Off);
    assert_eq!(pc.paths(), pc.original);
    // Dropping it now changes nothing more.
    drop(takeover);
    assert_eq!(pc.paths(), pc.original);
}

#[test]
fn steamvr_in_front_stays_there_while_it_runs_and_openvrx_comes_back_afterwards() {
    let pc = Pc::new("steamvr");
    let mut takeover = takeover();
    takeover.update(true, false);
    pc.set_paths(&pc.steamvr_in_front());
    let state = takeover.update(true, true).clone();
    assert!(matches!(&state, TakeoverState::Displaced { first: Some(first) } if same_folder(first, &pc.steamvr)), "{state:?}");
    assert!(same_folder(&first().unwrap(), &pc.steamvr), "SteamVR isn't pushed back while it runs");
    // SteamVR has ended.
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    assert!(same_folder(&first().unwrap(), &runtime_files().openvr_folder));
    takeover.release().unwrap();
    // SteamVR is in front, and nothing of OpenVRX is left in the list.
    assert!(same_folder(&first().unwrap(), &pc.steamvr));
    assert!(!pc.paths().contains("client"), "{}", pc.paths());
}

#[test]
fn the_last_part_that_lets_go_puts_the_runtime_back() {
    let pc = Pc::new("two");
    let mut takeover = takeover();
    takeover.update(true, false);
    // Another part of OpenVRX, in a process of its own, holds it too.
    let (program, arguments) = if cfg!(windows) { ("cmd.exe", &["/c", "ping -n 30 127.0.0.1 >nul"][..]) } else { ("sleep", &["30"][..]) };
    let mut other = Command::new(program).args(arguments).stdout(Stdio::null()).spawn().unwrap();
    let process = openvrx_compat::process::Process::open(other.id(), false).unwrap();
    let identity = openvrx_compat::process::Identity { pid: other.id(), started: process.started().unwrap() };
    let file = data_folder().join("holders.json");
    let mut noted: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    noted["holders"].as_array_mut().unwrap().push(serde_json::json!({ "process": identity, "role": "app" }));
    std::fs::write(&file, noted.to_string()).unwrap();

    assert_eq!(takeover.release(), Ok(None), "the other part still holds it");
    assert!(same_folder(&first().unwrap(), &runtime_files().openvr_folder));
    assert_eq!(repair(&data_folder()), Ok(None), "it still runs");

    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(repair(&data_folder()), Ok(Some(openvrx_apps::Restored::AsItWas)));
    assert_eq!(pc.paths(), pc.original);
}

#[test]
fn what_a_crashed_part_left_behind_is_put_right_by_the_next_one() {
    let pc = Pc::new("crash");
    // This test program again, as a part that takes over and crashes.
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_part_that_holds_and_crashes", "--ignored", "--nocapture"])
        .env(CRASHING_HOLDER, "1")
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(3), "the part ended as planned");
    let left = registration(&runtime_files(), &data_folder());
    assert!(left.is_openvrx && left.holders.is_empty(), "{left:?}");

    // The next part doesn't want to hold it: it puts things right.
    let mut takeover = takeover();
    assert_eq!(takeover.update(false, false), &TakeoverState::Off);
    assert_eq!(pc.paths(), pc.original);
    assert!(!data_folder().join("holders.json").exists());
}

#[test]
fn after_a_crash_the_next_part_that_holds_keeps_the_original() {
    let pc = Pc::new("crash-again");
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_part_that_holds_and_crashes", "--ignored", "--nocapture"])
        .env(CRASHING_HOLDER, "1")
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(3));
    let mut takeover = takeover();
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    takeover.release().unwrap();
    assert_eq!(pc.paths(), pc.original);
}

/// Not a test of its own: the part of the two tests above that crashes.
#[test]
#[ignore = "started by other tests"]
fn a_part_that_holds_and_crashes() {
    if std::env::var_os(CRASHING_HOLDER).is_none() {
        return;
    }
    let mut takeover = takeover();
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    // Ends the process without dropping anything, as a crash would.
    std::process::exit(3);
}

#[test]
fn a_runtime_for_tests_without_a_file_of_its_own_changes_nothing() {
    let pc = Pc::new("instance");
    std::env::remove_var("VR_PATHREG_OVERRIDE");
    let mut takeover = takeover();
    let state = takeover.update(true, false).clone();
    assert!(matches!(&state, TakeoverState::Failed(reason) if reason.contains("VR_PATHREG_OVERRIDE")), "{state:?}");
    assert!(openvrx_compat::may_register().is_err());
    assert!(repair(&data_folder()).is_err());
    drop(takeover);
    assert_eq!(pc.paths(), pc.original);
}

#[test]
fn the_watcher_follows_the_setting() {
    use std::sync::{Arc, Mutex};
    let pc = Pc::new("watcher");
    if openvrx_compat::steamvr::runs(&openvrx_compat::steamvr::processes().unwrap()) {
        eprintln!("skipped: SteamVR runs on this PC, and OpenVRX leaves it in front while it does");
        return;
    }
    // Off by default; the user has turned it on.
    let turned_on = openvrx_config::compat::CompatConfig { act_as_steamvr: true, ..Default::default() };
    let wanted = Arc::new(Mutex::new(turned_on));
    let heard = Arc::new(Mutex::new(Vec::new()));
    let (setting, told) = (Arc::clone(&wanted), Arc::clone(&heard));
    let watcher = openvrx_compat::CompatWatcher::start(
        Role::Test,
        runtime_files(),
        data_folder(),
        move || setting.lock().unwrap().clone(),
        || true,
        move |event| told.lock().unwrap().push(event),
    )
    .unwrap();
    let ours = runtime_files().openvr_folder;
    wait("OpenVRX in front", || first().is_some_and(|first| same_folder(&first, &ours)));
    assert!(openvrx_ipc::launch::RuntimeProgram::programs_may_start());

    {
        let mut setting = wanted.lock().unwrap();
        setting.act_as_steamvr = false;
        setting.start_runtime_for_programs = false;
    }
    wait("SteamVR in front again", || first().is_some_and(|first| same_folder(&first, &pc.steamvr)));
    wait("the file that stops programs", || !openvrx_ipc::launch::RuntimeProgram::programs_may_start());
    wanted.lock().unwrap().act_as_steamvr = true;
    wait("OpenVRX in front again", || first().is_some_and(|first| same_folder(&first, &ours)));
    drop(watcher);
    assert_eq!(pc.paths(), pc.original, "ending the watcher lets go");
    let heard = heard.lock().unwrap();
    assert!(heard.iter().filter(|event| matches!(event, openvrx_compat::CompatEvent::Takeover(TakeoverState::Active))).count() >= 2, "{heard:?}");
    openvrx_ipc::launch::RuntimeProgram::set_programs_may_start(true).unwrap();
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
