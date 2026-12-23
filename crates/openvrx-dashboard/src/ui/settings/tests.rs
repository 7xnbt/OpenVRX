//! The settings, clicked: egui alone draws the main panel, without a
//! graphics card, and what the clicks ask for is applied to a configuration.

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, ViewportId};
use openvrx_brand::look::Appearance;
use openvrx_config::boundary::BoundaryPreset;
use openvrx_config::{BoundaryConfig, BoundaryStyle};
use openvrx_ipc::protocol::{NativeDriverSummary, ProviderSummary, RuntimeInfo};

use super::*;
use crate::state::{Endpoint, Sound};

/// The main panel in an egui of its own.
struct Panel {
    ctx: egui::Context,
    time: f64,
}

impl Panel {
    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::ui::prepare(&ctx, &Appearance::default(), true);
        Self { ctx, time: 1.0 }
    }

    /// Draw it once; returns what was asked for.
    fn frame(&mut self, state: &State, events: Vec<Event>) -> Vec<Action> {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_max(Pos2::ZERO, PANEL.to_pos2())),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut act = Vec::new();
        let _ = self.ctx.run(input, |ctx| crate::ui::panel(ctx, state, &mut act));
        act
    }

    /// Where something is, after scrolling down to it if it isn't in view.
    fn find(&mut self, state: &State, name: &str) -> Pos2 {
        for _ in 0..40 {
            for _ in 0..4 {
                self.frame(state, Vec::new());
            }
            if let Some(place) = crate::ui::marks(&self.ctx, ViewportId::ROOT).places.get(name) {
                // Wholly in view, or as far down as it goes.
                if place.height() >= 30.0 || place.bottom() < PANEL.y - 10.0 {
                    return place.center();
                }
            }
            let over = pos2(PANEL.x - 200.0, PANEL.y / 2.0);
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -120.0), modifiers: Modifiers::NONE };
            self.frame(state, vec![Event::PointerMoved(over), wheel]);
        }
        panic!("there is no {name}");
    }

    /// Click something by name; returns what that asked for.
    fn click(&mut self, state: &State, name: &str) -> Vec<Action> {
        let at = self.find(state, name);
        let mut act = self.frame(state, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let event = Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            act.extend(self.frame(state, vec![event]));
        }
        act.extend(self.frame(state, vec![Event::PointerGone]));
        act
    }
}

/// A state with the settings at a section.
fn at(section: Section) -> State {
    State { page: Page::Settings(section), ..State::default() }
}

/// The configuration after the changes that were asked for, which must be
/// some, and still valid.
fn changed(state: &State, actions: Vec<Action>) -> RuntimeConfig {
    let mut config = state.config.clone();
    let mut edits = 0;
    for action in actions {
        if let Action::Configure(edit) = action {
            edit.apply(&mut config);
            edits += 1;
        }
    }
    assert!(edits > 0, "nothing was changed");
    config.validate().expect("the runtime takes it");
    config
}

#[test]
fn the_stock_surroundings_are_one_of_the_choices() {
    assert_eq!(PLACES[0].1, colors_of(&EnvironmentConfig::default()));
    assert_eq!(WALLS[0], BoundaryConfig::default().color.0);
    assert_eq!(Some(WALLS[0]), WALLS.iter().copied().find(|c| *c == openvrx_config::DeviceModelsConfig::default().tint.0));
    assert!(WALLS.contains(&openvrx_config::boundary::OutsideWarning::default().color.0));
}

#[test]
fn colors_are_offered_only_where_they_can_be_seen() {
    let backgrounds = ["aurorasky.png", "beach.png"].map(|name| Background {
        name: name.into(),
        title: name.into(),
        picture: name.into(),
        thumbnail: None,
    });
    let stock = EnvironmentConfig::default();
    assert_eq!((colors_seen(&stock, &backgrounds), colors_seen(&stock, &[])), (0, 3));
    let own = EnvironmentConfig { panorama: Some("hall.jpg".into()), ..stock.clone() };
    assert_eq!(colors_seen(&own, &[]), 0);
    assert_eq!(colors_seen(&EnvironmentConfig { enabled: false, ..own }, &backgrounds), 1);

    // The same on the panel; without a name there is no background.
    let mut panel = Panel::new();
    let mut state = at(Section::Surroundings);
    state.config.environment.steamvr_background = String::new();
    let config = changed(&state, panel.click(&state, "grid"));
    assert!(!config.environment.floor_grid);
    let config = changed(&state, panel.click(&state, "time:1"));
    assert_eq!(colors_of(&config.environment), PLACES[1].1);
    state.config.environment.enabled = false;
    let actions = panel.frame(&state, Vec::new());
    assert!(actions.is_empty());
    let places = crate::ui::marks(&panel.ctx, ViewportId::ROOT).places;
    assert!(!places.contains_key("grid") && !places.contains_key("background:0"));
}

