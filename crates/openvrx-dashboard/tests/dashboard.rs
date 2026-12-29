//! The whole dashboard against a runtime with made-up devices.
#![cfg(windows)]

mod bench;

use std::time::{Duration, Instant};

use bench::{is_refused, on_overlay, wait_until, Bench, Program, TestOptions, TestRuntime, HEADSET, LEFT, MONITOR, RIGHT};
use glam::{Quat, Vec2, Vec3};
use openvrx_config::{OpensOn, RailSide};
use openvrx_core::pose::Pose;
use openvrx_dashboard::desktop::InputEvent;
use openvrx_dashboard::easel::Panel;
use openvrx_dashboard::placement::PANEL;
use openvrx_dashboard::pointer::Part;
use openvrx_dashboard::state::{Page, Popover, Section};
use openvrx_ipc::events;
use openvrx_ipc::session::{
    AppKind, AppRequest, AppResponse, KeyboardRequest, OverlayAnchor, OverlayInput, OverlayPurpose, OverlayScroll, OverlayState, PageOptions,
};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};
use openvrx_room_setup::{CalibrationQuality, RoomSetup, SetupPlace, HEADSET_ON_FLOOR_M};

const MOUSE: [u32; 7] = [
    events::MOUSE_MOVE,
    events::MOUSE_BUTTON_DOWN,
    events::MOUSE_BUTTON_UP,
    events::FOCUS_ENTER,
    events::FOCUS_LEAVE,
    events::SCROLL_DISCRETE,
    events::SCROLL_SMOOTH,
];

