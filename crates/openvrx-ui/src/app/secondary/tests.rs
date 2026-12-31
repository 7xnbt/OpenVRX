//! Tests with an app that has no windows, and nobody at its endpoint.

use egui::{Context, RawInput, ViewportEvent, ViewportId, ViewportInfo};
use openvrx_ipc::Endpoint;

use super::*;
use crate::app::Args;
use crate::prefs::{EyeMode, Loaded, Prefs, VrViewPrefs};
use crate::Programs;

/// An app that was started with these preferences, and its context, which
/// has the app's fonts.
fn started(prefs: Prefs) -> (App, Context) {
    started_as(prefs, false)
}

fn started_as(prefs: Prefs, minimized: bool) -> (App, Context) {
    let nobody = format!("openvrx-ui-test-windows-{}", std::process::id());
    let endpoint = if cfg!(windows) { Endpoint::NamedPipe(format!(r"\\.\pipe\{nobody}")) } else { Endpoint::Unix(std::env::temp_dir().join(nobody)) };
    let args = Args { background: true, no_runtime: true, ..Args::default() };
    let loaded = Loaded { prefs, notice: None, save: false };
    let ctx = Context::default();
    (App::talking_to(endpoint, ctx.clone(), args, Programs::default(), loaded, None, minimized), ctx)
}

/// Draw the windows once; `closed` is one whose user closes it.
fn frame(app: &mut App, ctx: &Context, closed: Option<WindowKind>) {
    let mut input = RawInput::default();
    if let Some(kind) = closed {
        // Without a window system the windows are drawn inside the main
        // viewport, so that one's events are theirs.
        let info = ViewportInfo { events: vec![ViewportEvent::Close], ..ViewportInfo::default() };
        input.viewports.insert(ViewportId::ROOT, info);
        assert!(app.is_open(kind));
    }
    let _ = ctx.run(input, |ctx| app.windows(ctx, 1.0, &mut Vec::new()));
}

#[test]
fn the_vr_view_opens_again_unless_the_user_closed_it() {
    let (mut app, ctx) = started(Prefs::default());
    frame(&mut app, &ctx, None);
    assert!(!app.is_open(WindowKind::VrView) && !app.prefs.vr_view.open);
    app.handle(&ctx, vec![AppAction::Open(WindowKind::VrView)], 1.0);
    frame(&mut app, &ctx, None);
    assert!(app.prefs.vr_view.open && app.prefs_dirty_at.is_some(), "it is saved, whatever ends the app");

    // The next start.
    app.prefs.vr_view.eyes = EyeMode::Left;
    let (mut app, ctx) = started(app.prefs.clone());
    assert!(app.is_open(WindowKind::VrView));
    assert_eq!(app.prefs.vr_view, VrViewPrefs { eyes: EyeMode::Left, open: true, ..VrViewPrefs::default() });
    frame(&mut app, &ctx, Some(WindowKind::VrView));
    assert!(!app.prefs.vr_view.open);
    assert_eq!(app.prefs.vr_view.eyes, EyeMode::Left);
    let (app, _) = started(app.prefs.clone());
    assert!(!app.is_open(WindowKind::VrView));
}

/// Preferences of somebody who left the VR View open.
fn with_the_vr_view() -> Prefs {
    Prefs { vr_view: VrViewPrefs { open: true, ..VrViewPrefs::default() }, ..Prefs::default() }
}

#[test]
fn a_remembered_vr_view_leaves_the_keyboard_where_it_is() {
    let (mut app, ctx) = started(with_the_vr_view());
    let window = &app.open["vr-view"].1;
    assert_eq!((window.builder.active, window.focus), (Some(false), false));

    // One the user opens is like any other window.
    frame(&mut app, &ctx, Some(WindowKind::VrView));
    app.handle(&ctx, vec![AppAction::Open(WindowKind::VrView)], 1.0);
    let window = &app.open["vr-view"].1;
    assert_eq!((window.builder.active, window.focus), (None, true));
}

