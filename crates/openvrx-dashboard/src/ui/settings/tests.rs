//! The settings, clicked: egui alone draws the main panel, without a
//! graphics card, and what the clicks ask for is applied to a configuration.

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, ViewportId};
use openvrx_brand::look::Appearance;
use openvrx_config::boundary::BoundaryPreset;
use openvrx_config::{BoundaryConfig, BoundaryStyle};
use openvrx_ipc::headset_tracker::sample::{headset_tracker, headset_trackers};
use openvrx_ipc::protocol::{NativeDriverSummary, ProviderSummary, RuntimeInfo};

use super::*;
use crate::state::{DesktopView, Endpoint, Sound};

/// The main panel in an egui of its own, with every fold open.
struct Panel {
    ctx: egui::Context,
    time: f64,
}

impl Panel {
    fn new() -> Self {
        let panel = Self::folded();
        rows::unfold_all(&panel.ctx);
        panel
    }

    /// The same as the user finds it, with the folds closed.
    fn folded() -> Self {
        let ctx = egui::Context::default();
        crate::ui::prepare(&ctx, &Appearance::default(), true);
        Self { ctx, time: 1.0 }
    }

    /// What there is on the whole page, by name, without what is written
    /// down of the list beside it.
    fn all(&mut self, state: &State) -> std::collections::BTreeSet<String> {
        self.to_top(state);
        let mut names = std::collections::BTreeSet::new();
        for _ in 0..40 {
            for _ in 0..4 {
                self.frame(state, Vec::new());
            }
            names.extend(crate::ui::marks(&self.ctx, ViewportId::ROOT).places.into_keys().filter(|name| !name.starts_with("section:")));
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE };
            self.frame(state, vec![Event::PointerMoved(pos2(PANEL.x - 200.0, PANEL.y / 2.0)), wheel]);
        }
        names
    }

    /// Scroll back to where the page begins.
    fn to_top(&mut self, state: &State) {
        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, 20_000.0), modifiers: Modifiers::NONE };
        self.frame(state, vec![Event::PointerMoved(pos2(PANEL.x - 200.0, PANEL.y / 2.0)), wheel]);
        // The scrolling is spread over a few pictures.
        for _ in 0..20 {
            self.frame(state, Vec::new());
        }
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

    /// Where something is, after scrolling to it if it isn't in view.
    fn find(&mut self, state: &State, name: &str) -> Pos2 {
        // Further down, or else from the top.
        if let Some(place) = self.find_below(state, name) {
            return place;
        }
        self.to_top(state);
        self.find_below(state, name).unwrap_or_else(|| panic!("there is no {name}"))
    }

    fn find_below(&mut self, state: &State, name: &str) -> Option<Pos2> {
        for _ in 0..40 {
            for _ in 0..4 {
                self.frame(state, Vec::new());
            }
            if let Some(place) = crate::ui::marks(&self.ctx, ViewportId::ROOT).places.get(name) {
                // Wholly in view, or as far down as it goes.
                if place.height() >= 30.0 || place.bottom() < PANEL.y - 10.0 {
                    return Some(place.center());
                }
            }
            let over = pos2(PANEL.x - 200.0, PANEL.y / 2.0);
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -120.0), modifiers: Modifiers::NONE };
            self.frame(state, vec![Event::PointerMoved(over), wheel]);
        }
        None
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
    let stock = EnvironmentConfig::default();
    let plain = EnvironmentConfig { background: String::new(), ..stock.clone() };
    assert_eq!((colors_seen(&stock), colors_seen(&plain)), (0, 3));
    let own = EnvironmentConfig { panorama: Some("hall.jpg".into()), ..plain };
    assert_eq!(colors_seen(&own), 0);
    assert_eq!(colors_seen(&EnvironmentConfig { enabled: false, ..own }), 1);

    // The same on the panel; without a name there is no background.
    let mut panel = Panel::new();
    let mut state = at(Section::Surroundings);
    state.config.environment.background = String::new();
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
fn every_background_can_be_chosen_in_the_headset() {
    let mut panel = Panel::new();
    let mut state = at(Section::Surroundings);
    state.config.environment.panorama = Some("hall.jpg".into());
    for (index, name) in openvrx_config::headset::BACKGROUNDS.into_iter().chain([""]).enumerate() {
        let config = changed(&state, panel.click(&state, &format!("background:{index}")));
        assert_eq!((config.environment.background.as_str(), config.environment.panorama), (name, None));
    }
}