fn near(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn numbers(data: &[u32; 8]) -> [f32; 2] {
    [f32::from_bits(data[0]), f32::from_bits(data[1])]
}

#[test]
fn the_system_button_opens_it_in_front_of_the_user_and_closes_it() {
    let bench = Bench::start();
    assert!(bench.visible().is_empty(), "{:?}", bench.visible());
    for (heading, pitch, position) in
        [(0.0_f32, 0.0_f32, Vec3::new(0.0, 1.7, 0.0)), (2.0, -0.8, Vec3::new(1.0, 1.2, -0.5)), (-1.2, 0.6, Vec3::new(-0.4, 1.9, 2.0))]
    {
        let orientation = Quat::from_rotation_y(heading) * Quat::from_rotation_x(pitch);
        bench.test().set_pose(HEADSET, Pose { position, orientation, ..Pose::identity_valid() });
        bench.open();
        let record = bench.overlay("main");
        assert!(record.state.visible && record.image.is_some(), "{record:?}");
        assert!(near(record.state.color[3], bench.test().config().dashboard.opacity, 1e-3), "it has appeared");
        let middle = on_overlay(&record, Vec2::splat(0.5), PANEL.y / PANEL.x);
        let seen = Quat::from_rotation_y(-heading) * (middle - position);
        assert!(seen.abs_diff_eq(Vec3::new(0.0, -0.13, -1.05), 2e-3), "{seen} at {heading}, {pitch}");
        let bar = on_overlay(&bench.overlay("bar"), Vec2::splat(0.5), 150.0 / 900.0);
        let bar = Quat::from_rotation_y(-heading) * (bar - position);
        assert!(bar.y < -0.5 && near(bar.x, 0.0, 1e-3) && bar.z < -0.8, "{bar}");
        // It stays in the room when the head turns.
        bench.test().set_pose(HEADSET, Pose { position, orientation: Quat::from_rotation_y(heading + 1.0), ..Pose::identity_valid() });
        bench.frames(5);
        assert_eq!(bench.overlay("main").state.anchor, record.state.anchor);
        bench.close();
        wait_until("everything is hidden", || bench.visible().is_empty());
    }
}

#[test]
fn closed_it_draws_nothing_and_opens_quickly() {
    let bench = Bench::start();
    bench.open();
    bench.close();
    std::thread::sleep(Duration::from_millis(300));
    let frames = bench.seen().frames;
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(bench.seen().frames, frames, "nothing is drawn while it is closed");
    let start = Instant::now();
    bench.test().manager.show_dashboard(true).unwrap();
    wait_until("it can be seen", || bench.visible().iter().any(|o| o == "main"));
    assert!(start.elapsed() < Duration::from_millis(250), "it took {:?}", start.elapsed());
}

#[test]
fn buttons_are_clicked_on_flat_and_on_curved_panels() {
    for curvature in [0.0, 1.0] {
        let mut options = TestOptions::default();
        options.config.dashboard.curvature = curvature;
        let bench = Bench::with(options);
        // The settings are read by then.
        std::thread::sleep(Duration::from_millis(300));
        bench.open();
        assert_eq!(bench.overlay("main").state.curvature > 0.01, curvature > 0.0);
        // At the far ends of the bar, where a curve matters most.
        bench.click("settings");
        assert_eq!(bench.seen().page, Page::Settings(Section::Video));
        assert!(bench.test().vibrations().iter().any(|v| v.device == RIGHT), "the hand feels it");
        bench.click("section:4");
        assert_eq!(bench.seen().page, Page::Settings(Section::Devices));
        bench.click("menu");
        assert_eq!(bench.seen().popover, Some(Popover::Menu));
        bench.click("library");
        assert_eq!((bench.seen().page, bench.seen().popover), (Page::Library, None));
        assert!(bench.visible().iter().any(|o| o == "cursor") && bench.visible().iter().any(|o| o == "beam.1"));
    }
}

#[test]
fn a_rail_on_the_right_is_clicked_on_flat_and_on_curved_panels() {
    for curvature in [0.0, 1.0] {
        let mut options = TestOptions::default();
        options.config.dashboard.curvature = curvature;
        options.config.dashboard.layout.rail_side = RailSide::Right;
        let bench = Bench::with(options);
        std::thread::sleep(Duration::from_millis(300));
        bench.open();
        let (panel, at) = bench.find("devices");
        let button = bench.place(panel, at);
        let edge = on_overlay(&bench.overlay("main"), Vec2::new(1.0, 0.5), PANEL.y / PANEL.x);
        assert!(panel == Panel::Rail && button.x > edge.x, "{button} is to the right of {edge}");
        // The first and the last one, where a curve matters most.
        bench.click("settings");
        assert_eq!(bench.seen().page, Page::Settings(Section::Video));
        bench.click("menu");
        assert_eq!(bench.seen().popover, Some(Popover::Menu));
        let menu = on_overlay(&bench.overlay("popover"), Vec2::splat(0.5), 1.0);
        assert!(menu.x < edge.x, "the menu {menu} is over the panel");
        // It can be used: this one only asks whether to go on.
        bench.click("shutdown");
        assert_eq!(bench.seen().popover, Some(Popover::Sure));
        bench.click("stay");
        assert!(!bench.test().asked().shutdown);
        bench.click("library");
        assert_eq!(bench.seen().page, Page::Library);
    }
}

#[test]
fn the_rail_changes_sides_while_it_is_open() {
    let bench = Bench::start();
    bench.open();
    let x = |bench: &Bench| {
        let (panel, at) = bench.find("library");
        bench.place(panel, at).x
    };
    assert!(x(&bench) < 0.0);
    bench.click("settings");
    bench.click("section:10");
    assert_eq!(bench.seen().page, Page::Settings(Section::Customize));
    bench.click("rail-side:1");
    wait_until("it is on the other side", || x(&bench) > 0.0);
    wait_until("it is saved", || bench.test().config().dashboard.layout.rail_side == RailSide::Right);
    bench.click("library");
    assert_eq!(bench.seen().page, Page::Library);
}

#[test]
fn it_opens_on_the_page_the_user_wants() {
    for (opens_on, page) in [(OpensOn::Last, Page::Room), (OpensOn::Library, Page::Library), (OpensOn::Desktop, Page::Desktop)] {
        let mut options = TestOptions::default();
        options.config.dashboard.layout.opens_on = opens_on;
        let bench = Bench::with(options);
        std::thread::sleep(Duration::from_millis(300));
        bench.open();
        bench.click("room");
        assert_eq!(bench.seen().page, Page::Room);
        bench.close();
        bench.open();
        assert_eq!(bench.seen().page, page, "{opens_on:?}");
        bench.close();
        // A page a program asks for comes first.
        let mut other = Program::start("asks", AppKind::Overlay);
        let own = other.session.create_overlay("asks.main", "Asks", OverlayPurpose::DashboardPage).unwrap();
        other.picture(&own, 64, 64);
        other.session.link().tell(AppRequest::ShowDashboard { visible: true, page: Some(own.id()) }).unwrap();
        wait_until("its page is shown", || bench.seen().open && bench.seen().page == Page::Other(own.id()));
    }
}

#[test]
fn a_new_theme_shows_while_it_is_open() {
    let bench = Bench::start();
    bench.open();
    bench.point_at(RIGHT, "settings");
    let beam = || bench.overlay("beam.1").state.color;
    let stock = beam();
    assert!(stock[2] > stock[0], "light blue: {stock:?}");
    std::fs::write(bench.folder.join("ui.toml"), "mode = \"dark\"\n[swatches]\nsky = \"#EFA37A\"\nslate = \"#A85432\"\n").unwrap();
    wait_until("the theme's accent is in the beam", || beam()[0] > beam()[2] + 0.1);
    assert!(bench.seen().open);
}

#[test]
fn the_other_hand_takes_over_without_clicking() {
    let bench = Bench::start();
    bench.open();
    bench.point_at(RIGHT, "settings");
    bench.point_at(LEFT, "library");
    bench.pull(RIGHT);
    assert_eq!(bench.seen().page, Page::Settings(Section::Video));
    bench.pull(LEFT);
    assert_eq!(bench.seen().page, Page::Settings(Section::Video), "this only says which hand leads");
    bench.pull(LEFT);
    assert_eq!(bench.seen().page, Page::Library);
}

#[test]
fn clicking_elsewhere_closes_a_menu_and_closing_hides_everything() {
    let bench = Bench::start();
    bench.open();
    bench.click("quick");
    assert_eq!(bench.seen().popover, Some(Popover::Quick));
    assert!(bench.visible().iter().any(|o| o == "popover"));
    bench.point(RIGHT, bench.place(Panel::Main, egui::pos2(20.0, 500.0)));
    bench.pull(RIGHT);
    assert_eq!(bench.seen().popover, None);
    bench.click("quick");
    bench.close();
    wait_until("everything is hidden", || bench.visible().is_empty());
    bench.open();
    assert_eq!(bench.seen().popover, None, "it opens without the old menu");
}

#[test]
fn the_handle_moves_it() {
    let bench = Bench::start();
    bench.open();
    let before = on_overlay(&bench.overlay("main"), Vec2::splat(0.5), PANEL.y / PANEL.x);
    let (panel, at) = bench.find("handle");
    let handle = bench.place(panel, at);
    bench.point(RIGHT, handle);
    bench.trigger(RIGHT, 1.0);
    bench.point(RIGHT, handle + Vec3::new(0.0, 0.25, 0.0));
    bench.trigger(RIGHT, 0.0);
    let after = on_overlay(&bench.overlay("main"), Vec2::splat(0.5), PANEL.y / PANEL.x);
    assert!(after.y - before.y > 0.1, "from {before} to {after}");
    bench.click("recenter");
    bench.frames(5);
    let again = on_overlay(&bench.overlay("main"), Vec2::splat(0.5), PANEL.y / PANEL.x);
    assert!(again.abs_diff_eq(before, 2e-3), "back to {before}, not {again}");
}

#[test]
fn limits_of_the_running_application_arrive_in_the_settings() {
    let bench = Bench::start();
    let game = Program::start("a.game", AppKind::Scene);
    bench.open();
    bench.click("playing");
    assert_eq!(bench.seen().page, Page::Playing);
    bench.click("app-resolution-");
    wait_until("the limit counts", || game.session.limits().render_scale != 1.0);
    // The runtime keeps the settings after it has passed the limits on.
    let kept = || bench.test().config().applications.get("a.game").and_then(|profile| profile.render_scale);
    wait_until("the limit is kept", || kept().is_some());
    let saved = kept().expect("a value");
    assert_eq!(game.session.limits().render_scale, saved);
    // Other programs don't notice.
    assert_eq!(bench.test().config().compositor.render_scale, 1.0);
    bench.click("quit");
    wait_until("the game is asked to quit", || game.session.should_quit());
}

#[test]
fn a_page_of_another_program_gets_the_mouse() {
    let bench = Bench::start();
    let mut other = Program::start("a.page", AppKind::Overlay);
    let page = other.session.create_overlay("a.page.main", "A page", OverlayPurpose::DashboardPage).unwrap();
    page.set_input(OverlayInput { mouse: true, scroll: OverlayScroll::Steps, ..OverlayInput::default() }).unwrap();
    page.set_mouse_scale([400.0, 200.0]).unwrap();
    page.set_page_options(PageOptions { close_button: true, keyboard_button: true, unlisted: false }).unwrap();
    other.picture(&page, 800, 400);
    bench.open();
    bench.click(&format!("page:{}", page.id()));
    assert_eq!(bench.seen().page, Page::Other(page.id()));
    let record = || bench.test().compositor.overlays().into_iter().find(|o| o.setup.id == page.id()).unwrap();
    wait_until("the page is shown", || record().state.visible);
    assert!(record().state.sort_order > bench.overlay("main").state.sort_order);

    other.events(&[]);
    bench.point(RIGHT, on_overlay(&record(), Vec2::new(0.25, 0.75), 0.5));
    bench.trigger(RIGHT, 1.0);
    bench.trigger(RIGHT, 0.0);
    let heard = other.events(&MOUSE);
    let kinds: Vec<u32> = heard.iter().map(|e| e.kind).collect();
    assert_eq!(kinds.iter().filter(|k| **k == events::FOCUS_ENTER).count(), 1, "{kinds:?}");
    let click: Vec<_> = heard.iter().filter(|e| [events::MOUSE_BUTTON_DOWN, events::MOUSE_BUTTON_UP].contains(&e.kind)).collect();
    assert_eq!(click.len(), 2, "{kinds:?}");
    for event in click {
        // y goes up.
        let [x, y] = numbers(&event.data);
        assert!(near(x, 100.0, 2.0) && near(y, 50.0, 2.0) && event.data[2] == 1, "{x}, {y}");
        assert_eq!(event.overlay, page.id());
    }
    bench.test().set_input(RIGHT, "/input/thumbstick/y", 1.0);
    let scrolled = other.wait_for("the page is scrolled", events::SCROLL_DISCRETE);
    assert_eq!(numbers(&scrolled.data)[1], 1.0);
    bench.test().set_input(RIGHT, "/input/thumbstick/y", 0.0);

    // What its options ask for.
    bench.click("keyboard");
    bench.click("key:23");
    let typed = other.wait_for("a key arrives", events::KEYBOARD_INPUT);
    assert!(typed.data[0] != 0 && typed.overlay == page.id());
    bench.click("close-page");
    other.wait_for("the page hears that it should close", events::OVERLAY_CLOSED);

    bench.click("key:Hide");
    bench.point(RIGHT, on_overlay(&record(), Vec2::splat(0.5), 0.5));
    other.events(&[]);
    bench.click("library");
    wait_until("the page is hidden", || !record().state.visible);
    other.wait_for("the mouse has left", events::FOCUS_LEAVE);
}

#[test]
fn a_program_can_ask_for_a_page() {
    let bench = Bench::start();
    let mut other = Program::start("asks", AppKind::Overlay);
    let page = other.session.create_overlay("asks.main", "Asks", OverlayPurpose::DashboardPage).unwrap();
    other.picture(&page, 64, 64);
    other.session.link().tell(AppRequest::ShowDashboard { visible: true, page: Some(page.id()) }).unwrap();
    wait_until("its page is shown", || bench.seen().open && bench.seen().page == Page::Other(page.id()));
    drop(page);
    bench.frames(10);
    assert!(bench.seen().open, "a page that goes away takes nothing with it");
}

#[test]
fn the_keyboard_types_into_another_program_while_a_game_waits() {
    let bench = Bench::start();
    let game = Program::start("waits", AppKind::Scene);
    wait_until("the game has the input", || game.session.state() == SessionState::Focused);
    let mut other = Program::start("types", AppKind::Overlay);
    let request = KeyboardRequest { description: "Your name".into(), text: "x".into(), max_chars: 8, user_value: 77, ..KeyboardRequest::default() };
    other.session.link().tell(AppRequest::ShowKeyboard(request)).unwrap();
    wait_until("the keyboard is there", || bench.seen().typed.as_deref() == Some("x"));
    wait_until("it can be seen", || bench.visible().iter().any(|o| o == "keyboard"));
    assert!(!bench.seen().open && !bench.visible().iter().any(|o| o == "main"));
    wait_until("the game waits", || game.session.state() == SessionState::Visible);
    bench.frames(10);
    bench.click("key:Space");
    let typed = other.wait_for("a key arrives", events::KEYBOARD_INPUT);
    assert_eq!((typed.data[0], typed.data[2]), (u32::from(b' '), 77));
    assert_eq!(bench.seen().typed.as_deref(), Some("x "));
    bench.click("key:Backspace");
    assert_eq!(other.wait_for("another key arrives", events::KEYBOARD_INPUT).data[0], 8);
    bench.click("key:Done");
    other.wait_for("the text is finished", events::KEYBOARD_DONE);
    let AppResponse::Text { text } = other.session.link().app(AppRequest::GetKeyboardText).unwrap() else { panic!("no text") };
    assert_eq!(text, "x");
    wait_until("the keyboard is gone", || bench.visible().is_empty());
    wait_until("the game goes on", || game.session.state() == SessionState::Focused);

    // The program takes it back.
    other.session.link().tell(AppRequest::ShowKeyboard(KeyboardRequest { direct: true, ..KeyboardRequest::default() })).unwrap();
    wait_until("it is there again", || bench.seen().typed.is_some());
    other.session.link().tell(AppRequest::HideKeyboard).unwrap();
    wait_until("and gone", || bench.seen().typed.is_none() && bench.visible().is_empty());
}

#[test]
fn an_overlay_in_the_world_is_clicked_while_a_game_runs() {
    let bench = Bench::start();
    let game = Program::start("plays", AppKind::Scene);
    wait_until("the game has the input", || game.session.state() == SessionState::Focused);
    let mut other = Program::start("floats", AppKind::Overlay);
    let overlay = other.session.create_overlay("floats.main", "Floats", OverlayPurpose::World).unwrap();
    other.picture(&overlay, 200, 100);
    overlay.set_mouse_scale([200.0, 100.0]).unwrap();
    let transform = [[1.0, 0.0, 0.0, 0.5], [0.0, 1.0, 0.0, 1.5], [0.0, 0.0, 1.0, -1.5]];
    let state = OverlayState { visible: true, anchor: OverlayAnchor::Room { transform, seated: false }, width_m: 0.6, ..OverlayState::default() };
    overlay.set_state(&state).unwrap();
    overlay.set_input(OverlayInput { mouse: true, always: true, ..OverlayInput::default() }).unwrap();
    // Nobody points at it, so the game goes on.
    bench.frames(10);
    assert_eq!(game.session.state(), SessionState::Focused);
    assert!(bench.visible().is_empty(), "{:?}", bench.visible());

    bench.point(RIGHT, Vec3::new(0.65, 1.425, -1.5));
    wait_until("the game gets nothing any more", || game.session.state() == SessionState::Visible);
    assert!(bench.visible().iter().any(|o| o == "cursor"));
    bench.trigger(RIGHT, 1.0);
    assert_eq!(game.session.state(), SessionState::Visible);
    bench.trigger(RIGHT, 0.0);
    let down = other.wait_for("the click arrives", events::MOUSE_BUTTON_DOWN);
    let [x, y] = numbers(&down.data);
    assert!(near(x, 150.0, 1.5) && near(y, 25.0, 1.5), "{x}, {y}");
    bench.point(RIGHT, Vec3::new(-2.0, 1.0, -1.0));
    wait_until("the game has the input again", || game.session.state() == SessionState::Focused);
    assert!(bench.visible().is_empty(), "{:?}", bench.visible());
}

#[test]
fn the_desktop_is_used_with_mouse_and_keyboard() {
    let bench = Bench::start();
    bench.open();
    bench.click("desktop");
    wait_until("the desktop is shown", || bench.visible().iter().any(|o| o == "desktop"));
    let record = bench.overlay("desktop");
    let aspect = (MONITOR[3] - MONITOR[1]) as f32 / (MONITOR[2] - MONITOR[0]) as f32;
    assert!(near(record.state.aspect([640, 360]).unwrap(), aspect, 1e-3));
    let image = record.image.expect("a picture");
    let reference = openvrx_ipc::shared::ImageRef { swapchain: image.swapchain, image: image.image, slice: 0, reserved: 0 };
    let pixel = bench.test().compositor.read_pixel(record.setup.session, reference, 300, 200).unwrap();
    assert!(pixel[0].abs_diff(20) < 3 && pixel[1].abs_diff(40) < 3 && pixel[2].abs_diff(200) < 3 && pixel[3] == 255, "{pixel:?}");

    bench.point(RIGHT, on_overlay(&record, Vec2::new(0.75, 0.25), aspect));
    bench.pc.events.lock().unwrap().clear();
    bench.trigger(RIGHT, 1.0);
    bench.trigger(RIGHT, 0.0);
    let events = std::mem::take(&mut *bench.pc.events.lock().unwrap());
    let buttons: Vec<_> = events.iter().filter(|e| matches!(e, InputEvent::Button { .. })).collect();
    assert_eq!(buttons, [&InputEvent::Button { right: false, down: true }, &InputEvent::Button { right: false, down: false }]);
    bench.point(RIGHT, on_overlay(&record, Vec2::new(0.5, 0.5), aspect));
    let moves: Vec<[i32; 2]> =
        bench.pc.events.lock().unwrap().iter().filter_map(|e| if let InputEvent::Move(at) = e { Some(*at) } else { None }).collect();
    let last = moves.last().expect("the mouse moved");
    assert!((last[0] - 220).abs() <= 2 && (last[1] - 230).abs() <= 2, "{last:?} isn't the middle of the monitor");

    bench.click("keyboard");
    assert!(!bench.visible().iter().any(|o| o == "bar"), "the keyboard takes the bar's place");
    bench.pc.events.lock().unwrap().clear();
    bench.click("key:Enter");
    let keys: Vec<_> = bench
        .pc
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| if let InputEvent::Key(stroke) = e { Some((stroke.code, stroke.down)) } else { None })
        .collect();
    assert_eq!(keys, [(0x1C, true), (0x1C, false)]);
    bench.click("key:Hide");
    wait_until("the bar is back", || bench.visible().iter().any(|o| o == "bar"));
    bench.close();
    wait_until("the desktop is hidden", || bench.visible().is_empty());
}

