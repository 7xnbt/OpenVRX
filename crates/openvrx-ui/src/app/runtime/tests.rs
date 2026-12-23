//! Tests with an app that has no windows, and nobody at its endpoint.

use std::path::PathBuf;

use egui::{Context, RawInput, ViewportEvent, ViewportId};
use openvrx_ipc::Endpoint;

use super::*;
use crate::app::{AppAction, Args};
use crate::backend::Update;
use crate::prefs::{Loaded, Prefs};
use crate::windows::firmware::Firmware;
use crate::{Program, Programs};

/// An app whose runtime would be `program`, and its context, which has the
/// app's fonts.
fn app(program: Program) -> (App, Context) {
    let nobody = format!("openvrx-ui-test-nobody-{}", std::process::id());
    let endpoint = if cfg!(windows) { Endpoint::NamedPipe(format!(r"\\.\pipe\{nobody}")) } else { Endpoint::Unix(std::env::temp_dir().join(nobody)) };
    let args = Args { background: true, no_runtime: true, ..Args::default() };
    let programs = Programs { runtime: Some(program), ..Programs::default() };
    let loaded = Loaded { prefs: Prefs::default(), notice: None, save: false };
    let ctx = Context::default();
    (App::talking_to(endpoint, ctx.clone(), args, programs, loaded, None, false), ctx)
}

/// An app that says so when it tries to start its runtime: there is none.
fn app_without_runtime() -> (App, Context) {
    app(Program { file: PathBuf::from("no/such/runtime"), arguments: Vec::new() })
}

/// An app whose runtime does nothing for half a minute.
#[cfg(windows)]
fn app_with_idle_runtime() -> (App, Context) {
    // The app adds arguments of its own, which the `#` leaves out.
    let arguments = ["-NoProfile", "-Command", "Start-Sleep 30 #"].map(String::from).to_vec();
    app(Program { file: "powershell.exe".into(), arguments })
}

fn connect(app: &mut App, conn: Conn) {
    app.model.apply(Update::Conn(conn));
}

/// Let the app look at whether it should close; what it tells its window.
fn close(app: &mut App, requested: bool, now: f64) -> Vec<ViewportCommand> {
    let mut input = RawInput::default();
    if requested {
        input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
    }
    let mut output = Context::default().run(input, |ctx| app.handle_close(ctx, now));
    output.viewport_output.remove(&ViewportId::ROOT).map(|root| root.commands).unwrap_or_default()
}

#[test]
fn openvrx_stays_open_while_firmware_is_written() {
    let (mut app, _) = app_without_runtime();
    let (firmware, _end) = Firmware::updating();
    app.state.tools.firmware = firmware;
    assert_eq!(close(&mut app, true, 1.0), [ViewportCommand::CancelClose]);
    assert!(app.is_open(WindowKind::Firmware), "the user sees why");
    app.state.tools.firmware = Firmware::default();
    assert_eq!(close(&mut app, true, 2.0), [], "nothing keeps it open any more");
}

#[test]
fn the_runtime_starts_only_after_the_firmware_is_written() {
    let (mut app, ctx) = app_without_runtime();
    let (firmware, end) = Firmware::updating();
    app.state.tools.firmware = firmware;
    for action in [AppAction::StartRuntime, AppAction::RestartRuntime] {
        app.handle(&ctx, vec![action], 1.0);
        assert_eq!((app.action, app.last_failure.as_deref()), (Action::None, None), "it wasn't even tried");
    }

    // The update ends, and its window starts the runtime again.
    end();
    let mut actions = Vec::new();
    let _ = ctx.run(RawInput::default(), |ctx| app.windows(ctx, 2.0, &mut actions));
    assert!(matches!(actions[..], [AppAction::StartRuntime]), "{actions:?}");
    app.handle(&ctx, actions, 2.0);
    assert_eq!(app.last_failure.as_deref(), Some("Couldn't start the runtime"), "it was tried");
}

#[test]
fn an_update_doesnt_wait_forever_for_a_runtime_that_wont_stop() {
    let (mut app, ctx) = app_without_runtime();
    connect(&mut app, Conn::Connected);
    app.stop_runtime(0.0, false);
    app.state.tools.firmware = Firmware::stopping(0.0);
    app.open_window(WindowKind::Firmware);
    for (now, busy) in [(29.0, true), (31.0, false)] {
        let _ = ctx.run(RawInput::default(), |ctx| app.windows(ctx, now, &mut Vec::new()));
        assert_eq!(app.state.tools.firmware.busy(), busy, "after {now} s");
    }
}

/// Whether the app would end the runtime if it closed now.
fn ends_the_runtime(app: &mut App) -> bool {
    app.ending().is_some()
}

#[test]
fn closing_never_waits_for_the_runtime() {
    let (mut app, _) = app_without_runtime();
    connect(&mut app, Conn::Connected);
    assert_eq!(close(&mut app, true, 0.0), [], "the window closes with this frame");
    assert!(ends_the_runtime(&mut app), "whoever started it");

    connect(&mut app, Conn::Down("it ended".into()));
    assert!(!ends_the_runtime(&mut app), "there is none");
}

#[test]
fn the_runtime_keeps_running_if_the_user_wants_that() {
    let (mut app, _) = app_without_runtime();
    app.prefs.stop_runtime_on_exit = false;
    connect(&mut app, Conn::Connected);
    assert!(!ends_the_runtime(&mut app));
    app.stop_runtime(1.0, false);
    assert!(ends_the_runtime(&mut app), "the user has just stopped it");
}