#[test]
fn a_remembered_vr_view_waits_for_the_minimized_status_window() {
    /// A frame of the status window, drawn in as many passes as egui allows.
    fn status_frame(app: &mut App, ctx: &Context, minimized: bool, now: f64) {
        let mut input = RawInput::default();
        input.viewports.insert(ViewportId::ROOT, ViewportInfo { minimized: Some(minimized), ..ViewportInfo::default() });
        let mut passes = 0;
        let _ = ctx.run(input, |ctx| {
            passes += 1;
            app.start_minimized(ctx, now);
            app.windows(ctx, 1.0, &mut Vec::new());
            ctx.request_discard("a test");
        });
        assert!(passes > 1);
    }
    let (mut app, ctx) = started_as(with_the_vr_view(), true);
    // Being minimized takes it a few frames.
    for (minimized, now) in [(false, 5.0), (false, 5.1), (true, 5.2), (true, 60.0)] {
        status_frame(&mut app, &ctx, minimized, now);
        assert!(!app.is_open(WindowKind::VrView));
        assert!(app.prefs.vr_view.open, "it is still remembered if OpenVRX ends now");
    }
    status_frame(&mut app, &ctx, false, 61.0);
    assert_eq!(app.open["vr-view"].1.builder.active, Some(false));

    // Closed, it stays closed the next time the status window is restored.
    frame(&mut app, &ctx, Some(WindowKind::VrView));
    for minimized in [true, false] {
        status_frame(&mut app, &ctx, minimized, 62.0);
        assert!(!app.is_open(WindowKind::VrView) && !app.prefs.vr_view.open);
    }

    // Where the status window can't be minimized, nothing is waited for.
    let (mut app, ctx) = started_as(with_the_vr_view(), true);
    for (now, open) in [(5.0, false), (6.0, false), (7.5, true)] {
        status_frame(&mut app, &ctx, false, now);
        assert_eq!(app.is_open(WindowKind::VrView), open);
    }
}

#[test]
fn devices_are_only_asked_for_often_when_something_shows_them_move() {
    let rate = |window, eyes, minimized| {
        let (mut app, ctx) = started(Prefs { vr_view: VrViewPrefs { eyes, ..VrViewPrefs::default() }, status_graph: true, ..Prefs::default() });
        app.add_window(window);
        let mut input = RawInput::default();
        input.viewports.insert(ViewportId::ROOT, ViewportInfo { minimized: Some(minimized), ..ViewportInfo::default() });
        let _ = ctx.run(input, |ctx| app.poll_rates(ctx));
        (app.rate.expect("one was chosen"), app.watch.frames)
    };
    // The headset's picture comes by another way, and so does its camera's.
    for window in [WindowKind::VrView, WindowKind::Camera] {
        assert_eq!(rate(window, EyeMode::Right, false), (PollRate::Normal, true), "{window:?}");
        assert_eq!(rate(window, EyeMode::Right, true), (PollRate::Background, false), "{window:?}");
    }
    assert_eq!(rate(WindowKind::VrView, EyeMode::Spectator, false), (PollRate::Live, true));
}

/// Each frame draws all the windows, and takes the graphics card's time from a
/// game.
#[test]
fn windows_with_pictures_have_nothing_drawn_without_a_reason_beside_a_game() {
    let (mut app, _) = started(Prefs::default());
    for window in [WindowKind::VrView, WindowKind::Camera] {
        app.add_window(window);
        assert_eq!(app.frame_wait(RuntimeView::Running), Some(Duration::from_secs(1)), "{window:?}");
    }
}

#[test]
fn an_entry_brings_its_window_to_the_front_every_time() {
    let (mut app, ctx) = started(Prefs::default());
    for action in [AppAction::Navigate(Page::Video), AppAction::Navigate(Page::About), AppAction::Open(WindowKind::Settings)] {
        app.handle(&ctx, vec![action], 1.0);
        assert!(std::mem::take(&mut app.open.get_mut("settings").expect("the settings").1.focus));
    }
    assert_eq!((app.settings.page, app.open.len()), (Page::About, 1), "one window, on the page that was asked for last");
}

