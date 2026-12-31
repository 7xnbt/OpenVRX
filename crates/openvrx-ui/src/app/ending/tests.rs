//! The runtime is a program that sleeps, and the sample runtime of the tests
//! answers for it.

use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use openvrx_config::RuntimeConfig;
use openvrx_ipc::server::{serve_at, ServerHub, Service};

use super::*;
use crate::sample::SampleRuntime;
use crate::Program;

/// Makes this test program hang without a window, see `stand_in`.
const STAND_IN: &str = "OPENVRX_UI_STAND_IN";

/// An address nothing else uses.
fn address(name: &str) -> Endpoint {
    let name = format!("openvrx-ui-test-{}-ending-{name}", std::process::id());
    if cfg!(windows) { Endpoint::NamedPipe(format!(r"\\.\pipe\{name}")) } else { Endpoint::Unix(std::env::temp_dir().join(name)) }
}

/// A program that sleeps for half a minute.
fn sleeper() -> Program {
    if cfg!(not(windows)) {
        return Program { file: "sh".into(), arguments: ["-c", "exec sleep 30"].map(String::from).to_vec() };
    }
    // The app adds arguments of its own, which the `#` leaves out.
    let arguments = ["-NoProfile", "-Command", "Start-Sleep 30 #"].map(String::from).to_vec();
    Program { file: "powershell.exe".into(), arguments }
}

/// An ending with nothing to end.
fn ending(endpoint: Endpoint) -> Ending {
    Ending {
        stops: true,
        change: None,
        daemon: DaemonControl::new(Some(sleeper())),
        other: None,
        unknown: false,
        endpoint,
        asked: None,
        patience: Duration::from_millis(700),
    }
}

/// A runtime somebody else started: a process, and what answers for it.
struct Runtime {
    process: Child,
    answers: Answers,
}

/// A thread that answers for a process as its runtime would.
struct Answers {
    service: Arc<SampleRuntime>,
    end: tokio::sync::watch::Sender<bool>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl Runtime {
    fn new(endpoint: Endpoint) -> Runtime {
        let sleeper = sleeper();
        let process = Command::new(sleeper.file).args(sleeper.arguments).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
        let answers = Answers::new(endpoint, process.id());
        Runtime { process, answers }
    }

    fn was_asked(&self) -> bool {
        self.answers.was_asked()
    }

    fn runs(&mut self) -> bool {
        self.process.try_wait().unwrap().is_none()
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Answers {
    fn new(endpoint: Endpoint, process: u32) -> Answers {
        let hub = ServerHub::default();
        let mut service = SampleRuntime::new(false, None, hub.clone());
        service.process = process;
        let service = Arc::new(service);
        let (end, ended) = tokio::sync::watch::channel(false);
        let (listen, serving) = (endpoint.clone(), Arc::clone(&service));
        let server = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(serve_at(listen, serving, hub, ended)).unwrap();
        });
        let listens = || match &endpoint {
            Endpoint::NamedPipe(pipe) => std::path::Path::new(pipe).exists(),
            // The file may be there before anybody listens.
            #[cfg(unix)]
            Endpoint::Unix(socket) => std::os::unix::net::UnixStream::connect(socket).is_ok(),
            #[allow(unreachable_patterns)]
            _ => unreachable!("the other system's"),
        };
        let since = Instant::now();
        while !listens() {
            assert!(since.elapsed() < Duration::from_secs(10), "it never listened");
            std::thread::sleep(Duration::from_millis(10));
        }
        Answers { service, end, server: Some(server) }
    }

    fn was_asked(&self) -> bool {
        *self.service.ended.subscribe().borrow()
    }

    fn wait_until_asked(&self) {
        let since = Instant::now();
        while !self.was_asked() {
            assert!(since.elapsed() < Duration::from_secs(10), "it wasn't asked");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The settings it has.
    fn settings(&self) -> RuntimeConfig {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        openvrx_config::parse(&runtime.block_on(self.service.config_toml()).unwrap()).unwrap()
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        self.end.send_replace(true);
        if let Some(server) = self.server.take() {
            // A failure in it has been printed.
            let _ = server.join();
        }
    }
}

#[test]
fn a_runtime_that_somebody_else_started_is_asked_and_waited_for() {
    let endpoint = address("asked");
    let mut runtime = Runtime::new(endpoint.clone());
    let thread = Ending { unknown: true, ..ending(endpoint) }.start().unwrap();
    runtime.answers.wait_until_asked();
    // It takes longer than one that was never asked would get.
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!thread.is_finished() && runtime.runs(), "it has its time");
    runtime.process.kill().unwrap();
    assert_eq!(thread.join().unwrap(), Ended::Properly);
}

#[test]
fn a_runtime_that_never_listens_is_ended_by_force() {
    let mut it = ending(address("silent"));
    it.daemon.start().unwrap();
    let process = OtherProcess::open(it.daemon.pid().unwrap(), false).unwrap();
    assert!(process.is_running());
    assert_eq!(it.run(), Ended::Forced);
    assert!(!process.is_running());
}

#[test]
fn a_runtime_that_was_asked_and_hangs_is_ended_by_force() {
    let endpoint = address("hangs");
    let mut runtime = Runtime::new(endpoint.clone());
    let long_ago = Instant::now().checked_sub(LONGEST_STOP).unwrap();
    let other = OtherProcess::open(runtime.process.id(), true);
    let asked = Some(Asked { pid: runtime.process.id(), at: long_ago });
    assert_eq!(Ending { other, asked, ..ending(endpoint) }.run(), Ended::Forced);
    let by_force = if cfg!(windows) { Some(1) } else { None };
    assert_eq!(runtime.process.wait().unwrap().code(), by_force, "by itself it would end with 0");
}

#[test]
fn the_runtime_of_an_openvrx_started_meanwhile_is_left_alone() {
    let endpoint = address("newer");
    let mut newer = Runtime::new(endpoint.clone());
    let mut old = ending(endpoint);
    old.daemon.start().unwrap();
    assert_eq!(old.run(), Ended::Forced, "the old one doesn't answer");
    assert!(!newer.was_asked() && newer.runs());
}

#[test]
fn a_runtime_that_waited_for_the_asked_one_is_asked_too() {
    let endpoint = address("waited");
    let old = Runtime::new(endpoint.clone());
    let mut it = Ending { other: OtherProcess::open(old.process.id(), true), ..ending(endpoint.clone()) };
    // The app started it while the old one was ending already.
    it.daemon.start().unwrap();
    let next = it.daemon.pid().unwrap();
    let thread = it.start().unwrap();
    old.answers.wait_until_asked();
    drop(old);
    let answers = Answers::new(endpoint, next);
    answers.wait_until_asked();
    assert!(!thread.is_finished(), "it is waited for as well");
    OtherProcess::open(next, true).unwrap().terminate().unwrap();
    let how = if cfg!(windows) { "exit code 1" } else { "ended by signal 9" };
    assert_eq!(thread.join().unwrap(), Ended::Uncleanly(how.into()), "not ended by force from here");
}

/// Settings unlike the ones of the runtime.
fn changed() -> RuntimeConfig {
    let mut config = RuntimeConfig::default();
    config.compat.keep_steamvr_from_starting = false;
    config
}

#[test]
fn a_setting_changed_just_before_quitting_arrives_first() {
    let endpoint = address("change");
    let mut runtime = Runtime::new(endpoint.clone());
    let change = Some(toml::to_string_pretty(&changed()).unwrap());
    let thread = Ending { unknown: true, change, ..ending(endpoint) }.start().unwrap();
    runtime.answers.wait_until_asked();
    assert_eq!(runtime.answers.settings(), changed());
    runtime.process.kill().unwrap();
    assert_eq!(thread.join().unwrap(), Ended::Properly);
}

#[test]
fn a_runtime_that_keeps_running_gets_the_last_change_too() {
    let endpoint = address("change-only");
    let mut runtime = Runtime::new(endpoint.clone());
    let change = Some(toml::to_string_pretty(&changed()).unwrap());
    assert_eq!(Ending { stops: false, unknown: true, change, ..ending(endpoint) }.run(), Ended::KeepsRunning);
    assert_eq!(runtime.answers.settings(), changed());
    assert!(!runtime.was_asked() && runtime.runs());
}

#[test]
fn nothing_is_waited_for_when_there_is_no_runtime() {
    let since = Instant::now();
    assert_eq!(Ending { unknown: true, ..ending(address("nobody")) }.run(), Ended::Properly);
    assert!(since.elapsed() < Duration::from_millis(500));
}

#[test]
fn a_process_that_hangs_without_its_windows_is_ended() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "app::ending::tests::stand_in", "--ignored"]).env(STAND_IN, "1");
    let since = Instant::now();
    let status = command.stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert_eq!(status.code(), Some(crate::EXIT_FAILED));
    assert!(since.elapsed() < Duration::from_secs(20));
}