#[test]
fn the_desktop_on_a_hand_is_in_front_of_the_panel_and_a_detached_one_behind_it() {
    let bench = Bench::start();
    bench.open();
    bench.click("desktop");
    wait_until("the desktop is shown", || bench.visible().iter().any(|o| o == "desktop"));
    let order = |name: &str| bench.overlay(name).state.sort_order;
    let presses = || {
        bench.pc.events.lock().unwrap().clear();
        bench.trigger(RIGHT, 1.0);
        bench.trigger(RIGHT, 0.0);
        let events = std::mem::take(&mut *bench.pc.events.lock().unwrap());
        events.iter().filter(|e| matches!(e, InputEvent::Button { .. })).count()
    };

    // Detached it is where the panel is: what is seen is what is clicked.
    bench.click("dock-detach");
    wait_until("it is behind the panel", || order("desktop") < order("main"));
    let middle = Panel::Main.size() / 2.0;
    bench.point(RIGHT, bench.place(Panel::Main, middle.to_pos2()));
    assert_eq!(presses(), 0, "the panel in front of it gets the click");
    bench.click("library");
    wait_until("the library can be seen and used", || bench.seen().page == Page::Library);

    // On a hand it is before the panel, so a click there is for the PC.
    bench.click("desktop");
    bench.click("dock-left");
    wait_until("it is on the hand", || order("desktop") > order("main"));
    // Between the other hand and the panel.
    let hand = Vec3::new(-0.05, 1.05, -0.45);
    bench.test().set_pose(LEFT, Pose { position: hand, orientation: Quat::IDENTITY, ..Pose::identity_valid() });
    bench.frames(30);
    let OverlayAnchor::Device { transform, .. } = bench.overlay("desktop").state.anchor else { panic!("it doesn't hang on a device") };
    bench.point(RIGHT, hand + openvrx_ipc::shared::Placement::from_rows(&transform).translation());
    assert_eq!(presses(), 2, "the desktop gets the click");
}