#[test]
fn the_picture_around_gets_a_size_in_the_headset() {
    let mut panel = Panel::new();
    let mut state = at(Section::Surroundings);
    let shown = |panel: &mut Panel, state: &State, name: &str| panel.all(state).contains(name);
    assert!(!shown(&mut panel, &state, "scaled-size"), "it is endlessly far away until somebody wants a size");
    state.config = changed(&state, panel.click(&state, "scaled"));
    assert!(state.config.environment.dome.enabled);
    assert!(panel.click(&state, "scaled-reset").is_empty(), "there is nothing to take back");
    let stock = state.config.environment.dome;
    state.config = changed(&state, panel.click(&state, "scaled-size+"));
    state.config = changed(&state, panel.click(&state, "scaled-camera-"));
    let dome = state.config.environment.dome;
    assert_eq!((dome.size, dome.camera_height), (stock.size + 1.0, 1.55));
    state.config = changed(&state, panel.click(&state, "scaled-reset"));
    assert_eq!(state.config.environment.dome, stock, "which stays on");
    // Plain colours have no size.
    state.config.environment.background = String::new();
    assert!(!shown(&mut panel, &state, "scaled"));
    state.config.environment.panorama = Some("hall.jpg".into());
    assert!(!changed(&state, panel.click(&state, "scaled")).environment.dome.enabled);
}

#[test]
fn every_section_can_be_reached_with_room_to_hit() {
    let mut panel = Panel::new();
    let mut places = |shown: Section, advanced: bool| {
        (0..3).for_each(|_| _ = panel.frame(&State { advanced, ..at(shown) }, Vec::new()));
        crate::ui::marks(&panel.ctx, ViewportId::ROOT).places
    };
    for section in Section::ALL {
        // A second page of a section is beside the first one.
        for from in [section.listed_as(), section] {
            let places = places(from, true);
            for name in [section, section.listed_as()].map(|there| format!("section:{}", there as usize)) {
                let place = places.get(&name).unwrap_or_else(|| panic!("there is no {name} at {from:?}"));
                assert!(place.height() >= 44.0 && place.bottom() < PANEL.y, "{name} is at {place:?}");
            }
        }
    }
    let listed = places(Section::Video, true).into_keys().filter(|name| name.starts_with("section:")).count();
    assert_eq!(listed, 9);

    let mut panel = Panel::new();
    let shows = |actions: Vec<Action>, wanted| actions.iter().any(|a| matches!(a, Action::Show(Page::Settings(section)) if *section == wanted));
    assert!(shows(panel.click(&at(Section::Video), "section:8"), Section::SteamVr));
    assert!(shows(panel.click(&at(Section::Dashboard), "section:10"), Section::Customize));
    assert!(shows(panel.click(&at(Section::Customize), "section:1"), Section::Dashboard), "back, from the list");
    assert!(shows(panel.click(&at(Section::Customize), "tab:1"), Section::Dashboard), "and from beside it");
}

/// The configuration with everything on that has settings of its own.
fn everything_on(state: &mut State) {
    let config = &mut state.config;
    config.compositor.set_smoothing(MotionSmoothing::WhenLate);
    config.compositor.frame_rate_cap = 45.0;
    config.compositor.color.brightness = 1.1;
    config.applications.entry("sample".into()).or_default().frame_rate_cap = Some(30.0);
    config.ipd.manual = true;
    // The longest words such a time has.
    (config.power.idle_off_minutes, config.power.headset_idle_seconds) = (5.0, 2730.0);
    config.audio.mirror_to_desktop = true;
    config.camera.room_distance = 3.0;
    config.environment.dome.enabled = true;
    let boundary = &mut config.boundary;
    (boundary.floor_opacity, boundary.controller_fade_distance) = (Some(0.5), Some(0.5));
    boundary.floor_color = Some(boundary.color);
    (boundary.center_marker, boundary.marker_color) = (true, Some(boundary.color));
    boundary.outside.recolor = true;
}

