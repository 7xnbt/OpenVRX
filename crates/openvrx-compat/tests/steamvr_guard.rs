//! Keeping SteamVR from starting, with stand-ins: this test program copied
//! into a made-up SteamVR folder.  Real SteamVR is never held, started or
//! closed: `VR_PATHREG_OVERRIDE` names a file of the test, and then only the
//! SteamVR in that file counts.
#![cfg(windows)]

mod common;

use std::ffi::c_char;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Pc;
use openvrx_compat::{data_folder, runtime_files, steamvr, CompatEvent, CompatWatcher, Role, StartGuard, PACE, START_PROGRAMS};
use openvrx_config::compat::CompatConfig;

/// Says which stand-in a copy of this program plays.
const STAND_IN: &str = "OPENVRX_COMPAT_STAND_IN";
/// The SteamVR folder that a stand-in holds.
const INSTALL: &str = "OPENVRX_COMPAT_INSTALL";
/// No stand-in lives longer than this.
const LONGEST: Duration = Duration::from_secs(20);
/// What Windows says when a file is open and not shared.
const SHARING_VIOLATION: i32 = 32;

/// A process that ends with the test.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(program: &Path, part: &str) -> Command {
    let mut command = Command::new(program);
    command.args(["--exact", "stand_in", "--ignored", "--nocapture", "--test-threads", "1"]);
    command.env(STAND_IN, part).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command
}

/// Start a program of the made-up SteamVR.
fn start(program: &Path) -> std::io::Result<Running> {
    command(program, "quiet").spawn().map(Running)
}

fn refused(program: &Path) -> bool {
    match start(program) {
        Ok(_) => false,
        Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => true,
        Err(error) => panic!("{}: {error}", program.display()),
    }
}

/// Put copies of this program where SteamVR's start programs are.
fn install_programs(steamvr: &Path) -> Vec<PathBuf> {
    let me = std::env::current_exe().unwrap();
    let programs: Vec<PathBuf> = START_PROGRAMS.iter().map(|name| steamvr.join(r"bin\win64").join(name)).collect();
    for program in &programs {
        std::fs::copy(&me, program).unwrap();
    }
    programs
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn windows_refuses_to_start_what_is_held() {
    let pc = Pc::new("guard-start");
    let programs = install_programs(&pc.steamvr);
    assert!(!refused(&programs[0]), "it can be started before");
    let mut guard = StartGuard::default();
    wait("the programs to be held", || guard.hold(std::slice::from_ref(&pc.steamvr)));
    for program in &programs {
        assert!(refused(program), "{}", program.display());
    }
    guard.release();
    for program in &programs {
        assert!(!refused(program), "{}", program.display());
    }
}

#[test]
fn what_a_killed_part_held_is_free_and_the_next_one_takes_over() {
    let pc = Pc::new("guard-killed");
    let programs = install_programs(&pc.steamvr);
    let mut holder = Running(
        command(&std::env::current_exe().unwrap(), "holder").env(INSTALL, &pc.steamvr).stdout(Stdio::piped()).spawn().unwrap(),
    );
    let lines = BufReader::new(holder.0.stdout.take().unwrap()).lines();
    assert!(lines.map_while(Result::ok).any(|line| line.contains("holding")), "the stand-in couldn't hold them");
    assert!(programs.iter().all(|program| refused(program)));

    let mut next = StartGuard::default();
    assert!(!next.hold(std::slice::from_ref(&pc.steamvr)), "only one can have them");
    assert_eq!(next.held().count(), 0);
    holder.0.kill().unwrap();
    holder.0.wait().unwrap();
    assert!(!refused(&programs[0]), "they are free as soon as their holder is gone");
    wait("the next one to have them", || next.hold(std::slice::from_ref(&pc.steamvr)));
    assert!(programs.iter().all(|program| refused(program)));
}

/// The watcher of a part of OpenVRX, and what it told.
fn watch(config: &Arc<Mutex<CompatConfig>>) -> (CompatWatcher, Arc<Mutex<Vec<CompatEvent>>>) {
    watch_as(Role::Test, config, || true)
}

/// The same for one part, with an answer to whether a VR program is connected.
fn watch_as(
    role: Role,
    config: &Arc<Mutex<CompatConfig>>,
    programs: impl Fn() -> bool + Send + 'static,
) -> (CompatWatcher, Arc<Mutex<Vec<CompatEvent>>>) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let (setting, told) = (Arc::clone(config), Arc::clone(&heard));
    let settings = move || setting.lock().unwrap().clone();
    let tell = move |event| told.lock().unwrap().push(event);
    let watcher = CompatWatcher::start(role, runtime_files(), data_folder(), settings, programs, tell).unwrap();
    (watcher, heard)
}

