//! Tests with an app that has no windows, and nobody at its endpoint.

use std::path::PathBuf;

use egui::{Context, RawInput, ViewportEvent, ViewportId};
use openvrx_ipc::Endpoint;

use super::*;
use crate::app::crashes::Crashes;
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
    let mut app = App::talking_to(endpoint, ctx.clone(), args, programs, loaded, None, false);
    // Never the user's: a crash moves the log.
    app.crashes = Crashes::new(std::env::temp_dir().join(format!("openvrx-ui-test-no-logs-{}", std::process::id())));
    (app, ctx)
}

/// An app that says so when it tries to start its runtime: there is none.
fn app_without_runtime() -> (App, Context) {
    app(Program { file: PathBuf::from("no/such/runtime"), arguments: Vec::new() })
}

/// A script as a program, for each system's shell.
fn script(powershell: &str, sh: &str) -> Program {
    // The app adds arguments of its own, which the `#` leaves out; to `sh` they
    // are arguments of the script.
    if cfg!(windows) {
        let arguments = ["-NoProfile", "-Command", &format!("{powershell} #")].map(String::from).to_vec();
        Program { file: "powershell.exe".into(), arguments }
    } else {
        Program { file: "sh".into(), arguments: ["-c", sh].map(String::from).to_vec() }
    }
}