#[test]
fn every_section_can_be_reached_with_room_to_hit() {
    let mut panel = Panel::new();
    let state = State { advanced: true, ..at(Section::Video) };
    for index in 0..Section::ALL.len() {
        let name = format!("section:{index}");
        let at = panel.find(&state, &name);
        let place = crate::ui::marks(&panel.ctx, ViewportId::ROOT).places[&name];
        assert!(place.height() >= 36.0, "{name} is {} high at {at:?}", place.height());
    }
    let actions = panel.click(&state, "section:8");
    assert!(actions.iter().any(|a| matches!(a, Action::Show(Page::Settings(Section::SteamVr)))));
}

#[test]
fn power_and_the_models_of_devices_change() {
    let mut panel = Panel::new();
    let state = at(Section::Devices);
    let config = changed(&state, panel.click(&state, "power-locked"));
    assert!(config.power.pause_when_locked);
    let config = changed(&state, panel.click(&state, "power-exit:2"));
    assert_eq!(config.power.exit_after_minutes, 15.0);
    let config = changed(&state, panel.click(&state, "power-idle-on"));
    assert!(config.power.idle_off_minutes > 0.0, "switched on, with a time");
    let config = changed(&state, panel.click(&state, "stick-deadzone+"));
    assert_eq!(config.controllers.stick_deadzone, 0.01);
    let config = changed(&state, panel.click(&state, "models-trackers"));
    assert!(!config.device_models.trackers);
    let config = changed(&state, panel.click(&state, "models-strength+"));
    assert_eq!(config.device_models.tint_strength, 0.05);
}

#[test]
fn the_picture_goes_elsewhere_only_when_asked_twice() {
    let mut panel = Panel::new();
    let state = at(Section::Video);
    let first = panel.click(&state, "output:3");
    assert!(first.iter().all(|a| !matches!(a, Action::Configure(_))), "not at once");
    let config = changed(&state, panel.click(&state, "output-sure"));
    assert_eq!(config.output, OutputChoice::Nothing);
    let config = changed(&state, panel.click(&state, "fade-on-hang"));
    assert!(!config.compositor.fade_on_hang);
}

#[test]
fn sound_devices_are_chosen_by_windows_names() {
    let mut panel = Panel::new();
    let mut state = at(Section::Sound);
    state.sound = Sound {
        output: Some(Endpoint { name: "Speakers".into(), level: 0.5, muted: false }),
        outputs: vec!["Headset Earphones".into(), "Speakers".into()],
        inputs: vec!["Headset Microphone".into()],
        ..Sound::default()
    };
    let config = changed(&state, panel.click(&state, "audio-output:0"));
    assert_eq!(config.audio.output_device, "Output:Headset Earphones");
    let config = changed(&state, panel.click(&state, "audio-input:0"));
    assert_eq!(config.audio.input_device, "Input:Headset Microphone");
    // A device that is gone stays chosen, and Automatic is one click away.
    state.config.audio.output_device = "Output:Gone".into();
    let config = changed(&state, panel.click(&state, "audio-output:none"));
    assert_eq!(config.audio.output_device, "");
}