/// Start a start program that isn't there yet, before a guard sees it.
fn start_unseen(steamvr: &Path, name: &str) -> Running {
    let folder = steamvr.join(r"bin\win64");
    let new = folder.join("new.tmp");
    std::fs::copy(std::env::current_exe().unwrap(), &new).unwrap();
    std::fs::rename(&new, folder.join(name)).unwrap();
    start(&folder.join(name)).unwrap_or_else(|error| panic!("a guard was faster: {error}"))
}

/// The watcher takes every SteamVR of the PC into account for its warnings.
fn real_steamvr_runs() -> bool {
    let runs = steamvr::runs(&steamvr::processes().unwrap());
    if runs {
        eprintln!("skipped: SteamVR runs on this PC");
    }
    runs
}

#[test]
fn a_steamvr_that_gets_through_is_closed_and_the_user_hears_of_it_once() {
    let pc = Pc::new("guard-gap");
    if real_steamvr_runs() {
        return;
    }
    let server = &install_programs(&pc.steamvr)[2];
    for name in ["vrstartup.exe", "vrcompositor.exe"] {
        std::fs::remove_file(pc.steamvr.join(r"bin\win64").join(name)).unwrap();
    }
    let config = Arc::new(Mutex::new(CompatConfig::default()));
    let (watcher, heard) = watch(&config);
    wait("SteamVR to be held", || refused(server));
    for name in ["vrstartup.exe", "vrcompositor.exe"] {
        let mut through = start_unseen(&pc.steamvr, name);
        wait("it to be closed", || through.0.try_wait().unwrap().is_some());
        assert!(refused(&pc.steamvr.join(r"bin\win64").join(name)), "it can't come back");
    }
    // Both closings have been told, or not, by the time of another look.
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert_eq!(*heard.lock().unwrap(), [CompatEvent::SteamVrRefused]);

    // The user turns it off: everything is free, and SteamVR may run.
    config.lock().unwrap().keep_steamvr_from_starting = false;
    wait("SteamVR to be free", || !refused(server));
    let mut allowed = start(server).unwrap();
    wait("the warning", || matches!(heard.lock().unwrap()[..], [_, CompatEvent::SteamVrStarted(_), ..]));
    // Turned on again, it leaves alone what was allowed to start.
    config.lock().unwrap().keep_steamvr_from_starting = true;
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert!(allowed.0.try_wait().unwrap().is_none());
    drop(watcher);
}

#[test]
fn a_steamvr_that_ran_before_stays_until_it_ends() {
    let pc = Pc::new("guard-before");
    if real_steamvr_runs() {
        return;
    }
    let programs = install_programs(&pc.steamvr);
    let mut before = start(&programs[2]).unwrap();
    let (watcher, heard) = watch(&Arc::new(Mutex::new(CompatConfig::default())));
    wait("the warning", || matches!(heard.lock().unwrap()[..], [CompatEvent::SteamVrStarted(_), ..]));
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert!(before.0.try_wait().unwrap().is_none(), "it isn't closed");
    assert!(!refused(&programs[3]), "and can start its other parts");
    before.0.kill().unwrap();
    before.0.wait().unwrap();
    wait("SteamVR to be held", || refused(&programs[2]));
    assert!(heard.lock().unwrap().contains(&CompatEvent::SteamVrEnded));
    drop(watcher);
    assert!(!refused(&programs[2]), "ending the watcher lets go");
}

#[test]
fn a_runtime_holds_steamvr_only_while_somebody_uses_it() {
    let pc = Pc::new("guard-unused");
    if real_steamvr_runs() {
        return;
    }
    let server = &install_programs(&pc.steamvr)[2];
    let config = Arc::new(Mutex::new(CompatConfig::default()));
    let connected = Arc::new(AtomicBool::new(true));
    let programs = Arc::clone(&connected);
    let (runtime, heard) = watch_as(Role::Runtime, &config, move || programs.load(Ordering::Relaxed));
    wait("SteamVR to be held for the program", || refused(server));
    connected.store(false, Ordering::Relaxed);
    wait("SteamVR to be free again", || std::fs::read(server).is_ok());

    // While the app is open, one of the two has it at any time.
    let (app, _) = watch_as(Role::App, &config, || false);
    wait("SteamVR to be held for the app", || refused(server));
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert!(refused(server));
    drop(app);

    wait("SteamVR to be free without the app", || std::fs::read(server).is_ok());
    assert_eq!(*heard.lock().unwrap(), []);
    let mut steamvr = start(server).unwrap();
    wait("the runtime to be told", || !heard.lock().unwrap().is_empty());
    std::thread::sleep(PACE + Duration::from_millis(500));
    assert_eq!(*heard.lock().unwrap(), [CompatEvent::SteamVrInstead]);
    assert!(steamvr.0.try_wait().unwrap().is_none(), "SteamVR isn't touched");
    drop(runtime);
}

