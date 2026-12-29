//! The real program in a process of its own, used the way applications and
//! the desktop app use it.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use openvrx_client::{AppIdentity, ConnectOptions, RuntimeLink};
use openvrx_config::{ApplicationProfile, HeadsetTrackerCalibration, HeadsetTrackerConfig, RuntimeConfig};
use openvrx_core::device::DeviceClass;
use openvrx_core::runtime::RuntimeState;
use openvrx_ipc::protocol::{ClientKind, Request, Response, INSTANCE_VARIABLE};
use openvrx_ipc::session::{AppApi, AppKind, AppRequest, AppResponse};
use openvrx_ipc::shared::RUNTIME_STARTING;
use openvrx_ipc::tools::{HeadsetTrackerState, HeadsetTrackerStatus, ToolRequest, ToolResponse, TrackedPart};

/// Programs find the runtime by name, so only one test at a time has one.
static ONLY_ONE: Mutex<()> = Mutex::new(());

/// A runtime of its own with made-up hardware.
struct Runtime {
    child: Child,
    home: PathBuf,
    _only_one: MutexGuard<'static, ()>,
}

impl Runtime {
    fn start(arguments: &[&str]) -> Self {
        let only_one = ONLY_ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let home = std::env::temp_dir().join(format!("openvrxd-test-{}", std::process::id()));
        // What an earlier run of a test left behind may be missing.
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var(INSTANCE_VARIABLE, format!("daemon-test-{}", std::process::id()));
        std::env::set_var("OPENVRX_HOME", &home);
        Self { child: spawn(arguments), home, _only_one: only_one }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.home.join("logs/openvrxd.log")).unwrap_or_default()
    }

    fn connect(&self, client: ClientKind, app_key: &str) -> Arc<RuntimeLink> {
        let options = options(client, app_key);
        let deadline = Instant::now() + Duration::from_secs(20);
        let link = loop {
            match RuntimeLink::connect(&options) {
                Ok(link) => break link,
                Err(error) if Instant::now() > deadline => panic!("no runtime: {error}\n{}", self.log()),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        wait("the devices", || link.block().flags.load(std::sync::atomic::Ordering::Acquire) & RUNTIME_STARTING == 0);
        link
    }

    fn wait_for_end(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the runtime doesn't end\n{}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // It has ended already in most tests.
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn spawn(arguments: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_openvrxd"))
        .args(arguments)
        // No window on the desktop of whoever runs the tests.
        .arg("--no-compositor")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the runtime's program")
}

fn options(client: ClientKind, app_key: &str) -> ConnectOptions {
    let identity = AppIdentity { app_key: app_key.into(), ..AppIdentity::current() };
    ConnectOptions { identity, client, start_runtime: false, timeout: Duration::from_secs(10) }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn settings(link: &RuntimeLink) -> RuntimeConfig {
    match link.request(Request::GetConfig).unwrap() {
        Response::Config { toml } => openvrx_config::parse(&toml).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn accepted(link: &RuntimeLink, request: Request) {
    let response = link.request(request).unwrap();
    assert!(matches!(response, Response::Ok), "{response:?}");
}

#[test]
fn applications_find_devices_and_their_limits() {
    let runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let app = runtime.connect(ClientKind::Application, "some.game");

    let headset = app.device(0).expect("a headset");
    assert!(!headset.components.is_empty() || !headset.properties.is_empty(), "{headset:?}");
    let before = app.device_pose(0);
    wait("a new pose", || app.device_pose(0).timestamp_ns > before.timestamp_ns);

    // A utility needs no picture, so it can have a session without a
    // compositor.
    let session = app.open_session(AppApi::OpenVr, AppKind::Utility, Some("Some Game")).unwrap();
    assert_eq!(session.limits().world_scale, 1.0);
    let mut new = settings(&panel);
    new.applications.insert("some.game".into(), ApplicationProfile { world_scale: Some(2.0), frame_rate_cap: Some(45.0), ..Default::default() });
    accepted(&panel, Request::SetConfig { toml: toml::to_string(&new).unwrap() });
    wait("the new limits", || session.limits().world_scale == 2.0 && session.limits().frame_rate_cap == 45.0);
    assert_eq!(openvrx_config::load(&runtime.home.join("openvrx.toml")).unwrap(), new);

    match panel.request(Request::GetSessions).unwrap() {
        Response::Sessions { sessions, .. } => {
            assert_eq!(sessions.len(), 1);
            assert_eq!((sessions[0].app_key.as_str(), sessions[0].pid), ("some.game", std::process::id()));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_seated_origin_follows_the_headset_and_is_remembered() {
    let mut runtime = Runtime::start(&["--simulate", "index"]);
    let app = runtime.connect(ClientKind::Application, "some.game");
    let before = app.block().room.load();
    app.reset_seated_origin().unwrap();
    wait("a new origin", || app.block().room.load() != before);
    let file = runtime.home.join("room-setup.toml");
    let saved = || std::fs::read_to_string(&file).unwrap_or_default();
    wait("the file", || saved().contains("[seated_origin]"));

    // What changes shortly before the end isn't lost either.
    let AppResponse::Room { mut room } = app.app(AppRequest::GetRoom).unwrap() else { panic!("no room") };
    room.play_area = [3.25, 2.0];
    room.standing.position[1] = 0.125;
    app.tell(AppRequest::SetRoom { room, keep: true }).unwrap();
    accepted(&runtime.connect(ClientKind::ControlPanel, "the desktop app"), Request::Shutdown);
    runtime.wait_for_end();
    assert!(saved().contains("3.25") && saved().contains("0.125"), "{}", saved());
}

#[test]
fn a_controller_shows_itself_and_a_headset_cannot() {
    let runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let Response::Devices { devices } = panel.request(Request::GetDevices).unwrap() else { panic!("no devices") };
    let of = |class| devices.iter().find(|d| d.descriptor.class == class).expect("one of each").descriptor.id.0;
    accepted(&panel, Request::IdentifyDevice { device: of(DeviceClass::Controller) });
    let refused = panel.request(Request::IdentifyDevice { device: of(DeviceClass::HeadMountedDisplay) }).unwrap_err();
    assert!(refused.to_string().contains("cannot vibrate"), "{refused}");
    // Made-up controllers have no driver that could turn them off, and the
    // headset isn't turned off this way: nothing pretends otherwise.
    let refused = panel.request(Request::TurnOffDevice { device: of(DeviceClass::Controller) }).unwrap_err();
    assert!(refused.to_string().contains("can't turn it off"), "{refused}");
    let refused = panel.request(Request::TurnOffDevice { device: of(DeviceClass::HeadMountedDisplay) }).unwrap_err();
    assert!(refused.to_string().contains("only controllers and trackers"), "{refused}");
}

/// What the runtime says about the headset tracker, once it was asked for
/// something.
fn headset_tracker(link: &RuntimeLink, request: ToolRequest) -> HeadsetTrackerStatus {
    match link.tool(request).unwrap() {
        Some(ToolResponse::HeadsetTracker { status }) => status,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_headset_trackers_calibration_is_kept_whatever_programs_send() {
    let mut runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let status = headset_tracker(&panel, ToolRequest::HeadsetTracker);
    assert_eq!(status, HeadsetTrackerStatus::default(), "off, and made-up hardware has no drivers");
    let refused = panel.tool(ToolRequest::CalibrateHeadsetTracker { serial: "LHR-00000001".into() }).unwrap_err();
    assert!(refused.to_string().contains("There is no headset. Connect it first."), "{refused}");
    let app = runtime.connect(ClientKind::Application, "some.game");
    assert!(app.tool(ToolRequest::UseHeadsetTracker { on: true, serial: None }).is_err(), "a game may not turn it on");
    accepted(&panel, Request::Shutdown);
    runtime.wait_for_end();

    // As the runtime writes it after a calibration.
    let file = runtime.home.join("openvrx.toml");
    let made = HeadsetTrackerCalibration {
        headset_system: "insight".into(),
        position: [0.01, 0.06, 0.12],
        rotation: [0.0, 1.0, 0.0, 0.0],
        delay: 0.0125,
        unsure_mm: 1.5,
        unsure_degrees: 0.3,
        error_mm: 1.5,
        error_degrees: 0.25,
        made_at: 1_800_000_000,
    };
    let mut config = openvrx_config::load(&file).unwrap();
    config.headset_tracker = HeadsetTrackerConfig { enabled: true, device: Some("LHR-00000001".into()), calibration: Some(made) };
    openvrx_config::save(&config, &file).unwrap();
    runtime.child = spawn(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let status = headset_tracker(&panel, ToolRequest::HeadsetTracker);
    assert_eq!(status.state, HeadsetTrackerState::LiningUp { waiting_for: Some(TrackedPart::Headset) });
    assert_eq!(status.calibration.as_ref().unwrap().made_at, 1_800_000_000);
    let choice = status.choice(None).unwrap();
    assert!(choice.serial == "LHR-00000001" && !choice.connected, "it isn't on, and still the one");

    // A program that read the settings before the calibration saves them.
    let old = RuntimeConfig { start_with_system: false, ..RuntimeConfig::default() };
    accepted(&panel, Request::SetConfig { toml: toml::to_string(&old).unwrap() });
    assert_eq!(settings(&panel), RuntimeConfig { headset_tracker: config.headset_tracker.clone(), ..old });

    let status = headset_tracker(&panel, ToolRequest::UseHeadsetTracker { on: false, serial: None });
    assert!(!status.enabled && status.state == HeadsetTrackerState::Off && status.calibration.is_some());
    let status = headset_tracker(&panel, ToolRequest::ForgetHeadsetTrackerCalibration);
    assert_eq!((status.calibration, status.device.as_deref()), (None, Some("LHR-00000001")));
    // It calibrates itself, once there is a headset.
    let status = headset_tracker(&panel, ToolRequest::UseHeadsetTracker { on: true, serial: Some("LHR-00000002".into()) });
    assert_eq!(status.device.as_deref(), Some("LHR-00000002"));
    let HeadsetTrackerState::Calibrating { waiting_for, .. } = status.state else { panic!("{status:?}") };
    assert_eq!(waiting_for, Some(TrackedPart::Headset));
    let saved = openvrx_config::load(&file).unwrap().headset_tracker;
    assert!(saved.enabled && saved.calibration.is_none());
}

#[test]
fn there_is_only_one_and_it_ends_properly() {
    let mut runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let app = runtime.connect(ClientKind::Application, "some.game");
    let session = app.open_session(AppApi::OpenXr, AppKind::Utility, None).unwrap();

    let second = spawn(&["--simulate", "vive"]).wait().unwrap();
    assert_eq!(second.code(), Some(openvrxd::EXIT_ALREADY_RUNNING));
    assert!(app.is_alive() && !session.should_quit(), "the first one isn't disturbed");

    accepted(&panel, Request::Shutdown);
    // Programs get time to leave, and the runtime still answers meanwhile.
    wait("the request to quit", || session.should_quit());
    match panel.request(Request::GetStatus).unwrap() {
        Response::Status { state, .. } => assert_eq!(state, RuntimeState::Stopping),
        other => panic!("{other:?}"),
    }
    drop(session);
    let status = runtime.wait_for_end();
    assert_eq!(status.code(), Some(0), "{}", runtime.log());
    wait("the end to be noticed", || !app.is_alive());
    let log = runtime.log();
    assert!(log.contains("the runtime has ended") && !log.contains("ERROR"), "{log}");
    let report = std::fs::read_to_string(openvrx_core::crash_report::CrashReport::path_in(&runtime.home.join("logs")));
    assert_eq!(report.unwrap(), "", "it was ready for a crash, and there was none");
}

#[test]
fn an_application_can_start_it() {
    let mut runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    accepted(&panel, Request::Shutdown);
    assert_eq!(runtime.wait_for_end().code(), Some(0), "{}", runtime.log());

    // The way it was started last is how an application starts it.
    let started = RuntimeLink::connect(&ConnectOptions { start_runtime: true, ..options(ClientKind::ControlPanel, "some.game") }).unwrap();
    wait("a headset", || started.device(0).is_some());
    accepted(&started, Request::Shutdown);
    wait("its end", || !started.is_alive());
}

#[test]
fn a_broken_settings_file_does_not_keep_it_from_starting() {
    let runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let path = runtime.home.join("openvrx.toml");
    accepted(&panel, Request::Shutdown);
    let mut runtime = runtime;
    runtime.wait_for_end();
    std::fs::write(&path, "this = = isn't right").unwrap();
    runtime.child = spawn(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let problems = match panel.request(Request::GetRuntimeInfo).unwrap() {
        Response::RuntimeInfo { info } => info.problems,
        other => panic!("{other:?}"),
    };
    assert!(problems.iter().any(|p| p.contains("openvrx.toml.broken")), "{problems:?}");
}

#[test]
fn a_damaged_play_area_is_told_until_it_is_set_up_again() {
    let mut runtime = Runtime::start(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    accepted(&panel, Request::Shutdown);
    runtime.wait_for_end();
    // Nothing is in it, and there is no copy.
    std::fs::write(runtime.home.join("room-setup.toml"), "").unwrap();
    let _ = std::fs::remove_file(runtime.home.join("room-setup.toml.bak"));
    runtime.child = spawn(&["--simulate", "vive"]);
    let panel = runtime.connect(ClientKind::ControlPanel, "the desktop app");
    let told = || match panel.request(Request::GetRuntimeInfo).unwrap() {
        Response::RuntimeInfo { info } => info.problems.iter().any(|p| p.contains("play area is damaged")),
        other => panic!("{other:?}"),
    };
    assert!(told(), "{}", runtime.log());
    accepted(&panel, Request::SetRoomSetup { toml: "floor_height = 0.1".into() });
    assert!(!told(), "the user has done what it asked for");
}

#[test]
fn an_application_is_listed_and_started_on_openvrx() {
    let mut runtime = Runtime::start(&["--simulate", "index", "--no-compositor"]);
    let link = runtime.connect(ClientKind::ControlPanel, "panel");
    let written = runtime.home.join("environment.txt");
    // Only the released program brings the libraries along; nothing loads
    // them here.
    let client = runtime.home.join("client");
    std::fs::create_dir_all(client.join("bin")).unwrap();
    for file in ["bin/vrclient_x64.dll", "openvrx_openxr.dll", "openvrx_openxr.json"] {
        std::fs::write(client.join(file), "a stand-in").unwrap();
    }
    let manifest = runtime.home.join("test.vrmanifest");
    let shell = std::env::var("ComSpec").unwrap();
    let entry = serde_json::json!({ "applications": [{
        "app_key": "test.environment",
        "launch_type": "binary",
        "binary_path_windows": shell.clone(),
        "arguments": format!("/c set > \"{}\"", written.display()),
        "strings": { "en_us": { "name": "Writes its environment" } },
    }]});
    std::fs::write(&manifest, entry.to_string()).unwrap();
    let path = manifest.display().to_string();
    let added = link.app(AppRequest::AddManifest { path: path.clone(), temporary: true }).unwrap();
    assert!(matches!(added, AppResponse::Done), "{added:?}");
    let listed = |link: &RuntimeLink| match link.request(Request::GetApplications).unwrap() {
        Response::Applications { applications } => applications.into_iter().find(|a| a.key == "test.environment"),
        other => panic!("{other:?}"),
    };
    let found = listed(&link).expect("it isn't in the list");
    assert_eq!((found.name.as_str(), found.running, found.problem), ("Writes its environment", false, None));

    accepted(&link, Request::LaunchApplication { key: "test.environment".into() });
    let has = |line: &str| std::fs::read_to_string(&written).unwrap_or_default().to_lowercase().contains(&line.to_lowercase());
    wait("the application", || has("OPENVRX_APP_KEY=test.environment"));
    assert!(has(&format!("XR_RUNTIME_JSON={}", client.join("openvrx_openxr.json").display())), "{}", std::fs::read_to_string(&written).unwrap());
    assert!(has(&format!("VR_OVERRIDE={}", client.display())));

    accepted(&link, Request::SetApplicationAutoLaunch { key: "test.environment".into(), enabled: true });
    assert!(listed(&link).unwrap().auto_launch);
    accepted_by_application(&link, AppRequest::RemoveManifest { path });
    assert_eq!(listed(&link).map(|a| a.key), None);

    // One that the user adds, and one that isn't there.
    accepted(&link, Request::AddApplication { path: shell });
    let count = |link: &RuntimeLink| match link.request(Request::GetApplications).unwrap() {
        Response::Applications { applications } => applications.iter().filter(|a| a.key == "cmd.exe").count(),
        other => panic!("{other:?}"),
    };
    assert_eq!(count(&link), 1);
    accepted(&link, Request::RemoveApplication { key: "cmd.exe".into() });
    assert_eq!(count(&link), 0);
    let missing = link.request(Request::AddApplication { path: "C:/not/there.exe".into() });
    assert!(!matches!(missing, Ok(Response::Ok)), "{missing:?}");
    accepted(&link, Request::Shutdown);
    assert!(runtime.wait_for_end().success());
}

fn accepted_by_application(link: &RuntimeLink, request: AppRequest) {
    let answer = link.app(request).unwrap();
    assert!(matches!(answer, AppResponse::Done), "{answer:?}");
}

/// Programs without a window that do nothing for a while, registered under
/// `test.<name>`, and known to be games or not.
fn sleepers(runtime: &Runtime, link: &RuntimeLink, names: &[&str]) {
    let client = runtime.home.join("client");
    std::fs::create_dir_all(client.join("bin")).unwrap();
    for file in ["bin/vrclient_x64.dll", "openvrx_openxr.dll", "openvrx_openxr.json"] {
        std::fs::write(client.join(file), "a stand-in").unwrap();
    }
    let host = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32/wscript.exe");
    let applications: Vec<_> = names
        .iter()
        .map(|name| {
            let script = runtime.home.join(format!("{name}.js"));
            // One more letter in the file for every start.
            let write =
                "var f = new ActiveXObject('Scripting.FileSystemObject').OpenTextFile(WScript.ScriptFullName + '.starts', 8, true); f.Write('x'); f.Close(); WScript.Sleep(25000);";
            std::fs::write(&script, write).unwrap();
            serde_json::json!({
                "app_key": format!("test.{name}"),
                "launch_type": "binary",
                "binary_path_windows": host.display().to_string(),
                "arguments": format!("//B //Nologo \"{}\"", script.display()),
                "strings": { "en_us": { "name": name } },
            })
        })
        .collect();
    let manifest = runtime.home.join("sleepers.vrmanifest");
    std::fs::write(&manifest, serde_json::json!({ "applications": applications }).to_string()).unwrap();
    accepted_by_application(link, AppRequest::AddManifest { path: manifest.display().to_string(), temporary: true });
}

fn starts(runtime: &Runtime, name: &str) -> usize {
    std::fs::read_to_string(runtime.home.join(format!("{name}.js.starts"))).unwrap_or_default().len()
}

fn waiting(link: &RuntimeLink) -> Option<openvrx_ipc::switching::WaitingStart> {
    match link.request(Request::GetSessions).unwrap() {
        Response::Sessions { waiting, .. } => waiting,
        other => panic!("{other:?}"),
    }
}

/// A runtime that knows already which of its applications are games.
fn runtime_that_knows(kinds: serde_json::Value) -> (Runtime, Arc<RuntimeLink>) {
    let mut runtime = Runtime::start(&["--simulate", "vive"]);
    let link = runtime.connect(ClientKind::ControlPanel, "panel");
    accepted(&link, Request::Shutdown);
    runtime.wait_for_end();
    std::fs::write(runtime.home.join("applications.json"), serde_json::json!({ "draws_world": kinds }).to_string()).unwrap();
    runtime.child = spawn(&["--simulate", "vive"]);
    let link = runtime.connect(ClientKind::ControlPanel, "panel");
    (runtime, link)
}

#[test]
fn a_double_click_starts_a_game_once() {
    let (runtime, link) = runtime_that_knows(serde_json::json!({ "test.one": true }));
    sleepers(&runtime, &link, &["one"]);
    accepted(&link, Request::LaunchApplication { key: "test.one".into() });
    accepted(&link, Request::LaunchApplication { key: "test.one".into() });
    wait("its start", || starts(&runtime, "one") > 0);
    accepted(&link, Request::LaunchApplication { key: "test.one".into() });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(starts(&runtime, "one"), 1, "{}", runtime.log());
    assert_eq!(runtime.log().matches("so this start is left out").count(), 2);
    accepted(&link, Request::CancelLaunch { key: "test.one".into() });
}

#[test]
fn a_game_waits_for_the_one_before_it_and_can_be_taken_back() {
    let (runtime, link) = runtime_that_knows(serde_json::json!({ "test.one": true, "test.two": true, "test.tool": false }));
    sleepers(&runtime, &link, &["one", "two", "tool"]);
    accepted(&link, Request::LaunchApplication { key: "test.one".into() });
    wait("the first one", || starts(&runtime, "one") == 1);
    // A tool starts beside it.
    accepted(&link, Request::LaunchApplication { key: "test.tool".into() });
    wait("the tool", || starts(&runtime, "tool") == 1);
    assert_eq!(waiting(&link), None);

    accepted(&link, Request::LaunchApplication { key: "test.two".into() });
    let shown = waiting(&link).expect("it waits");
    assert_eq!((shown.key.as_str(), shown.name.as_str(), shown.closing.as_str()), ("test.two", "two", "one"));
    accepted(&link, Request::CancelLaunch { key: "test.two".into() });
    assert_eq!(waiting(&link), None);

    // The first one has no window to close, so its process is ended after ten
    // seconds.  Both are the same program, so the second one waits for that.
    let start = Instant::now();
    accepted(&link, Request::LaunchApplication { key: "test.two".into() });
    while starts(&runtime, "two") == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "it never starts\n{}", runtime.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(start.elapsed() > Duration::from_secs(8), "it started after {:?}", start.elapsed());
    assert_eq!((waiting(&link), starts(&runtime, "one"), starts(&runtime, "two")), (None, 1, 1));
    let log = runtime.log();
    assert!(log.contains("its process was ended") && log.contains("the game that waited starts"), "{log}");
    for key in ["test.two", "test.tool"] {
        accepted(&link, Request::CancelLaunch { key: key.into() });
    }
}

#[test]
fn a_game_that_waits_does_not_start_once_the_user_picked_another_program() {
    let (runtime, link) = runtime_that_knows(serde_json::json!({ "test.one": true, "test.two": true, "test.tool": false }));
    // Nobody knows yet what the third is.
    sleepers(&runtime, &link, &["one", "two", "three", "tool"]);
    accepted(&link, Request::LaunchApplication { key: "test.one".into() });
    wait("the first one", || starts(&runtime, "one") == 1);
    accepted(&link, Request::LaunchApplication { key: "test.two".into() });
    accepted(&link, Request::LaunchApplication { key: "test.tool".into() });
    assert!(waiting(&link).is_some(), "a tool doesn't change that");
    accepted(&link, Request::LaunchApplication { key: "test.three".into() });
    assert_eq!(waiting(&link), None);
    wait("the third", || starts(&runtime, "three") == 1);
    // The first one still goes, after ten seconds.
    let start = Instant::now();
    while !runtime.log().contains("its process was ended") {
        assert!(start.elapsed() < Duration::from_secs(20), "{}", runtime.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(starts(&runtime, "two"), 0, "{}", runtime.log());
    assert!(runtime.log().contains("two doesn't start, because you started three."));
    for key in ["test.three", "test.tool"] {
        accepted(&link, Request::CancelLaunch { key: key.into() });
    }
}

#[test]
fn with_the_setting_off_games_start_beside_each_other() {
    let (runtime, link) = runtime_that_knows(serde_json::json!({ "test.one": true, "test.two": true }));
    let mut config = settings(&link);
    assert!(config.games.close_running, "it is on at first");
    config.games.close_running = false;
    accepted(&link, Request::SetConfig { toml: toml::to_string(&config).unwrap() });
    sleepers(&runtime, &link, &["one", "two"]);
    for name in ["one", "two"] {
        accepted(&link, Request::LaunchApplication { key: format!("test.{name}") });
        wait("its start", || starts(&runtime, name) == 1);
    }
    assert_eq!(waiting(&link), None);
    for name in ["one", "two"] {
        // Both still run: there is something to take back.
        accepted(&link, Request::CancelLaunch { key: format!("test.{name}") });
    }
}