#[test]
fn tracking_is_there_only_with_the_advanced_settings() {
    let mut panel = Panel::new();
    let hidden = at(Section::Video);
    panel.frame(&hidden, Vec::new());
    let places = &crate::ui::marks(&panel.ctx, ViewportId::ROOT).places;
    assert!(!places.contains_key("section:7"), "the tracking section is listed");
    assert!(places.contains_key("section:8"), "the section after it is gone too");
    // Asked for anyway, another section is shown.
    panel.frame(&at(Section::Tracking), Vec::new());
    assert!(!crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("tracking-drivers"));
    let shown = State { advanced: true, ..at(Section::Video) };
    panel.frame(&shown, Vec::new());
    assert!(crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("section:7"));
}

#[test]
fn camera_and_tracking_change() {
    let mut panel = Panel::new();
    let state = at(Section::Camera);
    let config = changed(&state, panel.click(&state, "camera-rate:2"));
    assert_eq!(config.camera.frame_rate, 30);
    let config = changed(&state, panel.click(&state, "camera-eyes:1"));
    assert_eq!(config.camera.eyes, CameraEyes::Left);
    let state = State { advanced: true, ..at(Section::Tracking) };
    let config = changed(&state, panel.click(&state, "tracking-drivers"));
    assert!(config.tracking.driver_devices);
    // The filters' own settings are there once they are on.
    let state = State { config, ..state };
    let config = changed(&state, panel.click(&state, "tracking-prediction+"));
    assert!(config.tracking.driver_lookahead_secs > 0.0);
    let config = changed(&state, panel.click(&state, "tracking-measurement+"));
    assert!(config.tracking.measurement_variance > state.config.tracking.measurement_variance);
}

#[test]
fn the_dashboard_is_customized_and_reset() {
    use openvrx_config::{Covers, OpensOn, RailButton, RailSide, TileSize};
    let mut state = at(Section::Customize);
    assert!(Panel::new().click(&state, "layout-reset").is_empty(), "there is nothing to reset");
    for name in ["rail-side:1", "rail:room", "rail:status-up", "bar-monitors", "clock", "bar-sound", "tiles:2", "covers:1", "shelf", "opens-on:2"] {
        // A new panel begins at the top.
        state.config = changed(&state, Panel::new().click(&state, name));
    }
    let layout = &state.config.dashboard.layout;
    assert_eq!((layout.rail_side, layout.tiles, layout.covers, layout.opens_on), (RailSide::Right, TileSize::Large, Covers::Upright, OpensOn::Desktop));
    assert_eq!((layout.monitors, layout.sound, layout.shelf, layout.game, state.config.dashboard.clock), (false, false, false, true, false));
    use RailButton::{Devices, Library, Settings, Status, Surroundings};
    assert_eq!(layout.rail, [Library, Devices, Status, Surroundings, Settings]);
    // Those nobody can do without have no switch, and the ends don't move.
    let mut panel = Panel::new();
    panel.find(&state, "rail:library-down");
    assert!(!crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("rail:library"));
    assert!(panel.click(&state, "rail:library-up").is_empty());
    let config = changed(&state, panel.click(&state, "rail:room"));
    assert_eq!(config.dashboard.layout.rail, [Library, RailButton::Room, Devices, Status, Surroundings, Settings]);
    state.config.dashboard.distance = 2.0;
    let config = changed(&state, panel.click(&state, "layout-reset"));
    assert!(!config.dashboard.is_customized() && config.dashboard.distance == 2.0);
}

#[test]
fn the_dashboard_s_colors_are_chosen() {
    let mut panel = Panel::new();
    let state = at(Section::Dashboard);
    for (index, colors) in DashboardColors::ALL.into_iter().enumerate().skip(1) {
        assert_eq!(changed(&state, panel.click(&state, &format!("colors:{index}"))).dashboard.colors, colors);
    }
}

#[test]
fn whether_games_are_closed_can_be_changed() {
    let state = at(Section::Dashboard);
    assert!(state.config.games.close_running);
    assert!(!changed(&state, Panel::new().click(&state, "close-running")).games.close_running);
}

