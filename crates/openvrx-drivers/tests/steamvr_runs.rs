//! Drivers beside a running SteamVR.  A copy of this program with the name of
//! SteamVR's server plays SteamVR, so these tests are a program of their own:
//! no other test may start a driver meanwhile.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use common::{wait_until, Place, Started};
use openvrx_drivers::{steamvr_runs, DriverChoice, DriverState, Reason, Situation};

/// Makes a copy of this program play SteamVR.
const STAND_IN: &str = "OPENVRX_DRIVERS_STEAMVR_STAND_IN";
/// The manifest of a driver that always runs and is for some hardware, which
/// it can't use beside SteamVR.
const WITH_HARDWARE: &str = "\"alwaysActivate\": true, \"hmd_presence\": [\"28DE.FFFF\"]";
const REFUSED: &str = "it isn't running: SteamVR is running and uses the same hardware; close SteamVR first";

/// There is only one SteamVR for all tests.  `None` when the PC's own runs.
fn alone() -> Option<MutexGuard<'static, ()>> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    if steamvr_runs() {
        eprintln!("skipped: SteamVR runs on this PC");
        return None;
    }
    Some(guard)
}

/// SteamVR, until it's dropped.
struct SteamVr(Child);

impl SteamVr {
    fn program(place: &Place) -> PathBuf {
        let program = place.path().join(if cfg!(windows) { "vrserver.exe" } else { "vrserver" });
        if !program.exists() {
            std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        }
        program
    }

    fn start(place: &Place) -> Self {
        let mut command = Command::new(Self::program(place));
        command.args(["--exact", "stand_in", "--ignored"]).env(STAND_IN, "1");
        let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let steamvr = Self(child);
        wait_until("SteamVR runs", steamvr_runs);
        steamvr
    }
}

impl Drop for SteamVr {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.0.kill();
        let _ = self.0.wait();
        let end = std::time::Instant::now();
        while steamvr_runs() && end.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Not a test of its own: what a copy of this program does as SteamVR.
#[test]
#[ignore = "started by the other tests"]
fn stand_in() {
    if std::env::var_os(STAND_IN).is_some() {
        std::thread::sleep(Duration::from_secs(40));
    }
}

fn update(started: &Started) -> Vec<DriverChoice> {
    started.host.update(&started.runtime, &Situation::default())
}

fn choice(choices: &[DriverChoice], name: &str) -> (bool, Reason) {
    choices.iter().find(|choice| choice.name == name).map(|choice| (choice.run, choice.reason.clone())).unwrap()
}

#[track_caller]
fn assert_refused(started: &Started, name: &str) {
    let status = started.status(name);
    assert_eq!((status.state, status.message.as_str()), (DriverState::Stopped, REFUSED));
    assert!(started.host.kept_out_by_steamvr());
}

#[test]
fn a_driver_whose_turn_comes_while_steamvr_runs_starts_once_it_has_ended() {
    let Some(_alone) = alone() else { return };
    let place = Place::new("a_driver_whose_turn_comes_while_steamvr_runs_starts_once_it_has_ended");
    place.install("slow", "\"alwaysActivate\": true");
    place.install("mine", WITH_HARDWARE);
    SteamVr::program(&place);
    let started = place.start();
    started.set("slow", "loadPriority", 10);
    started.set("slow", "init_seconds", 3.0f32);
    assert_eq!(choice(&update(&started), "mine"), (true, Reason::Always));
    started.wait_for("slow", DriverState::Starting);
    let steamvr = SteamVr::start(&place);
    assert_eq!(started.status("mine").state, DriverState::Waiting, "SteamVR came up after it was chosen");
    started.wait_for("mine", DriverState::Stopped);
    assert_refused(&started, "mine");
    assert!(started.log("mine").is_empty(), "its code never ran");
    started.wait_for("slow", DriverState::Running);
    let first_start = started.log("slow").len();

    assert_eq!(choice(&update(&started), "mine"), (false, Reason::SteamVrRuns));
    assert_refused(&started, "mine");
    drop(steamvr);
    assert_eq!(choice(&update(&started), "mine"), (true, Reason::Always));
    assert!(!started.host.kept_out_by_steamvr());
    started.wait_for("mine", DriverState::Running);
    assert_eq!(started.log("slow").len(), first_start, "that one was left alone");

    // The other way round: whoever has the hardware keeps it.
    let first_start = started.log("mine").len();
    for _ in 0..3 {
        let _steamvr = SteamVr::start(&place);
        assert_eq!(choice(&update(&started), "mine"), (true, Reason::Always));
        assert_eq!(started.status("mine").state, DriverState::Running);
        assert!(!started.host.kept_out_by_steamvr());
    }
    assert_eq!(started.log("mine").len(), first_start, "it ran on");
}

#[test]
fn a_driver_that_is_refused_at_its_start_starts_once_steamvr_has_ended() {
    let Some(_alone) = alone() else { return };
    let place = Place::new("a_driver_that_is_refused_at_its_start_starts_once_steamvr_has_ended");
    place.install("mine", WITH_HARDWARE);
    let started = place.start();
    let provider = started.host.provider("mine").unwrap();
    let steamvr = SteamVr::start(&place);
    started.runtime.add_provider(provider);
    assert_refused(&started, "mine");
    drop(steamvr);
    started.set("mine", "init_error", 4711);
    assert!(choice(&update(&started), "mine").0);
    started.wait_for("mine", DriverState::Failed);
    assert!(!started.host.kept_out_by_steamvr(), "that is another reason, which doesn't go away with SteamVR");

    // Refused after it had failed for that reason.
    let steamvr = SteamVr::start(&place);
    assert_eq!(started.runtime.rescan().len(), 1, "whoever wants to start it is told");
    assert_refused(&started, "mine");
    drop(steamvr);
    started.set("mine", "init_error", 0);
    assert!(choice(&update(&started), "mine").0);
    started.wait_for("mine", DriverState::Running);
}

#[test]
fn a_driver_that_was_turned_off_meanwhile_waits_no_longer() {
    let Some(_alone) = alone() else { return };
    let place = Place::new("a_driver_that_was_turned_off_meanwhile_waits_no_longer");
    place.install("mine", WITH_HARDWARE);
    let started = place.start();
    let steamvr = SteamVr::start(&place);
    assert_eq!(choice(&update(&started), "mine"), (false, Reason::SteamVrRuns));
    assert_refused(&started, "mine");
    drop(steamvr);
    let situation = Situation { turned_off: vec!["mine".into()], ..Situation::default() };
    started.host.update(&started.runtime, &situation);
    assert!(!started.host.kept_out_by_steamvr());
    assert_eq!(started.status("mine").state, DriverState::Stopped);
}