#[test]
fn what_few_people_change_is_folded_away_and_one_click_from_there() {
    for section in Section::ALL {
        let mut state = State { advanced: true, refresh_rates: vec![80, 90], devices: crate::sample::devices(), ..at(section) };
        state.headset_tracker = Some(Ok(headset_tracker("working")));
        everything_on(&mut state);
        let open = Panel::new().all(&state);
        let mut panel = Panel::folded();
        let closed = panel.all(&state);
        assert!(closed.is_subset(&open), "{section:?}");
        // Opening every fold brings all of it, and nothing changes by that.
        let mut found = closed.clone();
        for fold in open.iter().filter(|name| name.starts_with("fold:")) {
            let mut panel = Panel::folded();
            assert!(panel.click(&state, fold).iter().all(|a| !matches!(a, Action::Configure(_))), "{fold}");
            found.extend(panel.all(&state));
        }
        assert_eq!(found, open, "{section:?}");
    }
}

#[test]
fn something_unusual_in_a_fold_is_seen_without_opening_it() {
    // The picture doesn't go to the headset.
    let mut state = at(Section::Video);
    assert!(!Panel::folded().all(&state).contains("output:0"));
    state.config.output = OutputChoice::Window;
    assert!(Panel::folded().all(&state).contains("output:0"));
    // The chosen device is gone, and a driver doesn't work.
    let mut state = at(Section::Sound);
    assert!(!Panel::folded().all(&state).contains("audio-output:none"));
    state.config.audio.output_device = "Output:Gone".into();
    assert!(Panel::folded().all(&state).contains("audio-output:none"));
    let mut state = at(Section::SteamVr);
    let driver = |name: &str, error: Option<&str>| NativeDriverSummary { name: name.into(), selected: true, error: error.map(Into::into), ..NativeDriverSummary::default() };
    let native_drivers = vec![driver("one", None), driver("two", Some("it crashed"))];
    state.runtime = Some(RuntimeInfo { native_drivers, ..RuntimeInfo::default() });
    let seen = Panel::folded().all(&state);
    assert!(seen.contains("driver:two:1") && !seen.contains("driver:one:1"), "{seen:?}");
}

/// The sections with something of everything in them.
fn full_sections() -> impl Iterator<Item = State> {
    Section::ALL.into_iter().flat_map(|section| {
        [false, true].map(|on| {
            let mut state = State { advanced: true, refresh_rates: vec![72, 80, 90, 120, 144], ..at(section) };
            state.compositor.render_size = [2016, 2240];
            if on {
                everything_on(&mut state);
            }
            state
        })
    })
}

#[test]
fn all_that_is_written_fits() {
    for state in full_sections() {
        for down in 0..10 {
            let cut: Vec<String> = written(&state, down as f32 * 400.0).into_iter().filter(|(_, is_cut)| *is_cut).map(|(text, _)| text).collect();
            assert!(cut.is_empty(), "{:?}: {cut:?}", state.page);
        }
    }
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
    let config = changed(&state, panel.click(&state, "models-reflections+"));
    assert_eq!(config.device_models.reflections, 0.55);
}

#[test]
fn motion_smoothing_and_its_strength_are_chosen() {
    let mut panel = Panel::new();
    let mut state = at(Section::Video);
    assert!(!crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("smoothing-strength"));
    let config = changed(&state, panel.click(&state, "motion-smoothing:2"));
    assert_eq!(config.compositor.smoothing(), openvrx_config::MotionSmoothing::HalfRate);
    state.config = config;
    let config = changed(&state, panel.click(&state, "smoothing-strength-"));
    assert_eq!(config.compositor.motion_smoothing_strength, 0.95);
}