/// There is no window here, so it goes on asking for one.
#[cfg(windows)]
#[test]
fn a_window_that_is_not_there_yet_comes_to_the_front_later() {
    let (mut app, ctx) = started(Prefs::default());
    app.handle(&ctx, vec![AppAction::Open(WindowKind::Console)], 1.0);
    frame(&mut app, &ctx, None);
    assert!(app.open["console"].1.focus);
}

/// In a process of its own, because winit allows one event loop in each.
#[cfg(windows)]
#[test]
fn a_minimized_window_of_the_app_can_bring_itself_back() {
    let mut command = std::process::Command::new(std::env::current_exe().expect("this program"));
    command.args(["--exact", "app::secondary::tests::minimized_and_back", "--ignored"]);
    let output = command.output().expect("it starts");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
}

/// Real windows, small and without the keyboard: the main one, which is
/// minimized in its first frame and knows it soon after, and another that is
/// minimized while it is open.  That one is still drawn then, so it can bring
/// itself back.
#[cfg(windows)]
#[test]
#[ignore = "started by another test"]
fn minimized_and_back() {
    use std::sync::{Arc, Mutex};

    use egui::ViewportBuilder;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    const TITLES: [&str; 2] = ["OpenVRX test of the front", "OpenVRX test of the front, second"];
    fn window(title: &str) -> ViewportBuilder {
        ViewportBuilder::default().with_title(title).with_inner_size([40.0, 40.0]).with_active(false).with_taskbar(false)
    }
    struct Windows {
        frame: u32,
        /// The frame in which the second window was lifted again.
        lifted: Option<u32>,
        minimized: Arc<Mutex<Vec<bool>>>,
        /// Whether the main window was minimized, in every frame.
        main: Arc<Mutex<Vec<bool>>>,
    }
    impl eframe::App for Windows {
        fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
            self.frame += 1;
            self.main.lock().expect("no panic before").push(ctx.input(|i| i.viewport().minimized == Some(true)));
            if self.frame == 1 {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            ctx.show_viewport_immediate(ViewportId::from_hash_of("second"), window(TITLES[1]), |_, _| {
                let minimized = |change| self.minimized.lock().expect("no panic before").extend(platform::own_window_is_minimized(TITLES[1], change));
                match (self.frame, self.lifted) {
                    // Programs that change how windows are minimized may let
                    // it take a moment, and longer on a busy PC.
                    (10.., None) if self.frame == 500 || platform::own_window_is_minimized(TITLES[1], None) == Some(true) => {
                        minimized(None);
                        minimized(Some(false));
                        self.lifted = Some(self.frame);
                    }
                    // And one that animates how a window opens shows it again
                    // at the end, also when it was minimized meanwhile.  So
                    // it is asked for more than once.
                    (frame, None) if frame % 50 == 5 => _ = platform::own_window_is_minimized(TITLES[1], Some(true)),
                    (frame, Some(lifted)) if frame == lifted + 5 => minimized(None),
                    _ => {}
                }
            });
            if self.lifted.is_some_and(|lifted| self.frame > lifted + 5) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ctx.request_repaint();
        }
    }
    let minimized = Arc::new(Mutex::new(Vec::new()));
    let main = Arc::new(Mutex::new(Vec::new()));
    let app = Windows { frame: 0, lifted: None, minimized: minimized.clone(), main: main.clone() };
    let options = eframe::NativeOptions {
        viewport: window(TITLES[0]),
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    eframe::run_native(TITLES[0], options, Box::new(|_| Ok(Box::new(app)))).expect("windows can be opened here");
    // Once it was minimized, after lifting, and five frames later.
    assert_eq!(*minimized.lock().expect("no panic before"), [true, false, false]);
    let main = main.lock().expect("no panic before");
    let since = main.iter().position(|minimized| *minimized).expect("it is minimized");
    assert!(main.len() > 15 && (1..5).contains(&since) && main[since..].iter().all(|minimized| *minimized), "{main:?}");
}