fn application(key: &str, name: &str, problem: Option<&str>) -> ApplicationEntry {
    ApplicationEntry {
        key: key.into(),
        name: name.into(),
        source: ApplicationSource::Steam,
        executable: None,
        image: None,
        hero: None,
        poster: None,
        logo: None,
        apis: Vec::new(),
        auto_launch: false,
        notes: Vec::new(),
        running: false,
        problem: problem.map(str::to_owned),
    }
}

#[test]
fn an_application_is_started_and_the_dashboard_makes_way_for_it() {
    let bench = Bench::start();
    bench.open();
    wait_until("the list is asked for", || bench.seen().frames > 30);
    bench.test().set_library(Ok(vec![application("one", "One", None), application("two", "Two", Some("It has no program."))]));
    wait_until("the list is shown", || bench.seen().marks.iter().any(|(_, m)| m.places.contains_key("app:one")));
    bench.click("app:one");
    wait_until("it is started", || bench.test().asked().started == ["one"]);
    let memory = bench.folder.join("dashboard.toml");
    wait_until("it is remembered", || std::fs::read_to_string(&memory).is_ok_and(|text| text.contains("one")));
    let _game = Program::start("one", AppKind::Scene);
    wait_until("the dashboard closes", || !bench.seen().open);
    assert_eq!(bench.seen().notice, None, "a game that starts is no news");
}

/// Whether the first thing is left of the second one.
fn is_before(bench: &Bench, first: &str, second: &str) -> bool {
    let marks = bench.seen().marks;
    let left = |name: &str| marks.iter().find_map(|(_, marks)| marks.places.get(name)).map(|place| place.left());
    left(first).zip(left(second)).is_some_and(|(first, second)| first < second)
}

#[test]
fn a_game_that_was_started_elsewhere_is_first_in_the_library() {
    let bench = Bench::start();
    let entries = ["one", "two", "three"].map(|key| application(key, key, None));
    bench.test().set_library(Ok(entries.into()));
    // The dashboard is closed all the while.
    let memory = bench.folder.join("dashboard.toml");
    let game = Program::start("three", AppKind::Scene);
    wait_until("it is remembered", || std::fs::read_to_string(&memory).is_ok_and(|text| text.contains("three")));
    // Neither a tool nor a program that isn't in the library is played.
    let _tool = Program::start("two", AppKind::Overlay);
    drop(game);
    let _stranger = Program::start("stranger", AppKind::Scene);
    bench.open();
    bench.find("app:one");
    assert!(is_before(&bench, "app:three", "app:one") && is_before(&bench, "app:one", "app:two"));
    let text = std::fs::read_to_string(&memory).unwrap();
    assert!(!text.contains("two") && !text.contains("stranger"), "{text}");
}

#[test]
fn favorites_and_the_order_are_kept_and_home_shows_the_whole_library() {
    let bench = Bench::start();
    let entries = ["a", "b", "c", "d", "e", "f"].map(|key| application(key, key, None));
    bench.test().set_library(Ok(entries.into()));
    bench.open();
    let has = |name: &str| bench.seen().marks.iter().any(|(_, marks)| marks.places.contains_key(name));
    bench.click("star:app:b");
    wait_until("favorites can be listed", || has("order:favorites"));
    bench.click("order:favorites");
    wait_until("only they are listed", || has("all:b") && !has("all:a"));
    let text = std::fs::read_to_string(bench.folder.join("dashboard.toml")).unwrap();
    assert!(text.contains("favorites = [\"b\"]") && text.contains("order = \"favorites\""), "{text}");
    assert!(bench.test().asked().started.is_empty(), "a star starts nothing");

    bench.click("search");
    bench.click("key:16");
    wait_until("nothing has a Q", || !has("app:b"));
    // The keyboard is where the bar was, so the way home is on the rail.
    bench.click("library");
    wait_until("all of it is there again", || has("app:a") && has("app:b"));
    wait_until("the keyboard is gone", || !bench.visible().iter().any(|o| o == "keyboard"));
}

#[test]
fn a_game_that_was_asked_to_quit_is_shown_until_it_is_gone() {
    let bench = Bench::start();
    let game = Program::start("one", AppKind::Scene);
    bench.open();
    bench.click("playing");
    bench.click("quit");
    wait_until("the game is asked to quit", || game.session.should_quit());
    let has = |name: &str| bench.seen().marks.iter().any(|(_, marks)| marks.places.contains_key(name));
    wait_until("nothing more can be done with it", || !has("quit") && !has("resume"));
    assert_eq!(bench.seen().page, Page::Playing);
    assert!(has("playing"), "it still has its place on the bar");
    drop(game);
    wait_until("the library is shown", || bench.seen().page == Page::Library && !has("playing"));
}