#[test]
fn a_game_that_waits_says_what_for_and_can_be_taken_back() {
    use openvrx_ipc::switching::{ClosingStep, WaitingStart};
    let mut state = State { page: crate::state::Page::Library, ..State::default() };
    crate::sample::starting(&mut state);
    if state.starting.is_none() {
        state.applications = Some(crate::sample::applications());
        crate::sample::starting(&mut state);
    }
    let key = state.starting.as_ref().unwrap().key.clone();
    assert_eq!(state.waits_for(), None);
    let step = ClosingStep::Asked;
    state.waiting = Some(WaitingStart { key: "another".into(), name: "Another".into(), closing: "The old one".into(), step });
    assert_eq!(state.waits_for(), None, "that is not the one the user looks at");
    state.waiting.as_mut().unwrap().key.clone_from(&key);
    assert_eq!(state.waits_for().unwrap(), "Waiting for The old one to close");
    let asked = Panel::new().click(&state, "cancel-launch");
    assert!(matches!(asked.as_slice(), [Action::CancelLaunch(taken)] if *taken == key), "{asked:?}");
}

#[test]
fn drivers_and_the_boundary_change() {
    let mut panel = Panel::new();
    let mut state = at(Section::SteamVr);
    let driver = NativeDriverSummary { name: "lighthouse".into(), selected: true, ..NativeDriverSummary::default() };
    let provider = ProviderSummary { id: "native".into(), ..ProviderSummary::default() };
    state.runtime = Some(RuntimeInfo { native_drivers: vec![driver], providers: vec![provider], ..RuntimeInfo::default() });
    let config = changed(&state, panel.click(&state, "driver:lighthouse:1"));
    assert_eq!(config.drivers.disabled, ["lighthouse"]);
    let config = changed(&state, panel.click(&state, "drivers-several:2"));
    assert_eq!(config.drivers.several, Some(true));
    let config = changed(&state, panel.click(&state, "compat-warn"));
    assert!(!config.compat.warn_about_steamvr);
    let config = changed(&state, panel.click(&state, "compat-keep"));
    assert!(!config.compat.keep_steamvr_from_starting);
    let state = at(Section::Boundary);
    let config = changed(&state, panel.click(&state, "reach+"));
    assert!(config.boundary.reach > state.config.boundary.reach);
    let config = changed(&state, panel.click(&state, "floor-color-own"));
    assert_eq!(config.boundary.floor_color, Some(config.boundary.color));
}

/// What can be changed at the boundary now, by name.
fn boundary_rows(state: &State) -> std::collections::BTreeSet<String> {
    let mut panel = Panel::new();
    let mut names = std::collections::BTreeSet::new();
    for _ in 0..30 {
        for _ in 0..4 {
            panel.frame(state, Vec::new());
        }
        names.extend(crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.keys().cloned());
        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE };
        panel.frame(state, vec![Event::PointerMoved(pos2(PANEL.x - 200.0, PANEL.y / 2.0)), wheel]);
    }
    names
}

#[test]
fn the_look_of_the_boundary_is_chosen_and_reset() {
    let mut panel = Panel::new();
    let mut state = at(Section::Boundary);
    state.config.boundary.fade_distance = 1.1;
    let config = changed(&state, panel.click(&state, "look:4"));
    assert_eq!(BoundaryPreset::of(&config.boundary), Some(BoundaryPreset::HighVisibility));
    assert_eq!(config.boundary.fade_distance, 1.1, "distances stay");
    for (index, style) in BoundaryStyle::ALL.into_iter().enumerate().skip(1) {
        assert_eq!(changed(&state, panel.click(&state, &format!("style:{index}"))).boundary.style, style);
    }
    assert!(panel.click(&state, "style:0").is_empty(), "it is that already");
    let stock = &state.config.boundary;
    type Value = fn(&BoundaryConfig) -> f32;
    let changes: [(&str, Value); 4] = [
        ("top-fade+", |b| b.top_fade),
        ("floor-glow+", |b| b.floor_glow),
        ("outside-fill+", |b| b.outside_fill),
        ("warn-near+", |b| b.warning_distance),
    ];
    for (name, value) in changes {
        let mut panel = Panel::new();
        assert!(value(&changed(&state, panel.click(&state, name)).boundary) > value(stock), "{name}");
    }
    let config = changed(&state, Panel::new().click(&state, "boundary-reset"));
    assert_eq!(config.boundary, BoundaryConfig::default());
}

