//! Tests of the General page: its controls change what they say.

use egui::{pos2, vec2};
use openvrx_brand::color::Mode;
use openvrx_config::{BaseStationPower, MotionSmoothing, RuntimeConfig};
use openvrx_core::device::DisplayMode;
use openvrx_core::pose::TrackingResult;
use openvrx_ipc::status::CompositorStatus;

use super::*;
use crate::app::Page;
use crate::backend::Conn;
use crate::pages::find::tests::{place_of, Shown};
use crate::platform;
use crate::prefs::{Follow, Prefs};

/// The Settings window with the General page, wide enough for two columns.
fn shown(name: &str) -> Shown {
    let mut shown = Shown::new(name);
    shown.size = vec2(1300.0, 1000.0);
    shown.model.devices[0].display_modes = [90, 120, 144].map(|hz| DisplayMode::new(1440, 1600, hz)).to_vec();
    (0..5).for_each(|_| _ = shown.frame(Vec::new(), |_, _| {}));
    shown
}

/// Where a text stands on the page, which has it only once.
fn place(shown: &mut Shown, text: &str) -> egui::Rect {
    let output = shown.frame(Vec::new(), |_, _| {});
    let places: Vec<_> = place_of(&output, text).into_iter().filter(|place| place.left() > 230.0).collect();
    assert_eq!(places.len(), 1, "{text} on the page");
    places[0]
}

fn click(shown: &mut Shown, text: &str) {
    let at = place(shown, text).center();
    shown.click(at);
}

/// Click one of the choices on the line with this title.
fn choose(shown: &mut Shown, title: &str, choice: &str) {
    let line = place(shown, title);
    let output = shown.frame(Vec::new(), |_, _| {});
    // The control is beside the middle of the title and its explanation, which
    // may have two lines.  The next line of the page is farther away.
    let off = |at: &egui::Rect| (at.center().y - line.center().y).abs();
    let on_it = |at: &egui::Rect| (line.right()..line.left() + 500.0).contains(&at.left()) && off(at) < 24.0;
    let at = place_of(&output, choice).into_iter().filter(on_it).min_by(|a, b| off(a).total_cmp(&off(b)));
    shown.click(at.unwrap_or_else(|| panic!("{choice} beside {title}")).center());
}

/// Click the right end of the slider on the line with this title.
fn most(shown: &mut Shown, title: &str) {
    let line = place(shown, title);
    let column = if line.left() < 700.0 { 730.0 } else { 1250.0 };
    shown.click(pos2(column - 8.0, line.center().y));
}

/// The configuration that is about to be sent to the runtime.
fn config(shown: &Shown) -> RuntimeConfig {
    assert!(shown.state.config.pending(), "nothing is to be saved");
    shown.state.config.current(&shown.model).unwrap()
}

#[test]
fn the_picture_is_set_on_it() {
    let mut shown = shown("general-picture");
    place(&mut shown, "1440 × 1600 pixels per eye");
    click(&mut shown, "120 Hz");
    assert_eq!(config(&shown).compositor.forced_refresh_hz, 120);
    most(&mut shown, "Render resolution");
    let scale = config(&shown).compositor.render_scale;
    assert!(scale > 1.9, "{scale}");
    place(&mut shown, &format!("{:.0} × {:.0} pixels per eye", (1440.0 * scale).round(), (1600.0 * scale).round()));
    for smoothing in [MotionSmoothing::HalfRate, MotionSmoothing::WhenLate, MotionSmoothing::Off] {
        choose(&mut shown, "Motion smoothing", smoothing.name());
        assert_eq!(config(&shown).compositor.smoothing(), smoothing);
    }
}

/// The driver of a headset may not change its rate, or not at once.
#[test]
fn the_rate_the_headset_runs_at_is_said_when_it_isnt_the_chosen_one() {
    let mut shown = shown("general-rate");
    let says = |shown: &mut Shown, refresh_hz, presenting, seconds: f64| {
        shown.model.live.compositor = Some(CompositorStatus { refresh_hz, presenting, ..CompositorStatus::default() });
        let output = (0..(seconds * 10.0) as usize).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
        !place_of(&output, "It runs at 90 Hz now.").is_empty()
    };
    assert!(!says(&mut shown, 89.6, true, 5.0), "that is its own");
    click(&mut shown, "120 Hz");
    assert!(!says(&mut shown, 89.6, true, 2.0), "a change takes a moment");
    assert!(says(&mut shown, 89.6, true, 2.0));
    click(&mut shown, "144 Hz");
    assert!(!says(&mut shown, 89.6, true, 2.0), "another change");
    assert!(says(&mut shown, 89.6, true, 2.0));
    assert!(!says(&mut shown, 143.9, true, 0.1), "it is there");
    assert!(!says(&mut shown, 89.6, true, 2.0) && says(&mut shown, 89.6, true, 2.0));
    assert!(!says(&mut shown, 89.6, false, 5.0), "it shows nothing");
    assert!(!says(&mut shown, 0.0, true, 5.0), "nobody knows");
}