#[test]
fn a_change_made_just_before_closing_goes_along() {
    for stops in [true, false] {
        let (mut app, _) = app_without_runtime();
        app.prefs.stop_runtime_on_exit = stops;
        connect(&mut app, Conn::Connected);
        app.model.config = Some(Default::default());
        let mut changed = openvrx_config::RuntimeConfig::default();
        changed.compat.keep_steamvr_from_starting = false;
        app.state.config.set(changed.clone(), 1.0).unwrap();
        let ending = app.ending().expect("something is left to do");
        assert_eq!(ending.stops, stops);
        assert_eq!(openvrx_config::parse(ending.change.as_deref().unwrap()).unwrap(), changed);
    }
}

#[test]
fn the_app_that_found_an_ending_runtime_starts_the_next_one() {
    let (mut app, _) = app_without_runtime();
    app.autostart_pending = true;
    connect(&mut app, Conn::Connected);
    app.model.state = Some(RuntimeState::Stopping);
    for now in [1.0, 20.0] {
        app.supervise(now);
        assert_eq!((app.view(), app.last_failure.as_deref()), (RuntimeView::Starting, None));
    }
    connect(&mut app, Conn::Down("it ended".into()));
    app.supervise(20.1);
    assert_eq!(app.last_failure.as_deref(), Some("Couldn't start the runtime"), "it was tried");
}

#[test]
fn a_runtime_that_was_found_is_replaced_only_if_it_ends_at_once() {
    for (ends_after, replaced) in [(2.0, true), (6.0, false)] {
        let (mut app, _) = app_without_runtime();
        app.autostart_pending = true;
        connect(&mut app, Conn::Connected);
        app.model.state = Some(RuntimeState::Running);
        app.supervise(1.0);
        app.supervise(1.0 + ends_after);
        connect(&mut app, Conn::Down("it ended".into()));
        app.supervise(1.1 + ends_after);
        assert_eq!(app.last_failure.is_some(), replaced, "after {ends_after} s");
    }
    // The user stops it in that time: it stays off.
    let (mut app, _) = app_without_runtime();
    app.autostart_pending = true;
    connect(&mut app, Conn::Connected);
    app.supervise(1.0);
    app.stop_runtime(2.0, false);
    connect(&mut app, Conn::Down("it ended".into()));
    app.supervise(3.0);
    assert_eq!((app.view(), app.last_failure), (RuntimeView::Stopped, None));
}

/// What the app tells its window when the runtime says that it ends.
fn runtime_leaves(app: &mut App) -> Vec<ViewportCommand> {
    app.runtime_leaves = true;
    let mut output = Context::default().run(RawInput::default(), |ctx| app.leave_with_the_runtime(ctx));
    output.viewport_output.remove(&ViewportId::ROOT).map(|root| root.commands).unwrap_or_default()
}

#[test]
fn closing_openvrx_in_the_headset_closes_the_app_too() {
    let settled = || std::time::Instant::now().checked_sub(Duration::from_secs(60));
    let connected = || {
        let (mut app, _) = app_without_runtime();
        connect(&mut app, Conn::Connected);
        app.model.connected_since = settled();
        app
    };
    assert_eq!(runtime_leaves(&mut connected()), [ViewportCommand::Close]);

    let mut app = connected();
    app.stop_runtime(1.0, true);
    assert_eq!(runtime_leaves(&mut app), [], "the user restarts it here");
    let mut app = connected();
    app.model.connected_since = Some(std::time::Instant::now());
    assert_eq!(runtime_leaves(&mut app), [], "it belongs to an OpenVRX that was just closed");
    let mut app = connected();
    app.prefs.stop_runtime_on_exit = false;
    assert_eq!(runtime_leaves(&mut app), [], "they don't go together");
}

#[cfg(windows)]
#[test]
fn the_user_hears_of_a_runtime_that_gave_up_stopping() {
    let arguments = ["-NoProfile", "-Command", "exit 1 #"].map(String::from).to_vec();
    let (mut app, _) = app(Program { file: "powershell.exe".into(), arguments });
    app.start_runtime(0.0);
    app.stop_runtime(1.0, false);
    let start = std::time::Instant::now();
    while app.action != Action::None {
        assert!(start.elapsed().as_secs() < 20, "it never ended");
        app.supervise(2.0);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.toasts.titles(), ["The runtime didn't stop cleanly"]);
}

#[cfg(windows)]
#[test]
fn a_runtime_that_was_asked_to_stop_gets_its_time() {
    let (mut app, _) = app_with_idle_runtime();
    app.start_runtime(0.0);
    connect(&mut app, Conn::Connected);
    app.stop_runtime(1.0, false);
    // It stops listening first.
    connect(&mut app, Conn::Down("it is ending".into()));
    app.supervise(21.0);
    assert!(app.daemon.running(), "it was ended before its own limit");
    app.supervise(23.5);
    assert!(!app.daemon.running());
    assert_eq!(app.action, Action::None);
}

#[cfg(windows)]
#[test]
fn a_runtime_that_is_still_starting_is_asked_once_it_listens() {
    let (mut app, _) = app_with_idle_runtime();
    app.start_runtime(0.0);
    app.stop_runtime(1.0, false);
    app.supervise(3.0);
    assert_eq!(app.stop_asked, None, "nobody listens yet");
    connect(&mut app, Conn::Connected);
    app.supervise(4.0);
    assert_eq!(app.stop_asked, Some(4.0));
    app.supervise(20.0);
    assert!(app.daemon.running());
    app.supervise(26.5);
    assert!(!app.daemon.running());
}

#[cfg(windows)]
#[test]
fn a_runtime_that_never_listened_is_not_waited_for_as_long() {
    let (mut app, _) = app_with_idle_runtime();
    app.start_runtime(0.0);
    app.stop_runtime(1.0, false);
    app.supervise(6.5);
    assert!(app.daemon.running());
    app.supervise(7.5);
    assert!(!app.daemon.running());
}