type Init = unsafe extern "C" fn(*mut i32, i32, *const c_char) -> u32;

/// What a program gets that uses SteamVR's library while SteamVR is held:
/// copies of Valve's libraries, in the made-up SteamVR, try to start the
/// stand-in for `vrserver.exe` there.  With SteamVR 2.19.7 the answer is 300
/// (`VRInitError_IPC_ServerInitFailed`) after about 14 seconds.
#[test]
fn a_program_that_wants_steamvr_gets_an_error() {
    let real = std::env::var_os("ProgramFiles(x86)").map(|folder| Path::new(&folder).join(r"Steam\steamapps\common\SteamVR\bin"));
    let files = real.map(|bin| (bin.join(r"win64\openvr_api.dll"), bin.join("vrclient_x64.dll")));
    let Some((api, client)) = files.filter(|(api, client)| api.is_file() && client.is_file()) else {
        eprintln!("skipped: SteamVR's libraries aren't on this PC");
        return;
    };
    let pc = Pc::new("guard-program");
    if real_steamvr_runs() {
        return;
    }
    let server = &install_programs(&pc.steamvr)[2];
    let (api_copy, client_copy) = (pc.folder.join("openvr_api.dll"), pc.steamvr.join(r"bin\vrclient_x64.dll"));
    std::fs::copy(api, &api_copy).unwrap();
    std::fs::copy(client, &client_copy).unwrap();
    std::fs::write(pc.steamvr.join(r"bin\version.txt"), "1").unwrap();
    std::fs::create_dir_all(pc.steamvr.join(r"resources\settings")).unwrap();
    // The least that the library wants to see of SteamVR.
    for file in [r"settings\default.vrsettings", "system.vrresources"] {
        std::fs::write(pc.steamvr.join("resources").join(file), "{ \"statusicons\" : { \"HMD\" : {} } }").unwrap();
    }
    for folder in ["config", "logs"] {
        std::fs::create_dir_all(pc.folder.join(folder)).unwrap();
    }
    let mut guard = StartGuard::default();
    wait("the programs to be held", || guard.hold(std::slice::from_ref(&pc.steamvr)));
    // In a process of its own: the libraries leave threads behind.
    let started = Instant::now();
    let mut program = Running(
        command(&std::env::current_exe().unwrap(), "program").env(INSTALL, &api_copy).stdout(Stdio::piped()).spawn().unwrap(),
    );
    let lines = BufReader::new(program.0.stdout.take().unwrap()).lines();
    let answer = lines.map_while(Result::ok).find_map(|line| line.split_once("VR_Init: ").map(|(_, code)| code.trim().to_owned()));
    eprintln!("VR_Init answered {answer:?} after {:?}", started.elapsed());
    assert!(answer.is_some_and(|code| code != "0"), "the program goes on without VR");
    assert!(refused(server));
}

/// Not a test of its own: what the stand-ins do.
#[test]
#[ignore = "started by other tests"]
fn stand_in() {
    match std::env::var(STAND_IN).as_deref() {
        Ok("quiet") => std::thread::sleep(LONGEST),
        Ok("holder") => {
            let mut guard = StartGuard::default();
            let install = PathBuf::from(std::env::var_os(INSTALL).unwrap());
            wait("the programs to be held", || guard.hold(std::slice::from_ref(&install)));
            println!("holding");
            std::thread::sleep(LONGEST);
        }
        Ok("program") => {
            // SAFETY: Valve's library; loading it runs nothing but its C runtime.
            let library = unsafe { libloading::Library::new(std::env::var_os(INSTALL).unwrap()) }.unwrap();
            let mut error = -1;
            // SAFETY: `uint32_t VR_InitInternal2(EVRInitError*, EVRApplicationType, const char*)`; 4 is a utility, which needs no headset.
            unsafe { (library.get::<Init>(b"VR_InitInternal2\0").unwrap())(&mut error, 4, std::ptr::null()) };
            println!("VR_Init: {error}");
            // Without unloading what may still have threads.
            std::process::exit(0);
        }
        _ => {}
    }
}