#[test]
fn base_stations_rest_as_before_when_that_is_turned_on_again() {
    let mut shown = shown("general-stations");
    shown.model.config.as_mut().unwrap().power.base_stations = BaseStationPower::Standby;
    for (choice, mode) in [("Off", BaseStationPower::Manual), ("On", BaseStationPower::Standby)] {
        choose(&mut shown, "Turn base stations on and off", choice);
        assert_eq!(config(&shown).power.base_stations, mode);
    }
}

#[test]
fn devices_are_turned_off_as_it_says() {
    let mut shown = shown("general-power");
    for (choice, on) in [("Off", false), ("On", true), ("Off", false)] {
        choose(&mut shown, "Turn base stations on and off", choice);
        assert_eq!(config(&shown).power.base_stations, if on { BaseStationPower::Sleep } else { BaseStationPower::Manual });
        choose(&mut shown, "Turn devices off on exit", choice);
        assert_eq!(config(&shown).power.turn_off_on_exit, on);
        choose(&mut shown, "Turn unused devices off", choice);
        assert_eq!(config(&shown).power.idle_off_minutes > 0.0, on);
    }
}

#[test]
fn the_play_area_is_set_up_and_recentered() {
    let mut shown = shown("general-room");
    let room = shown.model.room.clone().unwrap();
    place(&mut shown, &format!("Room scale · {}", room.shape_text()));
    // It says what the button does, as it doesn't move the play area.
    let at = place(&mut shown, "Recenter").center();
    shown.frame(vec![egui::Event::PointerMoved(at)], |_, _| {});
    let output = (0..10).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
    let help = "Resets the seated position: in seated games, forward is where the headset faces now";
    assert!(!place_of(&output, help).is_empty(), "the mouse rests on it");
    click(&mut shown, "Set up");
    assert!(matches!(shown.actions.last(), Some(AppAction::Open(WindowKind::RoomSetup))));
    click(&mut shown, "Recenter");
    assert!(matches!(shown.actions.last(), Some(AppAction::Send(Command::ResetSeated))));
    // Nobody knows which way the headset faces.
    shown.actions.clear();
    shown.model.devices[0].pose.result = TrackingResult::Uninitialized;
    click(&mut shown, "Recenter");
    assert!(shown.actions.is_empty());
    shown.model.room = Some(Default::default());
    place(&mut shown, "Not set up");
}

#[test]
fn how_openvrx_starts_and_looks_is_saved() {
    let mut shown = shown("general-prefs");
    let before = Prefs::default();
    let saved = |shown: &mut Shown| shown.actions.drain(..).any(|action| matches!(action, AppAction::SavePrefs));
    for (choice, on) in [("Off", false), ("On", true), ("Off", false)] {
        choose(&mut shown, "Start VR when OpenVRX opens", choice);
        assert!(shown.prefs.start_runtime_on_launch == on && saved(&mut shown));
        choose(&mut shown, "Open minimized", choice);
        assert_eq!(shown.prefs.start_minimized, on);
    }
    if platform::AUTOSTART_SUPPORTED {
        // It may be changed elsewhere, which the page sees soon.
        let real = platform::autostart_enabled();
        shown.state.startup.autostart = !real;
        for _ in 0..11 {
            shown.frame(Vec::new(), |_, _| {});
        }
        assert_eq!(shown.state.startup.autostart, real);
        shown.actions.clear();
        choose(&mut shown, "Open at sign-in", if real { "Off" } else { "On" });
        assert!(matches!(shown.actions[..], [AppAction::SetAutostart(on)] if on != real));
    }

    click(&mut shown, "Dark");
    assert_eq!((shown.prefs.look.mode, shown.prefs.auto_mode.follow), (Mode::Dark, Follow::Off));
    assert!(saved(&mut shown));
    if platform::AUTO_MODE_SUPPORTED {
        click(&mut shown, "Automatic");
        assert_ne!(shown.prefs.auto_mode.follow, Follow::Off);
        // Nothing changes for who has it already.
        shown.prefs.auto_mode.follow = Follow::Schedule;
        click(&mut shown, "Automatic");
        assert_eq!(shown.prefs.auto_mode.follow, Follow::Schedule);
        place(&mut shown, "Light from 07:00, dark from 19:00");
    }
    click(&mut shown, "Light");
    assert_eq!((shown.prefs.look.mode, shown.prefs.auto_mode.follow), (Mode::Light, Follow::Off));
    most(&mut shown, "Text size");
    assert!(shown.prefs.text_scale > before.text_scale);
}