/// An app whose runtime does nothing for half a minute.
fn app_with_idle_runtime() -> (App, Context) {
    app(script("Start-Sleep 30", "exec sleep 30"))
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

#[test]
fn the_user_hears_of_a_runtime_that_gave_up_stopping() {
    let (mut app, _) = app(script("exit 1", "exit 1"));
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

#[test]
fn acting_as_steamvr_changes_only_that_setting() {
    let (mut app, ctx) = app_without_runtime();
    let config = openvrx_config::RuntimeConfig::default();
    app.model.config = Some(config.clone());
    app.handle(&ctx, vec![AppAction::ActAsSteamVr(true)], 1.0);
    assert_eq!(app.state.config.current(&app.model), Some(config.clone()), "there is no runtime that could take it");

    connect(&mut app, Conn::Connected);
    app.model.config = Some(config.clone());
    app.handle(&ctx, vec![AppAction::ActAsSteamVr(true)], 2.0);
    let changed = app.state.config.current(&app.model).unwrap();
    assert_eq!(crate::config_edit::diff(Some(&config), &changed), ["compat.act_as_steamvr"]);
}

#[test]
fn a_report_without_a_runtime_says_nothing_about_the_last_one() {
    let (mut app, ctx) = app_without_runtime();
    app.model.report = Some(Err("the disk was full".into()));
    // Only begun: the file would go into the user's folder.
    app.handle(&ctx, vec![AppAction::Report { reveal: false }], 1.0);
    assert_eq!(app.model.report, None);
}

/// An app whose runtime ends at once with this exit code, and that knows that
/// nobody is at its endpoint.  Its logs are in a folder of their own.
fn app_with_runtime_that_ends(name: &str, code: u32) -> App {
    // Linux knows a crash by the signal that ended the process.
    let sh = if code == ACCESS_VIOLATION { "kill -SEGV $$".to_owned() } else { format!("exit {}", code & 0xFF) };
    let (mut app, _) = app(script(&format!("exit {}", code as i32), &sh));
    let logs = std::env::temp_dir().join(format!("openvrx-ui-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&logs);
    std::fs::create_dir_all(&logs).unwrap();
    app.crashes = Crashes::new(logs);
    connect(&mut app, Conn::Down("nobody is there".into()));
    app
}

/// Let the app watch its runtime until that process has ended.
fn watch_until_it_ends(app: &mut App, now: f64) {
    let pid = app.daemon.pid().expect("it runs");
    let start = std::time::Instant::now();
    while app.daemon.pid() == Some(pid) {
        assert!(start.elapsed().as_secs() < 20, "it never ended");
        app.supervise(now);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What the runtime writes down when it crashes.
fn write_report(app: &App, ending: &str, place: &str) {
    let pid = app.daemon.pid().expect("it runs");
    let text = format!("OpenVRX test crashed\nprocess {pid}\nending {ending}\ncode 0xc0000005\nin {place}\n");
    std::fs::write(app.crashes.logs.join("openvrxd.crash.txt"), text).unwrap();
}

const ACCESS_VIOLATION: u32 = 0xC000_0005;
const STARTS_AGAIN: &str = "The runtime crashed and starts again";
const STAYS_OFF: &str = "The runtime crashed again and stays off";

#[test]
fn a_runtime_that_crashes_is_started_again_but_not_forever() {
    let mut app = app_with_runtime_that_ends("forever", ACCESS_VIOLATION);
    std::fs::write(app.crashes.log(), "the last words").unwrap();
    app.start_runtime(0.0);
    watch_until_it_ends(&mut app, 0.5);
    assert!(app.daemon.running(), "the next one runs");
    assert_eq!((app.view(), app.toasts.titles()), (RuntimeView::Starting, vec![STARTS_AGAIN]));
    assert_eq!(std::fs::read_to_string(app.crashes.logs.join("openvrxd.crashed.log")).unwrap(), "the last words");
    watch_until_it_ends(&mut app, 10.0);
    assert!(app.daemon.running(), "once more");
    watch_until_it_ends(&mut app, 20.0);
    assert!(!app.daemon.running(), "that is enough");
    assert_eq!((app.view(), app.last_failure.as_deref()), (RuntimeView::Stopped, Some(STAYS_OFF)));
    app.supervise(40.0);
    assert!(!app.daemon.running());

    // The user may still start it, and a crash much later is a new one.
    app.start_runtime(1000.0);
    watch_until_it_ends(&mut app, 1000.5);
    assert!(app.daemon.running());
    app.daemon.wait_or_kill(Duration::ZERO);
    let _ = std::fs::remove_dir_all(&app.crashes.logs);
}

#[test]
fn a_driver_that_crashes_again_doesnt_keep_the_runtime_off() {
    let mut app = app_with_runtime_that_ends("driver", ACCESS_VIOLATION);
    app.start_runtime(0.0);
    write_report(&app, "no", "driver_example.dll+0x10");
    watch_until_it_ends(&mut app, 0.5);
    assert!(app.daemon.running());
    write_report(&app, "no", "driver_example.dll+0x20");
    watch_until_it_ends(&mut app, 10.0);
    assert!(app.daemon.running(), "this one leaves the driver out");
    // If that doesn't help either, it's over.
    write_report(&app, "no", "driver_example.dll+0x20");
    watch_until_it_ends(&mut app, 20.0);
    assert!(!app.daemon.running());
    assert_eq!(app.last_failure.as_deref(), Some(STAYS_OFF));
    let _ = std::fs::remove_dir_all(&app.crashes.logs);
}

/// As crash reporters in drivers do.
#[test]
fn a_crash_is_known_as_one_also_when_a_driver_ends_the_process() {
    for code in [1, 3, 77] {
        let mut app = app_with_runtime_that_ends("own-code", code);
        app.start_runtime(0.0);
        write_report(&app, "no", "driver_example.dll+0x10");
        watch_until_it_ends(&mut app, 0.5);
        assert_eq!(app.toasts.titles(), [STARTS_AGAIN], "exit code {code}");
        assert!(app.daemon.running());
        app.daemon.wait_or_kill(Duration::ZERO);
        let _ = std::fs::remove_dir_all(&app.crashes.logs);
    }
}

#[test]
fn a_runtime_that_was_to_end_isnt_started_again() {
    type Wish = fn(&mut App);
    let wishes: [(&str, Wish); 4] = [
        ("Stop was pressed", |app| app.stop_runtime(0.2, false)),
        ("OpenVRX was closed in the headset", |app| app.runtime_leaves = true),
        ("it said that it stops", |app| app.model.state = Some(RuntimeState::Stopping)),
        ("only its report says so", |app| write_report(app, "yes", "driver_example.dll+0x10")),
    ];
    for (wish, tell) in wishes {
        let mut app = app_with_runtime_that_ends("wishes", ACCESS_VIOLATION);
        app.start_runtime(0.0);
        tell(&mut app);
        app.supervise(0.3);
        // The connection ends before the process does.
        (app.model.state, app.runtime_leaves) = (None, false);
        watch_until_it_ends(&mut app, 0.5);
        app.supervise(3.0);
        assert!(!app.daemon.running(), "{wish}");
        assert_eq!(app.toasts.titles(), ["The runtime didn't stop cleanly"], "{wish}");
        let _ = std::fs::remove_dir_all(&app.crashes.logs);
    }
}

#[test]
fn a_runtime_that_gave_up_or_was_ended_isnt_started_again() {
    for code in [1, 0xFFFF_FFFF] {
        let mut app = app_with_runtime_that_ends("gave-up", code);
        app.start_runtime(0.0);
        watch_until_it_ends(&mut app, 0.5);
        app.supervise(3.0);
        assert!(!app.daemon.running(), "exit code {code:#x}");
        assert_eq!(app.toasts.titles(), ["The runtime stopped unexpectedly"]);
        let _ = std::fs::remove_dir_all(&app.crashes.logs);
    }
}

#[test]
fn stop_also_keeps_a_crashed_runtime_from_starting_again() {
    let mut app = app_with_runtime_that_ends("stop", ACCESS_VIOLATION);
    app.start_runtime(0.0);
    // The app doesn't know yet that the connection is gone.
    connect(&mut app, Conn::Connected);
    watch_until_it_ends(&mut app, 0.5);
    app.supervise(0.6);
    assert!(!app.daemon.running() && app.autostart_pending, "it waits for that");
    app.stop_runtime(0.7, false);
    connect(&mut app, Conn::Down("it is gone".into()));
    app.supervise(0.8);
    app.supervise(5.0);
    assert!(!app.daemon.running());
    assert_eq!(app.view(), RuntimeView::Stopped);
    let _ = std::fs::remove_dir_all(&app.crashes.logs);
}