#[test]
fn sizes_and_opacities_of_the_boundary_are_what_is_drawn() {
    let stock = BoundaryConfig { floor_opacity: Some(0.0), opacity: 0.0, warning_distance: 0.9, ..BoundaryConfig::default() };
    let mut state = at(Section::Boundary);
    for (style, size) in [(BoundaryStyle::Squares, 0.055), (BoundaryStyle::Dots, 0.031), (BoundaryStyle::Grid, 0.011)] {
        state.config.boundary = BoundaryConfig { style, ..stock.clone() };
        let config = changed(&state, Panel::new().click(&state, "line-width+"));
        assert!((config.boundary.part_size() - size).abs() < 1e-5, "{style:?}: {}", config.boundary.part_size());
    }
    // An older file says that nothing is to be seen: it is drawn with 10 %,
    // and goes on from there.
    let config = changed(&state, Panel::new().click(&state, "wall-opacity+"));
    assert!((config.boundary.opacity - 0.15).abs() < 1e-5);
    let config = changed(&state, Panel::new().click(&state, "floor-opacity+"));
    assert!((config.boundary.floor_opacity.unwrap() - 0.15).abs() < 1e-5);
    assert!(Panel::new().click(&state, "floor-opacity-").is_empty(), "no lower");
    // It appears at 70 cm, and warns no earlier.
    assert!(Panel::new().click(&state, "warn-near+").is_empty());
    let config = changed(&state, Panel::new().click(&state, "warn-near-"));
    assert!((config.boundary.warning_distance - 0.65).abs() < 1e-5);
}

/// Everything the panel writes while something is in view.
fn texts(state: &State, name: &str) -> Vec<String> {
    fn write_down(shape: &egui::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| write_down(shape, texts)),
            _ => {}
        }
    }
    let mut panel = Panel::new();
    let screen_rect = Some(Rect::from_min_max(Pos2::ZERO, PANEL.to_pos2()));
    panel.find(state, name);
    let input = egui::RawInput { screen_rect, time: Some(panel.time + 1.0), ..Default::default() };
    let output = panel.ctx.run(input, |ctx| crate::ui::panel(ctx, state, &mut Vec::new()));
    let mut texts = Vec::new();
    output.shapes.iter().for_each(|clipped| write_down(&clipped.shape, &mut texts));
    texts
}

#[test]
fn a_boundary_that_nothing_brings_up_is_explained_and_can_be_brought_back() {
    let nobody = BoundaryConfig { headset: false, controllers: false, ..BoundaryConfig::default() };
    let why = nobody.stays_away().expect("a reason");
    let mut setup = openvrx_room_setup::RoomSetup::default();
    setup.make_stationary(glam::Vec3::ZERO, 0.0, 1.0, 0.0, openvrx_room_setup::CalibrationQuality::Good);
    let mut state = State::default();
    state.room.setup = Some(setup);
    for (page, row) in [(Page::Settings(Section::Boundary), "boundary.enabled"), (Page::Settings(Section::Boundary), "hands"), (Page::Room, "boundary")] {
        (state.page, state.config.boundary) = (page, BoundaryConfig::default());
        assert!(!texts(&state, row).iter().any(|text| text == why), "{row}: it does appear");
        state.config.boundary = nobody.clone();
        assert!(texts(&state, row).iter().any(|text| text == why), "{row}: {:?}", texts(&state, row));
    }
    // The switch on the room's page, off and on again.
    state.config = changed(&state, Panel::new().click(&state, "boundary"));
    assert!(!state.config.boundary.enabled);
    state.config = changed(&state, Panel::new().click(&state, "boundary"));
    assert!(state.config.boundary.appears());
}

#[test]
fn without_walls_color_and_opacity_are_the_line_s() {
    let mut state = at(Section::Boundary);
    let line = BoundaryConfig { floor_color: Some(HexColor(WALLS[1])), floor_opacity: Some(0.5), ..BoundaryConfig::default() };
    state.config.boundary = BoundaryConfig { style: BoundaryStyle::Floor, ..line };
    let rows = boundary_rows(&state);
    for name in ["floor-color-own", "floor-opacity-own", "floor-opacity+"] {
        assert!(!rows.contains(name), "{name}");
    }
    let config = changed(&state, Panel::new().click(&state, "wall-opacity+"));
    assert!((config.boundary.floor_line_opacity() - 0.55).abs() < 1e-5);
    let config = changed(&state, Panel::new().click(&state, "wall-color:2"));
    assert_eq!(config.boundary.floor_line_color(), HexColor(WALLS[2]));
}