#[test]
fn the_library_is_searched_and_back_goes_back() {
    let bench = Bench::start();
    bench.open();
    bench.test().set_library(Ok(vec![application("one", "Quiet Moon", None), application("two", "Loud Sun", None)]));
    bench.find("app:one");
    bench.click("search");
    // Q and U; both fit only one of the names.
    bench.click("key:16");
    bench.click("key:22");
    wait_until("the other one is gone", || {
        let marks = bench.seen().marks;
        let there = |name: &str| marks.iter().any(|(_, marks)| marks.places.contains_key(name));
        there("app:one") && !there("app:two")
    });
    bench.click("search-clear");
    bench.find("app:two");
    bench.click("search");
    wait_until("the keyboard is gone", || !bench.visible().iter().any(|o| o == "keyboard"));

    bench.click("room");
    wait_until("the room is shown", || bench.seen().page == Page::Room);
    bench.click("status");
    wait_until("the status is shown", || matches!(bench.seen().page, Page::Settings(_)));
    bench.click("back");
    wait_until("the room is back", || bench.seen().page == Page::Room);
    bench.click("back");
    wait_until("the library is back", || bench.seen().page == Page::Library);
    // There is nothing before it.
    bench.click("back");
    bench.frames(5);
    assert_eq!(bench.seen().page, Page::Library);
}

#[test]
fn settings_count_at_once_and_stay() {
    let bench = Bench::start();
    bench.open();
    let before = bench.overlay("main").state.width_m;
    bench.click("settings");
    bench.click("section:1");
    assert_eq!(bench.seen().page, Page::Settings(Section::Dashboard));
    bench.click("size+");
    wait_until("the panel has another size", || (bench.overlay("main").state.width_m - before).abs() > 0.01);
    wait_until("it is saved", || bench.test().config().dashboard.scale != 1.0);
}

#[test]
fn the_headset_tracker_is_calibrated_with_the_headset_on() {
    use openvrx_ipc::tools::ToolRequest;
    let bench = Bench::start();
    bench.test().set_headset_tracker(openvrx_ipc::headset_tracker::sample::headset_tracker("new"));
    // The section is for the advanced settings.
    std::fs::write(bench.folder.join("ui.toml"), "advanced = true").unwrap();
    bench.open();
    bench.click("settings");
    bench.click("section:7");
    assert_eq!(bench.seen().page, Page::Settings(Section::Tracking));
    bench.click("headset-tracker-device:1");
    bench.click("headset-tracker-on");
    let turn_on = ToolRequest::UseHeadsetTracker { on: true, serial: Some("LHR-00000002".into()) };
    wait_until("it is turned on and calibrates itself", || bench.test().asked().headset_tracker == [turn_on.clone()]);
    // The runtime says that it goes on, and the page follows.
    bench.click("headset-tracker-cancel");
    wait_until("it is given up", || bench.test().asked().headset_tracker.last() == Some(&ToolRequest::CancelHeadsetTrackerCalibration));
    bench.find("headset-tracker-on");
}

#[test]
fn the_loudness_is_changed_and_the_room_is_centered() {
    let room = RoomSetup { play_area_size: Vec2::new(3.0, 3.0), floor_height: Some(0.0), ..RoomSetup::default() };
    let bench = Bench::with(TestOptions { room, ..TestOptions::default() });
    bench.test().set_pose(HEADSET, Pose { position: Vec3::new(0.3, 1.7, 0.2), ..Pose::identity_valid() });
    bench.open();
    bench.click("quick");
    wait_until("the loudness is known", || bench.seen().marks.iter().any(|(_, m)| m.places.contains_key("output-mute")));
    bench.click("output-mute");
    wait_until("it is quiet", || bench.pc.sound.lock().unwrap().output.as_ref().unwrap().muted);
    bench.click("room");
    assert_eq!(bench.seen().page, Page::Room);
    bench.click("center");
    wait_until("the room is another one", || near(bench.test().room().play_area_center.x, 0.3, 0.01));
    assert_eq!(bench.test().room().play_area_size, Vec2::new(3.0, 3.0), "it came along");
    assert!(bench.test().room().chaperone.is_empty());
    bench.click("undo-room");
    wait_until("and the old one again", || bench.test().room().play_area_center.x == 0.0);
}

#[test]
fn messages_of_programs_come_into_view_and_go() {
    let bench = Bench::start();
    let mut other = Program::start("tells", AppKind::Overlay);
    let request = AppRequest::Notify { text: "Hello there".into(), overlay: None, lasting: true, user_value: 5 };
    let AppResponse::Notice { notice } = other.session.link().app(request).unwrap() else { panic!("no notice") };
    wait_until("it is in view", || bench.visible() == ["notice"]);
    // The bench hears of a frame after the runtime has it.
    wait_until("the bench knows it", || bench.seen().notice.is_some());
    assert_eq!(bench.seen().notice.unwrap(), ("Program tells".to_owned(), "Hello there".to_owned()));
    bench.open();
    bench.click("notice");
    let gone = other.wait_for("it was read", events::NOTICE_DESTROYED);
    assert_eq!((gone.data[0], gone.data[2]), (5, notice));
    wait_until("it is gone", || !bench.visible().iter().any(|o| o == "notice"));
}

#[test]
fn it_ends_with_the_runtime() {
    let mut bench = Bench::start();
    bench.open();
    let start = Instant::now();
    assert_eq!(bench.end(), 0);
    assert!(start.elapsed() < Duration::from_secs(2), "the daemon would have killed it after {:?}", start.elapsed());
}

#[test]
fn it_survives_the_loss_of_its_graphics_device_and_of_its_session() {
    let bench = Bench::start();
    bench.open();
    bench.probe.break_graphics();
    wait_until("it starts over", || bench.seen().stages == 2);
    wait_until("it is closed", || !bench.test().manager.dashboard_open());
    bench.open();
    wait_until("the main panel is back", || bench.visible().iter().any(|o| o == "main"));
    let session = bench.overlay("main").setup.session;
    bench.test().manager.quit_session(session).unwrap();
    wait_until("it starts over again", || bench.seen().stages == 3);
    wait_until("it is closed again", || !bench.test().manager.dashboard_open());
    bench.open();
    // What was seen last is from before.
    wait_until("the main panel is back again", || bench.visible().iter().any(|o| o == "main"));
    bench.frames(25);
    bench.click("settings");
    assert_eq!(bench.seen().page, Page::Settings(Section::Video));
}

#[test]
fn the_seams_of_the_test_hold() {
    // The dashboard's parts are where the compositor was told they are.
    let bench = Bench::start();
    bench.open();
    let surfaces = bench.seen().surfaces;
    let (_, main) = surfaces.iter().find(|(part, _)| *part == Part::Panel).unwrap();
    for uv in [Vec2::ZERO, Vec2::ONE, Vec2::new(0.9, 0.2)] {
        let at = egui::pos2(uv.x * PANEL.x, uv.y * PANEL.y);
        assert!(bench.place(Panel::Main, at).abs_diff_eq(main.point(uv), 1e-3));
    }
    // Only OpenVRX's own programs may add to the dashboard.
    let other = Program::start("pretends", AppKind::Overlay);
    assert!(is_refused(other.session.create_overlay("fake", "Fake", OverlayPurpose::Dashboard)));
}

#[test]
fn what_the_menu_and_the_settings_ask_for_reaches_the_runtime() {
    let bench = Bench::start();
    bench.open();
    bench.click("settings");
    bench.click("section:4");
    let left = format!("find:{LEFT}");
    bench.click(&left);
    wait_until("the controller is to vibrate", || !bench.test().asked().identified.is_empty());
    bench.click("menu");
    bench.click("shutdown");
    bench.click("stay");
    assert!(!bench.test().asked().shutdown, "it asks first");
    bench.click("shutdown");
    bench.click("shutdown-yes");
    wait_until("the runtime is to end", || bench.test().asked().shutdown);
}