#[test]
fn the_pictures_colors_are_chosen_and_brought_back() {
    use openvrx_config::{ColorConfig, ColorLook};
    let mut panel = Panel::new();
    let mut state = at(Section::Video);
    assert!(!crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("color-reset"));
    assert!(!panel.all(&state).contains("color-reset"), "there is nothing to bring back");
    state.config = changed(&state, panel.click(&state, "color-look:2"));
    assert_eq!(state.config.compositor.color, ColorLook::Warm.config());
    for (name, expected) in [
        ("color-brightness+", ColorConfig { brightness: 1.05, ..ColorLook::Warm.config() }),
        ("color-contrast-", ColorConfig { contrast: 0.95, ..ColorLook::Warm.config() }),
        ("color-saturation-", ColorConfig { saturation: 0.95, ..ColorLook::Warm.config() }),
        ("color-warmth-", ColorConfig { warmth: 0.35, ..ColorLook::Warm.config() }),
        ("color-gamma+", ColorConfig { gamma: 1.05, ..ColorLook::Warm.config() }),
        ("color-tint+", ColorConfig { tint: 0.05, ..ColorLook::Warm.config() }),
    ] {
        let found = changed(&state, panel.click(&state, name)).compositor.color;
        let parts = |c: ColorConfig| [c.brightness, c.contrast, c.saturation, c.warmth, c.gamma, c.tint];
        assert!(parts(found).iter().zip(parts(expected)).all(|(a, b)| (a - b).abs() < 1e-4), "{name}: {found:?}");
    }
    let config = changed(&state, panel.click(&state, "color-reset"));
    assert!(config.compositor.color.is_neutral(), "{:?}", config.compositor.color);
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
fn the_dashboards_sounds_are_switched_off_and_made_quieter() {
    let mut panel = Panel::new();
    let mut state = at(Section::Sound);
    let config = changed(&state, panel.click(&state, "dashboard-sounds"));
    assert!(!config.audio.dashboard_sounds);
    state.config.audio.dashboard_volume = 0.9;
    let quieter = panel.click(&state, crate::cues::VOLUME);
    assert!(quieter.iter().all(|a| matches!(a, Action::Configure(edit) if edit.name == crate::cues::VOLUME)), "{quieter:?}");
    assert!((changed(&state, quieter).audio.dashboard_volume - 0.5).abs() < 0.11, "clicked in the middle");
    state.config = config;
    assert!(!panel.all(&state).contains(crate::cues::VOLUME), "silent ones have no volume");
}

#[test]
fn tracking_is_there_only_with_the_advanced_settings() {
    let mut panel = Panel::new();
    let hidden = at(Section::Video);
    panel.frame(&hidden, Vec::new());
    let places = &crate::ui::marks(&panel.ctx, ViewportId::ROOT).places;
    assert!(!places.contains_key("section:7"), "it is a page of the devices");
    panel.frame(&at(Section::Devices), Vec::new());
    let places = &crate::ui::marks(&panel.ctx, ViewportId::ROOT).places;
    assert!(!places.contains_key("section:7"), "the tracking page is offered");
    // Asked for anyway, another section is shown.
    panel.frame(&at(Section::Tracking), Vec::new());
    assert!(!crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("tracking-filter:0"));
    let shown = State { advanced: true, ..at(Section::Devices) };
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
    // How far away the room is, once the user wants to say it.
    let config = changed(&state, panel.click(&state, "camera-room:1"));
    let distance = config.camera.room_distance;
    assert!(distance > 1.0 && config.validate().is_ok(), "{distance} m");
    let chosen = State { config, ..at(Section::Camera) };
    assert!(changed(&chosen, panel.click(&chosen, "camera-walls-")).camera.room_distance < distance);
    assert_eq!(changed(&chosen, panel.click(&chosen, "camera-room:0")).camera.room_distance, 0.0);
    let state = State { advanced: true, ..at(Section::Tracking) };
    let config = changed(&state, panel.click(&state, "tracking-filter:2"));
    assert_eq!(config.tracking.filters.all.preset, openvrx_tracking::filters::FilterPreset::Balanced);
}

#[test]
fn a_single_device_gets_a_filter_and_gives_it_back() {
    use openvrx_tracking::filters::{FilterKind, FilterPreset};
    let mut panel = Panel::new();
    let device = |id: u32, role, serial: &str| crate::state::Device { id, role, model: "Tracker".into(), serial: serial.into(), ..crate::sample::devices()[0].clone() };
    let devices = vec![device(0, crate::state::Role::Headset, "LHR-00000000"), device(3, crate::state::Role::Tracker, "LHR-00000003")];
    let state = State { advanced: true, devices, ..at(Section::Tracking) };
    // After all devices and the three kinds of them.
    assert!(panel.click(&state, "tracking-of:5").is_empty(), "choosing it changes nothing yet");
    let config = changed(&state, panel.click(&state, "tracking-filter:3"));
    let filters = &config.tracking.filters;
    assert_eq!(filters.effective(FilterKind::Trackers, "LHR-00000003").settings.preset, FilterPreset::Strong);
    assert_eq!((filters.devices["LHR-00000003"].name.as_str(), filters.all.preset), ("Tracker", FilterPreset::Off));
    let state = State { config, ..state };
    let config = changed(&state, panel.click(&state, "tracking-common"));
    assert_eq!(config, RuntimeConfig::default());
}

/// The tracking section with one of the sample's headset trackers.
fn tracker(name: &str) -> State {
    State { advanced: true, headset_tracker: Some(Ok(headset_tracker(name))), ..at(Section::Tracking) }
}

/// What a click asks of the headset tracker.
fn asked_of_tracker(panel: &mut Panel, state: &State, name: &str) -> Vec<openvrx_ipc::tools::ToolRequest> {
    let asked = |action| if let Action::HeadsetTracker(request) = action { Some(request) } else { None };
    panel.click(state, name).into_iter().filter_map(asked).collect()
}

#[test]
fn the_headset_tracker_is_calibrated_turned_off_and_forgotten() {
    use openvrx_ipc::tools::ToolRequest as Ask;
    let mut panel = Panel::new();
    let calibrate = |serial: &str| vec![Ask::CalibrateHeadsetTracker { serial: serial.into() }];
    let new = tracker("new");
    let turn_on = |serial: &str| vec![Ask::UseHeadsetTracker { on: true, serial: Some(serial.into()) }];
    assert_eq!(asked_of_tracker(&mut panel, &new, "headset-tracker-on"), turn_on("LHR-00000001"), "the first that is on");
    let mut panel = Panel::new();
    assert!(asked_of_tracker(&mut panel, &new, "headset-tracker-device:1").is_empty(), "choosing changes nothing yet");
    assert_eq!(asked_of_tracker(&mut panel, &new, "headset-tracker-on"), turn_on("LHR-00000002"));
    let (mut panel, off) = (Panel::new(), tracker("off"));
    asked_of_tracker(&mut panel, &off, "headset-tracker-device:2");
    assert!(asked_of_tracker(&mut panel, &off, "headset-tracker-calibrate").is_empty(), "that one is off");
    let mut panel = Panel::new();
    assert_eq!(asked_of_tracker(&mut panel, &tracker("working"), "headset-tracker-device:1"), turn_on("LHR-00000002"), "it is used at once");

    let click = |state: &str, name: &str| asked_of_tracker(&mut Panel::new(), &tracker(state), name);
    assert_eq!(click("calibrating", "headset-tracker-cancel"), [Ask::CancelHeadsetTrackerCalibration]);
    assert_eq!(click("working", "headset-tracker-on"), [Ask::UseHeadsetTracker { on: false, serial: None }]);
    assert_eq!(click("off", "headset-tracker-on"), turn_on("LHR-00000001"));
    assert_eq!(click("working", "headset-tracker-calibrate"), calibrate("LHR-00000001"));
    assert_eq!(click("working", "headset-tracker-forget"), [Ask::ForgetHeadsetTrackerCalibration]);
}

#[test]
fn every_state_of_the_headset_tracker_is_told_in_words_that_fit() {
    for (name, status) in headset_trackers() {
        let state = State { advanced: true, headset_tracker: Some(Ok(status.clone())), ..at(Section::Tracking) };
        let (mut told, mut cut) = (Vec::new(), Vec::new());
        // From its top to its end, a part at a time.
        for down in 0..5 {
            for (text, is_cut) in written(&state, down as f32 * 200.0) {
                if is_cut {
                    cut.push(text.clone());
                }
                told.push(text);
            }
        }
        assert!(cut.iter().all(|text| status.devices.iter().any(|device| device.name == *text)), "{name}: {cut:?} don't fit");
        let is_told = |words: &str| told.iter().any(|text| text.contains(words));
        assert!(is_told(status.title()) && is_told(&status.words()), "{name}: {told:?}");
        for words in [status.problem.clone(), status.disagreement.map(|off| off.words())].into_iter().flatten() {
            assert!(is_told(&words), "{name}: {words} isn't in {told:?}");
        }
    }
    let mut state = tracker("no-device");
    assert!(texts(&state, "tracking-filter:0").iter().any(|text| text == openvrx_ipc::headset_tracker::WHAT_TO_CONNECT));
    state.headset_tracker = Some(Err("This runtime is too old.".into()));
    assert!(texts(&state, "tracking-filter:0").iter().any(|text| text == "This runtime is too old."));
}

#[test]
fn only_what_can_be_done_with_the_headset_tracker_is_offered() {
    let offered = |name: &str| {
        let state = tracker(name);
        let mut panel = Panel::new();
        panel.find(&state, "tracking-filter:0");
        let mut names: Vec<String> = Vec::new();
        for _ in 0..12 {
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, 80.0), modifiers: Modifiers::NONE };
            panel.frame(&state, vec![Event::PointerMoved(pos2(PANEL.x - 200.0, PANEL.y / 2.0)), wheel]);
            names.extend(crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.into_keys().filter_map(|name| Some(name.strip_prefix("headset-tracker-")?.to_owned())));
        }
        names.sort();
        names.dedup();
        names
    };
    let devices = ["device:0", "device:1", "device:2"];
    let with = |more: &[&str]| {
        let mut all: Vec<String> = devices.iter().chain(more).map(|name| (*name).to_owned()).collect();
        all.sort();
        all
    };
    assert_eq!(offered("new"), with(&["on"]));
    assert_eq!(offered("working"), with(&["calibrate", "forget", "on"]));
    assert_eq!(offered("calibrating"), ["cancel"]);
    assert!(offered("no-device").is_empty() && offered("not-needed").is_empty());
    assert_eq!(offered("other-driver"), ["forget"], "it can't be turned on");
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
    Panel::new().all(state)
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