#[test]
fn a_moving_pattern_goes_where_its_text_says() {
    use super::boundary::movement_words;
    assert!(movement_words(BoundaryStyle::Lines, false).contains("upwards"));
    assert!(movement_words(BoundaryStyle::Hexagons, false).contains("along the walls"));
    assert!(movement_words(BoundaryStyle::Lines, true).contains("Still"));
}

#[test]
fn the_boundary_offers_only_what_its_style_has() {
    let mut state = at(Section::Boundary);
    let has = |state: &State, name: &str| boundary_rows(state).iter().any(|row| row == name || row.strip_prefix(name) == Some("+"));
    assert!(has(&state, "top-fade") && has(&state, "grid-size") && !has(&state, "fill") && !has(&state, "pattern-speed"));
    state.advanced = true;
    let rare = ["fill", "top-line", "softness", "pattern-speed"];
    assert!(rare.iter().all(|name| has(&state, name)), "{:?}", boundary_rows(&state));
    state.config.boundary.style = BoundaryStyle::Floor;
    for name in ["top-fade", "grid-size", "line-width", "fill", "top-line", "pattern-speed"] {
        assert!(!has(&state, name), "{name}");
    }
    assert!(has(&state, "floor-glow") && has(&state, "outside-fill"));
    state.config.boundary.style = BoundaryStyle::Grid;
    state.config.boundary.to_ceiling = true;
    assert!(!has(&state, "top-fade") && !has(&state, "top-line"));
}

#[test]
fn the_fastest_refresh_rates_can_be_chosen() {
    let mut state = at(Section::Video);
    state.refresh_rates = vec![50, 60, 72, 75, 80, 90, 120, 144];
    state.config = changed(&state, Panel::new().click(&state, "refresh:6"));
    assert_eq!(state.config.compositor.forced_refresh_hz, 144);
    state.config = changed(&state, Panel::new().click(&state, "refresh:1"));
    assert_eq!(state.config.compositor.forced_refresh_hz, 72);
    state.config = changed(&state, Panel::new().click(&state, "refresh:0"));
    assert_eq!(state.config.compositor.forced_refresh_hz, 0);
}

#[test]
fn a_chosen_refresh_rate_is_always_among_the_choices() {
    let all = [50, 60, 72, 75, 80, 90, 120, 144];
    assert_eq!(offered_rates(&all, 0), [72, 75, 80, 90, 120, 144]);
    assert_eq!(offered_rates(&all, 90), [72, 75, 80, 90, 120, 144]);
    assert_eq!(offered_rates(&all, 60), [60, 75, 80, 90, 120, 144], "a slow one");
    assert_eq!(offered_rates(&[80, 90], 120), [80, 90, 120], "one this headset doesn't have");
    assert!(offered_rates(&[], 90).is_empty());
}

#[test]
fn controllers_are_turned_off_only_where_their_drivers_can() {
    let mut panel = Panel::new();
    let mut state = State { devices: crate::sample::devices(), ..at(Section::Devices) };
    let asked = |actions: Vec<Action>| actions.into_iter().filter_map(|a| if let Action::TurnOff(id) = a { Some(id) } else { None }).collect::<Vec<_>>();
    assert_eq!(asked(panel.click(&state, "turn-off:1")), [1], "its driver can");
    assert!(state.devices.iter().any(|d| d.id == 3 && d.connected && !d.can_power_off));
    assert!(asked(panel.click(&state, "turn-off:3")).is_empty(), "its driver can't");
    state.turning_off.asked(1, std::time::Instant::now());
    assert!(asked(panel.click(&state, "turn-off:1")).is_empty(), "asked already");
    let marks = crate::ui::marks(&panel.ctx, ViewportId::ROOT);
    for absent in ["turn-off:0", "turn-off:4", "turn-off:5"] {
        assert!(!marks.places.contains_key(absent), "no {absent}: a headset, a device that is off, a base station");
    }
}
