//! Closing SteamVR on Linux, with stand-ins: this test program copied into a
//! made-up SteamVR folder.  Real SteamVR is never started or closed:
//! `VR_PATHREG_OVERRIDE` names a file of the test, and then only the SteamVR
//! in that file counts.
#![cfg(target_os = "linux")]

mod common;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Pc;
use openvrx_compat::{data_folder, openxr, runtime_files, steamvr, CompatEvent, CompatWatcher, Role, PACE};
use openvrx_config::compat::CompatConfig;

/// Says which stand-in a copy of this program plays.
const STAND_IN: &str = "OPENVRX_COMPAT_STAND_IN";
/// No stand-in lives longer than this.
const LONGEST: Duration = Duration::from_secs(20);

/// A process that ends with the test.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    fn has_ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}

/// Start a program of the made-up SteamVR.
fn start(pc: &Pc, name: &str, part: &str) -> Running {
    let program = pc.steamvr.join("bin/linux64").join(name);
    // Not over the old one: that can't be written while it runs.
    let new = program.with_extension("new");
    std::fs::copy(std::env::current_exe().unwrap(), &new).unwrap();
    std::fs::rename(&new, &program).unwrap();
    let mut command = Command::new(&program);
    command.args(["--exact", "stand_in", "--ignored", "--nocapture", "--test-threads", "1"]);
    let child = command.env(STAND_IN, part).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let ready = pc.folder.join(format!("ready-{}", child.id()));
    let running = Running(child);
    wait("a stand-in to be ready", || ready.exists());
    running
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn names(list: &[steamvr::SteamVrProcess]) -> Vec<&str> {
    list.iter().map(|process| process.name.as_str()).collect()
}

#[test]
fn closing_asks_first_and_ends_the_rest_by_force() {
    let pc = Pc::new("linux-close");
    let elsewhere = pc.folder.join("Other/bin/linux64");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (mut monitor, mut server) = (start(&pc, "vrmonitor", "polite"), start(&pc, "vrserver", "stubborn"));
    // Another program of the same name is none of SteamVR's.
    std::fs::copy("/bin/sleep", elsewhere.join("vrcompositor")).unwrap();
    let mut other = Running(Command::new(elsewhere.join("vrcompositor")).arg("20").spawn().unwrap());
    let found = steamvr::processes().unwrap();
    assert!(steamvr::runs(&found) && found.iter().all(|process| process.pid != other.0.id()), "{found:?}");

    let closed = steamvr::close_in(&pc.steamvr, Duration::from_secs(1)).unwrap();
    assert_eq!((names(&closed.ended), names(&closed.forced)), (vec!["vrmonitor"], vec!["vrserver"]), "{closed:?}");
    assert!(closed.failed.is_empty());
    wait("both ends", || monitor.has_ended() && server.has_ended());
    assert!(!other.has_ended());
}

#[test]
fn a_server_without_the_monitor_is_asked_itself() {
    let pc = Pc::new("linux-close-server");
    let mut server = start(&pc, "vrserver", "polite");
    let closed = steamvr::close_in(&pc.steamvr, Duration::from_secs(5)).unwrap();
    assert_eq!((names(&closed.ended), closed.forced.len()), (vec!["vrserver"], 0), "{closed:?}");
    wait("its end", || server.has_ended());
}

#[test]
fn a_steamvr_that_starts_while_openvrx_is_in_use_is_closed_and_the_user_hears_of_it_once() {
    let pc = Pc::new("linux-watcher");
    let mut before = start(&pc, "vrserver", "polite");
    let heard = Arc::new(Mutex::new(Vec::new()));
    let config = Arc::new(Mutex::new(CompatConfig::default()));
    let (setting, told) = (Arc::clone(&config), Arc::clone(&heard));
    let settings = move || setting.lock().unwrap().clone();
    let tell = move |event| told.lock().unwrap().push(event);
    let watcher = CompatWatcher::start(Role::Test, runtime_files(), data_folder(), settings, || true, tell).unwrap();
    wait("the warning", || matches!(heard.lock().unwrap()[..], [CompatEvent::SteamVrStarted(_), ..]));
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert!(!before.has_ended(), "one that ran before stays");
    drop(before);
    wait("the end of it to be noticed", || heard.lock().unwrap().contains(&CompatEvent::SteamVrEnded));

    heard.lock().unwrap().clear();
    for _ in 0..2 {
        let mut next = start(&pc, "vrserver", "polite");
        wait("it to be closed", || next.has_ended());
    }
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert_eq!(*heard.lock().unwrap(), [CompatEvent::SteamVrRefused]);

    config.lock().unwrap().keep_steamvr_from_starting = false;
    std::thread::sleep(PACE + Duration::from_millis(500));
    let mut allowed = start(&pc, "vrserver", "polite");
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert!(!allowed.has_ended(), "the user allows it");
    drop(watcher);
}

#[test]
fn openvrx_becomes_the_openxr_runtime_without_other_rights_and_goes_again() {
    let pc = Pc::new("linux-openxr");
    let config = pc.folder.join("config-home");
    let file = config.join("openxr/1/active_runtime.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{ \"other\": 1 }").unwrap();
    std::env::set_var("XDG_CONFIG_HOME", &config);
    let files = runtime_files();
    let data = openvrx_compat::openxr_data_folder();
    let change = |on| openxr::change_as_administrator(Path::new("not needed"), on, &files, &data);
    assert!(change(true).unwrap_err().contains("openvrx_openxr.json"), "its manifest is missing");
    std::fs::write(&files.openxr_manifest, "{}").unwrap();
    change(true).unwrap();
    assert_eq!(openxr::openxr_runtime(&files), (Some(files.openxr_manifest.clone()), true));
    change(false).unwrap();
    assert_eq!(openxr::openxr_runtime(&files), (Some(file.clone()), false));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ \"other\": 1 }");
    assert!(change(false).unwrap_err().contains("nothing to take back"));
}

/// Not a test of its own: what the stand-ins do.
#[test]
#[ignore = "started by other tests"]
fn stand_in() {
    let Ok(part) = std::env::var(STAND_IN) else { return };
    if part == "stubborn" {
        // SAFETY: nothing runs in place of the signal.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    }
    let folder = std::env::current_exe().unwrap().ancestors().nth(4).unwrap().to_owned();
    std::fs::write(folder.join(format!("ready-{}", std::process::id())), "").unwrap();
    std::thread::sleep(LONGEST);
}