/// Not a test of its own: a process that would never end.
#[test]
#[ignore = "started by another test"]
fn stand_in() {
    if std::env::var_os(STAND_IN).is_some() {
        end_after(Duration::from_millis(300));
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Real windows, small and without the keyboard: the main one and a second.
#[cfg(windows)]
#[test]
fn no_window_is_left_when_the_event_loop_has_ended() {
    use eframe::egui::{ViewportBuilder, ViewportCommand, ViewportId};
    let _only = platform::only_windows();
    const TITLES: [&str; 2] = ["OpenVRX test of quitting", "OpenVRX test of quitting, second"];
    struct Windows(Arc<std::sync::Mutex<Vec<bool>>>, u32);
    impl eframe::App for Windows {
        fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
            let builder = ViewportBuilder::default().with_title(TITLES[1]).with_inner_size([40.0, 40.0]).with_active(false).with_taskbar(false);
            ctx.show_viewport_immediate(ViewportId::from_hash_of("second"), builder, |_, _| {});
            self.1 += 1;
            if self.1 > 5 {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ctx.request_repaint();
        }

        fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
            let mut seen = self.0.lock().unwrap();
            seen.extend(TITLES.map(|title| platform::own_window_is_visible(title) == Some(true)));
            platform::hide_windows();
            seen.extend(TITLES.map(|title| platform::own_window_is_visible(title) == Some(false)));
        }
    }
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let app = Windows(seen.clone(), 0);
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title(TITLES[0]).with_inner_size([40.0, 40.0]).with_active(false).with_taskbar(false),
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    if let Err(error) = eframe::run_native("openvrx-ui-test", options, Box::new(|_| Ok(Box::new(app)))) {
        eprintln!("skipped: no window can be opened here: {error}");
        return;
    }
    assert_eq!(*seen.lock().unwrap(), [true; 4], "two windows were there, and hidden");
    platform::finish_windows();
    assert_eq!(TITLES.map(platform::own_window_is_visible), [None; 2], "and are gone");
}