/// Everything the panel writes now, and whether it had to be cut.
fn written_now(panel: &Panel, state: &State) -> Vec<(String, bool)> {
    fn write_down(shape: &egui::Shape, texts: &mut Vec<(String, bool)>) {
        match shape {
            egui::Shape::Text(text) => texts.push((text.galley.text().to_owned(), text.galley.elided)),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| write_down(shape, texts)),
            _ => {}
        }
    }
    let screen_rect = Some(Rect::from_min_max(Pos2::ZERO, PANEL.to_pos2()));
    let input = egui::RawInput { screen_rect, time: Some(panel.time + 1.0), ..Default::default() };
    let output = panel.ctx.run(input, |ctx| crate::ui::panel(ctx, state, &mut Vec::new()));
    let mut texts = Vec::new();
    output.shapes.iter().for_each(|clipped| write_down(&clipped.shape, &mut texts));
    texts
}

/// The same after scrolling down this far.
fn written(state: &State, down: f32) -> Vec<(String, bool)> {
    let mut panel = Panel::new();
    panel.frame(state, Vec::new());
    let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -down), modifiers: Modifiers::NONE };
    panel.frame(state, vec![Event::PointerMoved(pos2(PANEL.x - 200.0, PANEL.y / 2.0)), wheel]);
    (0..8).for_each(|_| _ = panel.frame(state, Vec::new()));
    written_now(&panel, state)
}