#[test]
fn a_controller_on_the_floor_tells_its_height() {
    let room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    let bench = Bench::with(TestOptions { room, ..TestOptions::default() });
    bench.open();
    bench.click("room");
    bench.click("floor");
    let on_the_floor = Vec3::new(0.3, -0.4, 0.2);
    bench.test().set_pose(LEFT, Pose { position: on_the_floor, orientation: Quat::IDENTITY, ..Pose::identity_valid() });
    wait_until("the floor is measured", || bench.test().room().floor_height != Some(0.0));
    let height = bench.test().room().floor_height.unwrap();
    assert!((-0.5..-0.35).contains(&height), "{height}");
    let room = bench.test().room();
    assert_eq!((room.play_area_center, room.play_area_size), (Vec3::ZERO, RoomSetup::default().play_area_size), "nothing else has changed");
}

/// A runtime whose headset is tracked by base stations, and has no play area
/// yet.
fn with_base_stations() -> TestRuntime {
    let test = TestRuntime::with(TestOptions::default());
    test.device(HEADSET).update_descriptor(|headset| headset.tracking_system = "lighthouse".into());
    test
}

/// Something with this name is on a panel.
fn has(bench: &Bench, name: &str) -> bool {
    bench.seen().marks.iter().any(|(_, m)| m.places.contains_key(name))
}

/// Lay the left controller on the floor and wait until it is measured.
fn lay_down(bench: &Bench, place: Vec3) {
    bench.test().set_pose(LEFT, Pose { position: place, orientation: Quat::IDENTITY, ..Pose::identity_valid() });
    wait_until("the floor is measured", || has(bench, "floor-lower"));
}

#[test]
fn without_a_play_area_the_room_page_opens_and_a_stationary_one_is_set_up() {
    let bench = Bench::asking(with_base_stations(), true);
    bench.test().set_pose(HEADSET, Pose { position: Vec3::new(0.5, 1.7, -0.3), ..Pose::identity_valid() });
    wait_until("the room page opens by itself", || bench.seen().open && bench.seen().page == Page::Room);
    bench.frames(25);
    bench.click("setup-next");
    bench.click("kind-spot");
    bench.click("setup-next");
    // Measuring begins by itself.
    lay_down(&bench, Vec3::new(0.3, -0.4, 0.2));
    assert_eq!(bench.test().room(), RoomSetup::default(), "half a room isn't saved");
    bench.click("setup-next");
    let shown = || bench.test().compositor.boundary().drawing;
    wait_until("the circle is on the floor", || shown().is_some_and(|line| line.points.len() > 20));
    bench.click("setup-radius+");
    bench.click("setup-next");
    assert!(!bench.test().room().has_play_area(), "it is looked at first");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().has_play_area());
    let room = bench.test().room();
    assert!((-0.5..-0.35).contains(&room.floor_height.unwrap()), "{room:?}");
    assert!(near(room.stationary_radius().unwrap(), 1.05, 0.01), "{room:?}");
    assert!(near(room.play_area_center.x, 0.5, 0.01) && near(room.play_area_center.z, -0.3, 0.01), "around the user: {room:?}");
    wait_until("the circle is gone", || shown().is_none());
    bench.click("setup-next");
    wait_until("the room is shown", || has(&bench, "set-up"));
}

#[test]
fn nothing_is_asked_while_the_room_is_set_up_on_the_pc() {
    let test = with_base_stations();
    test.set_up_room(SetupPlace::Pc, true);
    let bench = Bench::asking(test, true);
    std::thread::sleep(Duration::from_secs(7));
    assert!(!bench.seen().open, "the user follows the steps on the PC");
    // Opened by hand, the page says where it goes on, and can take it over.
    bench.open();
    bench.click("room");
    wait_until("it says where", || has(&bench, "setup-here"));
    assert!(!has(&bench, "setup-next"));
    bench.click("setup-here");
    wait_until("it goes on here", || has(&bench, "setup-next"));
    wait_until("the runtime knows", || bench.test().room_set_up_by() == Some(SetupPlace::Headset));
    bench.click("setup-next");
    bench.click("kind-spot");
    // The PC takes it back, and gives it up: it goes on here.
    bench.test().set_up_room(SetupPlace::Pc, true);
    wait_until("it says where", || has(&bench, "setup-here"));
    // Closed to use the triggers on the PC: it isn't for them to go on here.
    bench.close();
    assert_eq!(told(&bench, 2), Vec::<String>::new());
    bench.open();
    bench.test().set_up_room(SetupPlace::Pc, false);
    wait_until("it is the same page", || has(&bench, "kind-spot"));
    wait_until("the runtime knows", || bench.test().room_set_up_by() == Some(SetupPlace::Headset));
    // Once the page knows that too, a tool that drags the room ends nothing.
    std::thread::sleep(Duration::from_secs(3));
    bench.test().set_room(RoomSetup { play_area_center: Vec3::X, ..bench.test().room() });
    std::thread::sleep(Duration::from_secs(3));
    assert!(has(&bench, "kind-spot"), "it is still the same page");
    bench.click("setup-cancel");
    wait_until("nobody is at it", || bench.test().room_set_up_by().is_none());
}

#[test]
fn a_play_area_from_the_pc_ends_the_setup_that_was_begun_here() {
    let mut before = RoomSetup::default();
    before.make_stationary(Vec3::ZERO, 0.0, 1.0, 0.0, CalibrationQuality::Good);
    for closed in [false, true] {
        let bench = Bench::with(TestOptions { room: before.clone(), ..TestOptions::default() });
        bench.open();
        bench.click("room");
        bench.click("new-edge");
        wait_until("the runtime knows", || bench.test().room_set_up_by() == Some(SetupPlace::Headset));
        bench.test().set_up_room(SetupPlace::Pc, true);
        wait_until("it says where", || has(&bench, "setup-here"));
        if closed {
            bench.close();
        }
        // They keep the floor, and save another circle.
        let mut theirs = before.clone();
        theirs.make_stationary(Vec3::X, 0.0, 1.3, 0.0, CalibrationQuality::Good);
        bench.test().set_room(theirs.clone());
        bench.test().set_up_room(SetupPlace::Pc, false);
        if closed {
            bench.frames(5);
            std::thread::sleep(Duration::from_millis(500));
            bench.open();
        }
        wait_until("the new play area is shown", || has(&bench, "set-up"));
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(bench.test().room_set_up_by(), None, "nobody goes on with the old one");
        assert_eq!(bench.test().room(), theirs);
    }
}

/// The titles of all messages within some seconds, while it is closed.
fn told(bench: &Bench, seconds: u64) -> Vec<String> {
    let (mut titles, start) = (Vec::new(), Instant::now());
    while start.elapsed() < Duration::from_secs(seconds) {
        let title = bench.seen().notice.map(|(title, _)| title);
        titles.extend(title.filter(|title| titles.last() != Some(title)));
        std::thread::sleep(Duration::from_millis(50));
    }
    titles
}

#[test]
fn a_missing_play_area_is_mentioned_once_and_not_twice() {
    let bench = Bench::asking(with_base_stations(), true);
    wait_until("the room page opens by itself", || bench.seen().open && bench.seen().page == Page::Room);
    bench.frames(25);
    // Closed in the middle of it: only that is told.
    bench.click("setup-next");
    bench.close();
    assert_eq!(told(&bench, 9), ["Your play area isn't finished"]);
    // Given up: nothing new to say, however often it is closed.
    bench.open();
    bench.click("setup-cancel");
    for _ in 0..2 {
        bench.close();
        assert!(told(&bench, 1).is_empty());
        bench.open();
    }
}