#[test]
fn looking_for_updates_is_switched_off_there() {
    if !cfg!(windows) {
        return;
    }
    let mut shown = shown("general-updates");
    for (choice, on) in [("Off", false), ("On", true)] {
        choose(&mut shown, "Check for updates", choice);
        assert_eq!(shown.prefs.check_for_updates, on);
        assert!(shown.actions.drain(..).any(|action| matches!(action, AppAction::SavePrefs)));
    }
}

#[test]
fn a_theme_is_chosen_from_its_list() {
    let mut shown = shown("general-theme");
    click(&mut shown, "Coastal");
    click(&mut shown, "Night tide");
    assert_eq!(shown.prefs.look.mode, Mode::Dark);
    assert!(shown.actions.iter().any(|action| matches!(action, AppAction::SavePrefs)));
    place(&mut shown, "Night tide");
    shown.prefs.look.accent = Some(openvrx_brand::color::Rgb(200, 40, 90));
    place(&mut shown, "Your own");
}

#[test]
fn without_a_runtime_one_line_starts_it_and_the_rest_can_be_used() {
    let mut shown = shown("general-stopped");
    // What it had set stays known.
    (shown.model.conn, shown.view) = (Conn::Down("nobody is there".into()), RuntimeView::Stopped);
    let output = shown.frame(Vec::new(), |_, _| {});
    for title in ["Picture", "Play area", "Power", "Render resolution", "Turn unused devices off"] {
        // The list of pages has a line of the same name.
        assert!(place_of(&output, title).iter().all(|at| at.left() < 208.0), "{title} is still there");
    }
    click(&mut shown, "Start");
    assert!(matches!(shown.actions[..], [AppAction::StartRuntime]));
    choose(&mut shown, "Open minimized", "On");
    assert!(shown.prefs.start_minimized);
    // While it starts there is nothing to click.
    shown.view = RuntimeView::Starting;
    place(&mut shown, "Starting VR…");
    let output = shown.frame(Vec::new(), |_, _| {});
    assert!(place_of(&output, "Start").is_empty());
    // It is there, and its settings are about to come.
    (shown.model.conn, shown.view, shown.model.config) = (Conn::Connected, RuntimeView::Running, None);
    place(&mut shown, "One moment…");
    place(&mut shown, "Text size");
}

/// Its lines are listed under the pages that have the rest of the settings.
#[test]
fn everything_on_it_is_found() {
    let mut shown = shown("general-found");
    for (line, card) in [
        ("Refresh rate", "Picture"),
        ("Render resolution", "Picture"),
        ("Motion smoothing", "Picture"),
        ("Recenter", "Play area"),
        ("Set up", "Play area"),
        ("Open at sign-in", "Starting"),
        ("Start VR when OpenVRX opens", "Starting"),
        ("Open minimized", "Starting"),
        ("Turn base stations on and off", "Power"),
        ("Turn devices off on exit", "Power"),
        ("Turn unused devices off", "Power"),
        ("Light or dark", "Appearance"),
        ("Theme", "Appearance"),
        ("Text size", "Appearance"),
        ("Check for updates", "Updates"),
    ] {
        let missing = line == "Open at sign-in" && !platform::AUTOSTART_SUPPORTED || line == "Check for updates" && !cfg!(windows);
        if !missing {
            place(&mut shown, line);
        }
        let hits = crate::pages::find::found(line);
        assert!(hits.iter().any(|hit| hit.page == Page::General && hit.title() == card), "{line} doesn't lead to {card}");
    }
}