/// Everything the panel writes while something is in view.
fn texts(state: &State, name: &str) -> Vec<String> {
    let mut panel = Panel::new();
    panel.find(state, name);
    written_now(&panel, state).into_iter().map(|(text, _)| text).collect()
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
fn the_headsets_refresh_rates_can_be_chosen() {
    let mut state = at(Section::Video);
    state.refresh_rates = vec![80, 90, 120, 144];
    state.config = changed(&state, Panel::new().click(&state, "refresh:3"));
    assert_eq!(state.config.compositor.forced_refresh_hz, 144);
    state.config = changed(&state, Panel::new().click(&state, "refresh:0"));
    assert_eq!(state.config.compositor.forced_refresh_hz, 80);
}

#[test]
fn only_the_headsets_refresh_rates_are_shown() {
    assert_eq!(shown_rates(&[90], Some(90)), [90]);
    assert_eq!(shown_rates(&[60, 90], None), [60, 90]);
    let many = [50, 60, 72, 80, 90, 120, 144];
    assert_eq!(shown_rates(&many, Some(90)), [72, 80, 90, 120, 144], "the fastest");
    assert_eq!(shown_rates(&many, Some(60)), [60, 80, 90, 120, 144], "and the one that counts");
    assert!(shown_rates(&[], None).is_empty());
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

#[test]
fn the_pointer_and_the_desktop_away_from_the_dashboard_can_be_set() {
    let mut panel = Panel::new();
    let state = at(Section::Dashboard);
    let mut click = |name: &str| {
        let config = changed(&state, panel.click(&state, name));
        assert!(config.validate().is_ok(), "{name}");
        // What is saved is what is read again.
        let again: openvrx_config::RuntimeConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(again.dashboard, config.dashboard, "{name}");
        config.dashboard.desktop
    };
    let stock = openvrx_config::DesktopConfig::default();
    assert_eq!(click("steadiness:3").steadiness, openvrx_config::Steadiness::High);
    assert_eq!(click("steadiness:0").steadiness, openvrx_config::Steadiness::Off);
    assert!(click("scroll-speed+").scroll_speed > stock.scroll_speed);
    assert!(click("scroll-reversed").scroll_reversed);
    assert!(click("screen-opacity-").opacity < stock.opacity);
    assert!(!click("screen-stays").stays);
    assert!(!click("screen-usable").usable_in_games);
    assert!(click("detached-width+").detached.width > stock.detached.width);
    assert!(click("detached-curvature-").detached.curvature < stock.detached.curvature);
    assert!(click("detached-follow").detached.follow);
    assert!(click("theater-distance+").theater.distance > stock.theater.distance);
    assert!(click("theater-width+").theater.width > stock.theater.width);
    assert!(click("theater-curvature+").theater.curvature > stock.theater.curvature);
    assert!(click("hand-width+").hand.width > stock.hand.width);
    assert!(click("hand-lean-").hand.lean < stock.hand.lean);
}

#[test]
fn a_detached_desktop_is_brought_back_from_the_dashboard_too() {
    let asked = |state: &State| Panel::new().click(state, "detached-bring");
    let mut state = at(Section::Dashboard);
    state.desktop.monitors = vec![crate::state::Monitor { device: "1".into(), area: [0, 0, 1920, 1080], primary: true }];
    let mut panel = Panel::new();
    let there = |panel: &mut Panel, state: &State| {
        (0..3).for_each(|_| _ = panel.frame(state, Vec::new()));
        crate::ui::marks(&panel.ctx, ViewportId::ROOT).places.contains_key("detached-bring")
    };
    // In the settings, and on the page that is there while it is out.
    state.desktop.view = DesktopView::Detached;
    assert!(matches!(asked(&state)[..], [Action::BringDesktop]));
    state.page = Page::Desktop;
    assert!(matches!(asked(&state)[..], [Action::BringDesktop]));
    assert!(there(&mut panel, &state));
    state.desktop.view = DesktopView::Theater;
    assert!(!there(&mut panel, &state), "the theater is brought by its own button");
}

#[test]
fn the_dashboard_says_where_things_are_imported_from_steamvr() {
    let on_room = "boundary is imported on the PC";
    // The room page has other words while there is no play area yet.
    for (page, words, wizard) in [
        (Page::Settings(Section::SteamVr), "boundary and bindings are imported on the PC", None),
        (Page::Room, on_room, None),
        (Page::Room, on_room, Some(openvrx_room_setup::Wizard::new(&openvrx_room_setup::RoomSetup::default()))),
    ] {
        let panel = Panel::new();
        let mut state = State { page, ..crate::sample::state(&panel.ctx) };
        state.room.wizard = wizard;
        let (mut told, over) = (false, pos2(PANEL.x - 200.0, PANEL.y / 2.0));
        for time in 0..60 {
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -120.0), modifiers: Modifiers::NONE };
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_max(Pos2::ZERO, PANEL.to_pos2())),
                time: Some(2.0 + f64::from(time) * 0.1),
                events: vec![Event::PointerMoved(over), wheel],
                ..Default::default()
            };
            let output = panel.ctx.run(input, |ctx| crate::ui::panel(ctx, &state, &mut Vec::new()));
            told |= output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(words) && !t.galley.elided));
        }
        assert!(told, "{page:?}");
    }
}