#[test]
fn not_now_is_answered_once() {
    let bench = Bench::asking(with_base_stations(), true);
    wait_until("the room page opens by itself", || bench.seen().open && bench.seen().page == Page::Room);
    bench.frames(25);
    bench.click("room-later");
    bench.close();
    let missing = || bench.seen().notice.is_some_and(|(title, _)| title == "Your play area isn't set up");
    wait_until("the user is told", missing);
    std::thread::sleep(Duration::from_secs(4));
    wait_until("they have read it", || bench.seen().notice.is_none());
    bench.open();
    bench.close();
    std::thread::sleep(Duration::from_secs(1));
    assert!(!missing());
}

#[test]
fn the_headset_itself_finds_the_floor() {
    let bench = Bench::on(with_base_stations());
    let wear = |x: f32, y: f32| bench.test().set_pose(HEADSET, Pose { position: Vec3::new(x, y, 0.2), ..Pose::identity_valid() });
    wear(0.4, 1.7);
    bench.open();
    bench.click("room");
    bench.click("setup-next");
    bench.click("kind-spot");
    bench.click("setup-next");
    bench.click("headset-floor");
    wait_until("it waits for the headset", || has(&bench, "stop-floor"));
    wear(0.4, -0.2);
    wait_until("the floor is found", || has(&bench, "floor-lower"));
    wear(0.4, 1.7);
    bench.click("setup-next");
    bench.frames(20);
    bench.click("setup-next");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().has_play_area());
    let room = bench.test().room();
    assert!(near(room.floor_height.unwrap(), -0.2 - HEADSET_ON_FLOOR_M, 0.01) && near(room.play_area_center.x, 0.4, 0.01), "{room:?}");
}

#[test]
fn a_headset_with_a_floor_of_its_own_is_never_asked() {
    // The test runtime's headset says that it is tracked in another way.
    let bench = Bench::asking(TestRuntime::with(TestOptions::default()), true);
    std::thread::sleep(Duration::from_secs(7));
    assert!(!bench.seen().open, "nobody has asked for the dashboard");
    // By hand it works, and the floor needn't be measured.
    bench.open();
    bench.click("room");
    bench.click("setup-next");
    bench.click("kind-spot");
    bench.click("setup-next");
    bench.click("keep-floor");
    bench.click("setup-next");
    bench.click("setup-next");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().has_play_area());
    assert_eq!(bench.test().room().floor_height, Some(0.0));
}

/// Hold a controller over the floor, pointing straight down.
fn hold_over(bench: &Bench, hand: u32, x: f32, z: f32) {
    let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    bench.test().set_pose(hand, Pose { position: Vec3::new(x, 0.9, z), orientation: down, ..Pose::identity_valid() });
}

/// Move it from one place to the next without hurry.
fn walk(bench: &Bench, hand: u32, corners: &[(f32, f32)]) {
    for pair in corners.windows(2) {
        let (from, to) = (Vec2::from(pair[0]), Vec2::from(pair[1]));
        let steps = (from.distance(to) / 0.06).ceil() as usize;
        for i in 0..=steps {
            let at = from.lerp(to, i as f32 / steps as f32);
            hold_over(bench, hand, at.x, at.y);
            bench.frames(1);
        }
        bench.frames(12);
    }
}

/// Draw with one controller along these corners.
fn draw(bench: &Bench, hand: u32, corners: &[(f32, f32)]) {
    hold_over(bench, hand, corners[0].0, corners[0].1);
    bench.frames(30);
    bench.trigger(hand, 1.0);
    walk(bench, hand, corners);
    bench.trigger(hand, 0.0);
}

/// The page where the edge is made, on a floor that is there.
fn at_the_edge(headset: Vec3) -> Bench {
    let room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    let bench = Bench::with(TestOptions { room, ..TestOptions::default() });
    bench.test().set_pose(HEADSET, Pose { position: headset, ..Pose::identity_valid() });
    // The other hand hangs down, or it would lead while this one draws.
    hold_over(&bench, LEFT, -0.5, 0.0);
    bench.open();
    bench.click("room");
    bench.click("new-edge");
    wait_until("the edge can be made", || has(&bench, "setup-method:0"));
    bench
}

#[test]
fn the_boundary_is_drawn_on_the_floor_with_either_controller() {
    let bench = Bench::asking(with_base_stations(), true);
    bench.test().set_pose(HEADSET, Pose { position: Vec3::new(0.0, 1.7, 0.0), ..Pose::identity_valid() });
    wait_until("the room page opens by itself", || bench.seen().open && bench.seen().page == Page::Room);
    bench.frames(25);
    bench.click("setup-next");
    bench.click("kind-room");
    bench.click("setup-next");
    lay_down(&bench, Vec3::new(0.3, 0.02, 0.2));
    bench.click("setup-next");

    // Three sides with the left hand.
    let shown = || bench.test().compositor.boundary().drawing;
    draw(&bench, LEFT, &[(1.6, 1.4), (-1.6, 1.4), (-1.6, -1.2), (1.6, -1.2)]);
    wait_until("the line is on the floor", || shown().is_some_and(|line| line.points.len() >= 3 && !line.wrong));
    let floor = shown().and_then(|line| line.floor).expect("the one that was measured");
    assert!(floor.abs() < 0.1, "{floor}");

    // The last one with the other hand.
    hold_over(&bench, LEFT, -0.5, 0.0);
    draw(&bench, RIGHT, &[(1.6, -1.2), (1.6, 1.38)]);
    wait_until("it closes by itself", || shown().is_some_and(|line| line.points.first() == line.points.last()));
    assert_eq!(bench.test().room(), RoomSetup::default(), "it isn't saved yet");
    bench.click("setup-next");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().chaperone.len() >= 3);
    let room = bench.test().room();
    assert_eq!(room.floor_height, Some(floor), "saved along with the walls");
    assert!(near(room.play_area_size.x, 3.2, 0.15) && near(room.play_area_size.y, 2.6, 0.15), "its front is where the user looked: {room:?}");
    assert!(near(room.play_area_center.x, 0.0, 0.1) && near(room.play_area_center.z, 0.1, 0.1) && room.play_area_fits(), "{room:?}");
    wait_until("the line is gone", || shown().is_none());
    bench.click("setup-next");

    // Another one is begun and given up: nothing changes.
    bench.click("new-edge");
    draw(&bench, RIGHT, &[(0.5, 1.0), (1.2, 1.0)]);
    wait_until("the line is on the floor", || shown().is_some());
    bench.click("setup-cancel");
    wait_until("the line is gone", || shown().is_none());
    assert_eq!(bench.test().room(), room);
}

#[test]
fn a_line_that_crosses_itself_is_red_until_it_is_taken_back() {
    let bench = at_the_edge(Vec3::new(0.0, 1.7, 0.0));
    let room = bench.test().room();
    let shown = || bench.test().compositor.boundary().drawing;
    draw(&bench, RIGHT, &[(1.4, 0.6), (-1.0, 0.6), (-1.0, 2.0)]);
    draw(&bench, RIGHT, &[(-1.0, 2.0), (0.3, 2.0), (0.3, 0.1), (0.3, -0.6)]);
    wait_until("it is red", || shown().is_some_and(|line| line.wrong));
    bench.click("setup-undo");
    wait_until("it is good again", || shown().is_some_and(|line| !line.wrong));
    // Leaving the page interrupts it; coming back goes on with it.
    let points = shown().unwrap().points;
    bench.click("library");
    wait_until("the line is gone", || shown().is_none());
    assert_eq!(bench.test().room(), room);
    bench.click("room");
    wait_until("the line is back", || shown().is_some_and(|line| line.points == points));
    bench.click("setup-cancel");
    wait_until("the line is gone", || shown().is_none());
    wait_until("the room is as it was", || has(&bench, "set-up"));
    assert_eq!(bench.test().room(), room);
}

