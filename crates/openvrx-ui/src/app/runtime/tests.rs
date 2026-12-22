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
    let programs = Programs { runtime: Some(program), art: None };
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

#[test]
fn closing_waits_as_long_as_the_runtime_may_need() {
    let (mut app, _) = app_without_runtime();
    connect(&mut app, Conn::Connected);
    assert_eq!(close(&mut app, true, 0.0), [ViewportCommand::CancelClose]);
    assert_eq!(close(&mut app, false, 20.0), [], "the runtime may still put the base stations to rest");
    assert_eq!(close(&mut app, false, 22.5), [ViewportCommand::Close]);

    let (mut app, _) = app_without_runtime();
    connect(&mut app, Conn::Connected);
    close(&mut app, true, 0.0);
    connect(&mut app, Conn::Down("it ended".into()));
    assert_eq!(close(&mut app, false, 1.0), [ViewportCommand::Close], "there is nothing to wait for");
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