#[test]
fn a_line_around_too_little_is_drawn_anew_or_becomes_stationary() {
    let bench = at_the_edge(Vec3::new(0.2, 1.7, 0.1));
    let shown = || bench.test().compositor.boundary().drawing;
    let small = [(0.4, 1.4), (1.4, 1.4), (1.4, 1.9), (0.4, 1.9), (0.4, 1.42)];
    draw(&bench, RIGHT, &small);
    wait_until("it can't be used", || shown().is_some_and(|line| line.wrong) && has(&bench, "use-spot"));
    // Pulling the trigger again begins a new one.
    draw(&bench, RIGHT, &[(1.4, 1.4), (-1.0, 1.4)]);
    wait_until("only the new one is there", || shown().is_some_and(|line| !line.wrong && line.points[0][0] > 1.2));
    assert!(!has(&bench, "use-spot"));
    bench.click("setup-clear");
    draw(&bench, RIGHT, &small);
    wait_until("it can't be used", || has(&bench, "use-spot"));
    bench.click("use-spot");
    bench.click("setup-next");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().stationary_radius().is_some());
    let room = bench.test().room();
    assert!(near(room.play_area_center.x, 0.2, 0.01) && room.floor_height == Some(0.0), "{room:?}");
    wait_until("the line is gone", || shown().is_none());
}

#[test]
fn corners_are_marked_by_pointing_at_the_floor() {
    let bench = at_the_edge(Vec3::new(0.0, 1.7, 0.0));
    bench.click("setup-method:1");
    let mark = |x: f32, z: f32| {
        hold_over(&bench, RIGHT, x, z);
        bench.frames(30);
        bench.trigger(RIGHT, 1.0);
        bench.frames(10);
        bench.trigger(RIGHT, 0.0);
        bench.frames(10);
    };
    mark(-1.5, 0.9);
    mark(1.5, 0.9);
    let shown = || bench.test().compositor.boundary().drawing;
    wait_until("the front is on the floor", || shown().is_some_and(|line| line.points.len() >= 2));
    mark(1.5, 2.9);
    wait_until("the rectangle is complete", || shown().is_some_and(|line| line.points.len() == 5));
    bench.click("setup-next");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().has_play_area() && near(bench.test().room().play_area_size.x, 3.0, 0.05));
    let room = bench.test().room();
    assert!(near(room.play_area_size.y, 2.0, 0.05) && near(room.play_area_center.z, 1.9, 0.05), "{room:?}");
}

#[test]
fn a_trigger_beside_the_panel_fixes_an_area_around_the_user() {
    let wear = |bench: &Bench, x: f32| bench.test().set_pose(HEADSET, Pose { position: Vec3::new(x, 1.7, 0.1), ..Pose::identity_valid() });
    let bench = at_the_edge(Vec3::new(0.3, 1.7, 0.1));
    bench.click("setup-method:2");
    bench.frames(20);
    assert!(!has(&bench, "setup-free"), "a click on a button fixes nothing");
    let pull = || {
        hold_over(&bench, RIGHT, 1.5, 1.5);
        bench.frames(30);
        bench.trigger(RIGHT, 1.0);
        bench.trigger(RIGHT, 0.0);
    };
    pull();
    wait_until("it is fixed", || has(&bench, "setup-free"));
    pull();
    wait_until("it follows again", || !has(&bench, "setup-free"));
    pull();
    wait_until("it is fixed", || has(&bench, "setup-free"));
    wear(&bench, 0.9);
    bench.frames(20);
    bench.click("setup-next");
    bench.click("setup-next");
    wait_until("it is saved", || bench.test().room().chaperone.len() >= 3 || bench.test().room().play_area_center != Vec3::ZERO);
    let room = bench.test().room();
    assert!(near(room.play_area_center.x, 0.3, 0.01), "where it was fixed: {room:?}");
}

#[test]
fn a_controller_on_a_desk_is_asked_about() {
    let room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    let bench = Bench::with(TestOptions { room: room.clone(), ..TestOptions::default() });
    bench.test().set_pose(HEADSET, Pose { position: Vec3::new(0.0, 1.6, 0.0), ..Pose::identity_valid() });
    bench.open();
    bench.click("room");
    let on = |height: f32| bench.test().set_pose(LEFT, Pose { position: Vec3::new(0.3, height, 0.2), orientation: Quat::IDENTITY, ..Pose::identity_valid() });
    let asks = || bench.seen().marks.iter().any(|(_, m)| m.places.contains_key("use-floor"));
    bench.click("floor");
    bench.frames(10);
    on(0.75);
    wait_until("it asks", asks);
    assert_eq!(bench.test().room(), room, "nothing has changed yet");
    bench.click("again-floor");
    wait_until("it measures again", || !asks());
    // Taken up and put on the same desk again.
    on(1.1);
    bench.frames(10);
    on(0.74);
    wait_until("it asks again", asks);
    bench.click("use-floor");
    wait_until("the user knows better", || near(bench.test().room().floor_height.unwrap(), 0.74, 0.01));
}

#[test]
fn centering_outside_the_boundary_is_refused() {
    let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    room.chaperone = [(-1.5, -1.0), (1.5, -1.0), (1.5, 1.0), (-1.5, 1.0)].map(Vec2::from).to_vec();
    assert!(room.fit_play_area());
    let bench = Bench::with(TestOptions { room: room.clone(), ..TestOptions::default() });
    bench.test().set_pose(HEADSET, Pose { position: Vec3::new(1.9, 1.7, 0.0), ..Pose::identity_valid() });
    bench.open();
    bench.click("room");
    bench.click("center");
    wait_until("the user is told", || bench.seen().problem.is_some_and(|p| p.contains("Step inside")));
    assert_eq!(bench.test().room(), room);
}

#[test]
fn center_front_and_fit_keep_the_boundary() {
    let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    room.chaperone = [(-1.5, -1.0), (1.5, -1.0), (1.5, 1.0), (-1.5, 1.0)].map(Vec2::from).to_vec();
    assert!(room.fit_play_area());
    let bench = Bench::with(TestOptions { room: room.clone(), ..TestOptions::default() });
    let turned = Quat::from_rotation_y(0.4);
    bench.test().set_pose(HEADSET, Pose { position: Vec3::new(0.6, 1.7, 0.0), orientation: turned, ..Pose::identity_valid() });
    bench.open();
    bench.click("room");
    bench.click("front");
    wait_until("the front is turned", || near(bench.test().room().play_area_yaw, 0.4, 0.01));
    let front = bench.test().room();
    assert!(near(front.play_area_center.x, 0.0, 0.001) && front.play_area_fits(), "the middle stays: {front:?}");
    bench.click("center");
    wait_until("the middle has moved", || near(bench.test().room().play_area_center.x, 0.6, 0.01));
    assert!(bench.test().room().play_area_fits());
    bench.click("fit-room");
    wait_until("it is the largest one again", || near(bench.test().room().play_area_size.x, 3.0, 0.01));
    let fitted = bench.test().room();
    assert!(near(fitted.play_area_center.x, 0.0, 0.01) && near(fitted.play_area_yaw, 0.0, 0.01), "{fitted:?}");
    assert_eq!((fitted.chaperone, fitted.floor_height), (room.chaperone, room.floor_height));
}
