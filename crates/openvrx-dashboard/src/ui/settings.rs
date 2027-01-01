//! The settings, with the headset on: every setting of the runtime that the
//! OpenVRX app on the PC has, in sections like its pages.
//!
//! Not here are the app's own preferences (its look, its windows, its
//! notices), which aren't the runtime's; what needs a file chosen on the PC
//! (a panorama of one's own); and the walls of the play area, which are
//! drawn in the app.

use std::ops::RangeInclusive;

use egui::{pos2, vec2, Align2, Color32, Id, Rect, Ui};
use openvrx_assets::backgrounds::Picture;
use openvrx_brand::icons;
use openvrx_brand::theme::{font, mix, palette};
use openvrx_brand::widgets as drawn;
use openvrx_config::camera::{
    BRIGHTNESS_RANGE as CAMERA_BRIGHTNESS, CONTRAST_RANGE, FRAME_RATES, OPACITY_RANGE as CAMERA_OPACITY, PANEL_DISTANCE_RANGE,
    PANEL_WIDTH_RANGE, ROOM_DISTANCE_RANGE, SATURATION_RANGE, USUAL_ROOM_DISTANCE,
};
use openvrx_config::color::{self, ColorConfig, ColorLook};
use openvrx_config::headset::{BRIGHTNESS_RANGE, DASHBOARD_DISTANCE_RANGE, DASHBOARD_HEIGHT_RANGE, DASHBOARD_SCALE_RANGE};
use openvrx_config::{refresh_rate, CameraEyes, CameraView, DashboardColors, EnvironmentConfig, HexColor, MotionSmoothing, OutputChoice, RuntimeConfig, SMOOTHING_STRENGTH_RANGE};
use openvrx_ipc::status::RefreshTiming;

use super::playing::{frame_cap, percent, pixels, RESOLUTION, VIEW, WORLD};
use super::room::configure;
use super::rows::{self, group, Rows, HELP, PAD, TITLE};
use super::widgets::{self, line, touch, Span, Weight};
use super::{HEADER, MARGIN};
use crate::cues::VOLUME;
use crate::placement::PANEL;
use crate::sound;
use crate::state::{Action, Direction, Page, Role, Section, SoundChange, State};

/// A slider for a number of the configuration.
macro_rules! number {
    ($ui:expr, $rows:expr, $state:expr, $act:expr, $name:literal, $title:expr, $detail:expr, $($field:ident).+, $span:expr, $format:expr) => {{
        let value = $state.config.$($field).+;
        let write: fn(f32) -> String = $format;
        if let Some(value) = $rows.slider($ui, $name, $title, $detail, value, $span, &write(value)) {
            $act.push($crate::ui::room::configure($name, value, |c, v| c.$($field).+ = v));
        }
    }};
}

/// A switch for something of the configuration.
macro_rules! switch {
    ($ui:expr, $rows:expr, $state:expr, $act:expr, $name:literal, $title:expr, $detail:expr, $($field:ident).+) => {{
        if let Some(on) = $rows.toggle($ui, $name, $title, $detail, $state.config.$($field).+) {
            $act.push($crate::ui::room::configure($name, on, |c, v| c.$($field).+ = v));
        }
    }};
}

mod backgrounds;
mod boundary;
mod customize;
mod desktop;
mod devices;
mod headset_tracker;
mod steamvr;
mod tracking;

pub use desktop::screen_rows;

/// Brightness of the surroundings.
pub const BRIGHTNESS: Span = span(BRIGHTNESS_RANGE, 0.05);
/// Width of the list of sections, the height of one, and the space between
/// two.
const LIST: f32 = 188.0;
const ENTRY: f32 = 44.0;
const BETWEEN: f32 = 4.0;
/// Space above the list and above what is beside it.
const TOP: f32 = 16.0;
/// Strength of fixed foveated rendering; 0 is off.
const FOVEATION: Span = span(0.0..=1.0, 0.05);

impl Section {
    fn name(self) -> (&'static str, &'static str) {
        match self {
            Section::Video => ("Video", icons::VIRTUAL_REALITY),
            Section::Dashboard => ("Dashboard", icons::SQUARES_FOUR),
            Section::Customize => ("Buttons and bar", icons::LAYOUT),
            Section::Surroundings => ("Surroundings", icons::MOUNTAINS),
            Section::Boundary => ("Boundary", icons::BOUNDING_BOX),
            Section::Devices => ("Devices", icons::GAME_CONTROLLER),
            Section::Sound => ("Audio", icons::SPEAKER_HIGH),
            Section::Camera => ("Camera", icons::VIDEO_CAMERA),
            Section::Tracking => ("Tracking", icons::CROSSHAIR),
            Section::SteamVr => ("SteamVR", icons::PUZZLE_PIECE),
            Section::Status => ("Status", icons::PULSE),
        }
    }

    /// The section of the list it is a part of: itself, unless it is a
    /// second page of another one.
    fn listed_as(self) -> Section {
        match self {
            Section::Customize => Section::Dashboard,
            Section::Tracking => Section::Devices,
            section => section,
        }
    }

    /// What it is called above its page, beside the other pages of the same
    /// section.
    fn page_name(self) -> &'static str {
        match self {
            Section::Dashboard => "Position and look",
            section => section.name().0,
        }
    }
}

/// Show one section, with the list of all of them.
pub fn settings(ui: &mut Ui, state: &State, shown: Section, act: &mut Vec<Action>) {
    // Those for the advanced settings only with them, as in the app.
    let there: Vec<Section> = Section::ALL.into_iter().filter(|section| state.advanced || !section.advanced()).collect();
    let shown = if there.contains(&shown) { shown } else { Section::default() };
    list(ui, &there, shown, act);
    let mut body = Rect::from_min_max(pos2(MARGIN - 8.0 + LIST + 24.0, HEADER), pos2(PANEL.x - MARGIN, PANEL.y - 2.0));
    let pages: Vec<Section> = there.into_iter().filter(|section| section.listed_as() == shown.listed_as()).collect();
    if pages.len() > 1 {
        tabs(ui, body, &pages, shown, act);
        // What scrolls away ends below them, not at them.
        body.min.y += TOP + ENTRY + 2.0 * BETWEEN;
    }
    rows::scrolled(ui, body, ("section", shown), |ui| {
        ui.add_space(if pages.len() > 1 { TOP - 2.0 * BETWEEN } else { TOP });
        match shown {
            Section::Video => video(ui, state, act),
            Section::Dashboard => dashboard(ui, state, act),
            Section::Customize => customize::customize(ui, state, act),
            Section::Surroundings => surroundings(ui, state, act),
            Section::Boundary => boundary::boundary(ui, state, act),
            Section::Devices => devices::devices(ui, state, act),
            Section::Sound => sound(ui, state, act),
            Section::Camera => camera(ui, state, act),
            Section::Tracking => tracking::tracking(ui, state, act),
            Section::SteamVr => steamvr::steamvr(ui, state, act),
            Section::Status => status(ui, state),
        }
    });
}

/// The sections, one below the other.
fn list(ui: &Ui, there: &[Section], shown: Section, act: &mut Vec<Action>) {
    let p = palette();
    for (row, section) in there.iter().filter(|section| section.listed_as() == **section).enumerate() {
        let (name, glyph) = section.name();
        let rect = Rect::from_min_size(pos2(MARGIN - 8.0, HEADER + TOP + row as f32 * (ENTRY + BETWEEN)), vec2(LIST, ENTRY));
        // By what it is and not by its place in the list.
        let touch = touch(ui, rect, &format!("section:{}", *section as usize), true);
        let on = *section == shown.listed_as();
        let fill = if on { p.accent_soft } else { mix(p.bg0, widgets::control(), touch.hover) };
        widgets::face(ui, touch.rect, 4, fill, touch.hover);
        let ink = if on { p.text_strong } else { p.text };
        widgets::icon(ui, pos2(rect.left() + 24.0, rect.center().y), glyph, 22.0, if on { p.accent_text } else { p.text_dim });
        line(ui, pos2(rect.left() + 48.0, rect.center().y), Align2::LEFT_CENTER, name, font::semibold(TITLE), ink, LIST - 56.0);
        if touch.clicked && *section != shown {
            act.push(Action::Show(Page::Settings(*section)));
        }
    }
}

/// The pages of one section next to each other, above the one that is shown.
fn tabs(ui: &Ui, body: Rect, pages: &[Section], shown: Section, act: &mut Vec<Action>) {
    let p = palette();
    let mut left = body.left();
    for page in pages {
        let on = *page == shown;
        let ink = if on { p.text_strong } else { p.text };
        let name = widgets::lay_out(ui, page.page_name(), font::semibold(TITLE), ink, body.width(), 1);
        let rect = Rect::from_min_size(pos2(left, body.top() + TOP), vec2(name.size().x + 32.0, ENTRY));
        left = rect.right() + BETWEEN;
        // The first one has its name in the list already.
        let kind = if page.listed_as() == *page { "tab" } else { "section" };
        let touch = touch(ui, rect, &format!("{kind}:{}", *page as usize), true);
        let fill = if on { p.accent_soft } else { mix(p.bg0, widgets::control(), touch.hover) };
        widgets::face(ui, touch.rect, 4, fill, touch.hover);
        ui.painter().galley(rect.center() - name.size() / 2.0, name, ink);
        if touch.clicked && !on {
            act.push(Action::Show(Page::Settings(*page)));
        }
    }
}

/// The span of a slider over a range the configuration allows.
const fn span(range: RangeInclusive<f32>, step: f32) -> Span {
    Span::new(*range.start(), *range.end(), step)
}

/// Ready-made looks, over the whole width of a row.  Returns the one that was
/// clicked.
fn ready_made(ui: &mut Ui, rows: &mut Rows, name: &str, names: &[&str], selected: Option<usize>) -> Option<usize> {
    let row = rows.next(ui, 60.0);
    let place = Rect::from_center_size(row.center(), vec2(row.width() - 2.0 * PAD, 42.0));
    widgets::segments(ui, place, name, names, selected)
}

/// A line of text under a group, for what is true of all of it.
fn note(ui: &mut Ui, text: &str) {
    ui.add_space(8.0 - rows::GAP);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 20.0));
    line(ui, rect.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, text, font::regular(HELP), palette().text_dim, rect.width() - 8.0);
    ui.add_space(rows::GAP);
}

fn metres(value: f32) -> String {
    format!("{value:.2} m")
}

fn centimetres(value: f32) -> String {
    // No "+0".
    let value = (value * 100.0).round();
    if value == 0.0 {
        "0 cm".into()
    } else {
        format!("{value:+.0} cm")
    }
}

fn millimetres(value: f32) -> String {
    format!("{value:.1} mm")
}

/// The names of the applications whose frame-rate limit isn't the one for
/// all.
fn own_frame_caps(state: &State) -> Vec<String> {
    let name = |key: &str| {
        let entry = state.applications.iter().flatten().find(|entry| entry.key == key);
        entry.map_or_else(|| key.to_owned(), |entry| entry.name.clone())
    };
    let mut names: Vec<String> = state.config.applications.iter().filter(|(_, profile)| profile.frame_rate_cap.is_some()).map(|(key, _)| name(key)).collect();
    names.sort();
    names
}

/// The refresh rates there is room for: the fastest of the headset's, and the
/// `current` one in place of the slowest of them.
fn shown_rates(rates: &[u32], current: Option<u32>) -> Vec<u32> {
    let mut shown = rates[rates.len().saturating_sub(5)..].to_vec();
    if let Some(slow) = current.filter(|hz| rates.contains(hz) && !shown.contains(hz)) {
        shown[0] = slow;
    }
    shown
}

/// What motion smoothing does for the user.
fn smoothing_words(smoothing: MotionSmoothing) -> &'static str {
    match smoothing {
        MotionSmoothing::Off | MotionSmoothing::WhenLate => "Fills in when a game is too slow",
        MotionSmoothing::HalfRate => "Games draw half, which is easier for the PC",
    }
}

fn video(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let config = &state.config.compositor;
    let hz = if state.compositor.refresh_hz > 0.0 { state.compositor.refresh_hz } else { 90.0 };
    group(ui, "Picture", |ui, rows| {
        let current = refresh_rate::current(&state.refresh_rates, config.forced_refresh_hz, state.compositor.refresh_hz);
        let rates = shown_rates(&state.refresh_rates, current);
        if !rates.is_empty() {
            let names: Vec<String> = rates.iter().map(u32::to_string).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let selected = current.and_then(|hz| rates.iter().position(|rate| *rate == hz));
            let detail = match rates[..] {
                [_] => "In Hz, the only one it has",
                _ => "In Hz, higher is smoother",
            };
            if let Some(index) = rows.circles(ui, "refresh", "Refresh rate", detail, &names, selected) {
                act.push(configure("refresh", rates[index], |c, v| c.compositor.forced_refresh_hz = v));
            }
        }
        let size = pixels(state.compositor.render_size, config.render_scale);
        number!(ui, rows, state, act, "resolution", "Render resolution", &size, compositor.render_scale, RESOLUTION, percent);
    });
    group(ui, "Smoothness", |ui, rows| {
        let detail = "Keeps the view steady when a picture comes late";
        switch!(ui, rows, state, act, "reprojection", "Smooth late frames", detail, compositor.asynchronous_reprojection);
        let smoothing = config.smoothing();
        let selected = MotionSmoothing::ALL.iter().position(|s| *s == smoothing);
        if let Some(index) = rows.choice(ui, "motion-smoothing", "Motion smoothing", smoothing_words(smoothing), &MotionSmoothing::ALL.map(MotionSmoothing::name), selected) {
            act.push(configure("motion-smoothing", MotionSmoothing::ALL[index], |c, v| c.compositor.set_smoothing(v)));
        }
        let own = state.config.applications.values().any(|p| p.smoothing(config).is_some_and(|s| s != MotionSmoothing::Off));
        if smoothing != MotionSmoothing::Off || own {
            let strength = span(SMOOTHING_STRENGTH_RANGE, 0.05);
            number!(ui, rows, state, act, "smoothing-strength", "Smoothing strength", "Lower if things wobble", compositor.motion_smoothing_strength, strength, percent);
        }
        if let Some(cap) = frame_cap(ui, rows, config.frame_rate_cap, hz, "Lower can help when a game stutters") {
            act.push(configure("cap", cap, |c, v| c.compositor.frame_rate_cap = v));
        }
        // A game's own limit counts in place of this one.
        let own = own_frame_caps(state);
        if !own.is_empty() && rows.button(ui, "cap-own", "Games with their own limit", &own.join(", "), Weight::Plain, "Use for all", true) {
            act.push(configure("cap-own", (), |c, ()| c.applications.values_mut().for_each(|p| p.frame_rate_cap = None)));
        }
    });
    group(ui, "Color", |ui, rows| colors(ui, rows, state, act));
    group(ui, "View", |ui, rows| {
        let detail = "Automatic uses what the headset measures";
        let manual = Some(usize::from(state.config.ipd.manual));
        if let Some(index) = rows.choice(ui, "ipd-manual", "Eye distance (IPD)", detail, &["Automatic", "Manual"], manual) {
            act.push(configure("ipd-manual", index == 1, |c, v| c.ipd.manual = v));
        }
        if state.config.ipd.manual {
            let span = span(openvrx_config::ipd::MILLIMETRES_RANGE, 0.5);
            number!(ui, rows, state, act, "ipd", "Distance", "", ipd.millimetres, span, millimetres);
        }
        // Elsewhere than usual the picture may be what somebody looks for.
        rows.fold(ui, "video", "More", "", state.config.output != OutputChoice::Automatic, |ui, rows| {
            number!(ui, rows, state, act, "world", "World scale", "Higher makes everything look bigger", compositor.world_scale, WORLD, percent);
            number!(ui, rows, state, act, "view", "Field of view", "Lower runs faster, with dark edges", compositor.field_of_view, VIEW, percent);
            let detail = "Blurs the edges for speed (NVIDIA)";
            number!(ui, rows, state, act, "foveation", "Fixed foveated rendering", detail, compositor.fixed_foveated, FOVEATION, percent);
            let detail = "Shows your surroundings until it goes on";
            switch!(ui, rows, state, act, "fade-on-hang", "Fade out when a game hangs", detail, compositor.fade_on_hang);
            output(ui, rows, state, act);
        });
    });
}

/// The colours of the whole picture, in the headset and in the VR View.
fn colors(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let now = &state.config.compositor.color;
    let set = |color: ColorConfig| configure("color", color, |c, v| c.compositor.color = v);
    let selected = ColorLook::ALL.iter().position(|look| look.config() == *now);
    if let Some(index) = ready_made(ui, rows, "color-look", &ColorLook::ALL.map(ColorLook::label), selected) {
        act.push(set(ColorLook::ALL[index].config()));
    }
    let ranges = [color::BRIGHTNESS_RANGE, color::CONTRAST_RANGE, color::SATURATION_RANGE];
    let [brightness, contrast, saturation] = ranges.map(|range| span(range, 0.05));
    number!(ui, rows, state, act, "color-brightness", "Brightness", "", compositor.color.brightness, brightness, percent);
    number!(ui, rows, state, act, "color-contrast", "Contrast", "", compositor.color.contrast, contrast, percent);
    let detail = "0 % is black and white";
    number!(ui, rows, state, act, "color-saturation", "Saturation", detail, compositor.color.saturation, saturation, percent);
    let detail = "Lower is cooler, higher is warmer";
    number!(ui, rows, state, act, "color-warmth", "Warmth", detail, compositor.color.warmth, span(color::WARMTH_RANGE, 0.05), percent);
    let unusual = (now.gamma, now.tint) != (ColorConfig::NEUTRAL.gamma, ColorConfig::NEUTRAL.tint);
    rows.fold(ui, "color", "More", "", unusual, |ui, rows| {
        let detail = "Higher shows more in the dark";
        number!(ui, rows, state, act, "color-gamma", "Gamma", detail, compositor.color.gamma, span(color::GAMMA_RANGE, 0.05), percent);
        let detail = "Lower is greener, higher is pinker";
        number!(ui, rows, state, act, "color-tint", "Tint", detail, compositor.color.tint, span(color::TINT_RANGE, 0.05), percent);
    });
    if !now.is_neutral() && rows.button(ui, "color-reset", "Back to natural colors", "", Weight::Plain, "Reset", true) {
        act.push(set(ColorConfig::NEUTRAL));
    }
}

/// Where the picture can go, as the app on the PC names them.
const OUTPUTS: [(&str, &str); 4] = [
    ("Headset", "The usual choice"),
    ("Monitor", if cfg!(windows) { "For headsets Windows sees as a monitor" } else { "For headsets the PC sees as a monitor" }),
    ("Window", "On the PC's desktop, for testing"),
    ("Nothing", "Only the VR View on the PC shows it"),
];

/// Which of [`OUTPUTS`] a choice is.
fn output_kind(output: &OutputChoice) -> usize {
    match output {
        OutputChoice::Automatic => 0,
        OutputChoice::Monitor(_) => 1,
        OutputChoice::Window => 2,
        OutputChoice::Nothing => 3,
    }
}

/// `\\.\DISPLAY2` without what is only for programs.
fn monitor_name(device: &str) -> &str {
    device.trim_start_matches(r"\\.\")
}

/// Where the compositor sends its pictures.  Sending them anywhere but the
/// headset may leave the headset dark, with this panel in it, so that is
/// asked once more.
fn output(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let current = &state.config.output;
    let now = output_kind(current);
    let asked = Id::new("output asked for");
    let wanted = ui.data(|d| d.get_temp::<usize>(asked)).filter(|kind| *kind != now);
    let shown = wanted.unwrap_or(now);
    let names = OUTPUTS.map(|(name, _)| name);
    if let Some(index) = rows.choice(ui, "output", "Send the picture to", OUTPUTS[shown].1, &names, Some(shown)) {
        if index == 0 {
            // Back to the headset needs no second thought.
            act.push(configure("output", OutputChoice::Automatic, |c, v| c.output = v));
            ui.data_mut(|d| d.remove::<usize>(asked));
        } else {
            ui.data_mut(|d| d.insert_temp(asked, index));
        }
    }
    if let Some(kind) = wanted {
        // Never the main monitor by itself: the picture would cover the
        // desktop, and the app's settings with it.
        let second = state.desktop.monitors.iter().find(|m| !m.primary).map(|m| OutputChoice::Monitor(m.device.clone()));
        let choice = match kind {
            1 => second,
            2 => Some(OutputChoice::Window),
            _ => Some(OutputChoice::Nothing),
        };
        match choice {
            Some(choice) => {
                let detail = "The headset may go dark. Change it back on the PC";
                if rows.button(ui, "output-sure", "Change it now", detail, Weight::Danger, "Change", true) {
                    act.push(configure("output", choice, |c, v| c.output = v));
                    ui.data_mut(|d| d.remove::<usize>(asked));
                }
            }
            None => rows.value(ui, "There is only one monitor", "It would cover the desktop"),
        }
    } else if let OutputChoice::Monitor(chosen) = current {
        let mut monitors: Vec<(String, String)> = state
            .desktop
            .monitors
            .iter()
            .map(|m| {
                let [width, height] = m.size();
                (m.device.clone(), format!("{width} × {height}{}", if m.primary { " · main" } else { "" }))
            })
            .collect();
        if !monitors.iter().any(|(device, _)| device == chosen) {
            monitors.push((chosen.clone(), "Not connected".to_owned()));
        }
        for (index, (device, detail)) in monitors.into_iter().enumerate() {
            if rows.pick(ui, &format!("output-monitor:{index}"), monitor_name(&device), &detail, device == *chosen) {
                act.push(configure("output", OutputChoice::Monitor(device), |c, v| c.output = v));
            }
        }
    }
}

fn dashboard(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    group(ui, "Position", |ui, rows| {
        number!(ui, rows, state, act, "distance", "Distance", "", dashboard.distance, span(DASHBOARD_DISTANCE_RANGE, 0.05), metres);
        number!(ui, rows, state, act, "size", "Size", "", dashboard.scale, span(DASHBOARD_SCALE_RANGE, 0.05), percent);
        number!(ui, rows, state, act, "height", "Height", "", dashboard.height_offset, span(DASHBOARD_HEIGHT_RANGE, 0.05), centimetres);
        number!(ui, rows, state, act, "curvature", "Curvature", "", dashboard.curvature, Span::new(0.0, 1.0, 0.05), percent);
    });
    group(ui, "Look", |ui, rows| {
        let shown = state.config.dashboard.colors;
        let selected = DashboardColors::ALL.iter().position(|c| *c == shown);
        let detail = "Themes are chosen on the PC";
        if let Some(index) = rows.choice(ui, "colors", "Colors", detail, &DashboardColors::ALL.map(DashboardColors::label), selected) {
            act.push(configure("colors", DashboardColors::ALL[index], |c, v| c.dashboard.colors = v));
        }
        // Less, and nobody could find the way back here.
        number!(ui, rows, state, act, "opacity", "Opacity", "", dashboard.opacity, Span::new(0.3, 1.0, 0.05), percent);
        number!(ui, rows, state, act, "dim", "Dim the game", "While the dashboard is open", dashboard.dim, Span::new(0.0, 1.0, 0.05), percent);
    });
    desktop::pointer(ui, state, act);
    desktop::screens(ui, state, act);
    group(ui, "Games", |ui, rows| {
        let detail = "Otherwise the old one may stay open";
        switch!(ui, rows, state, act, "close-running", "Close the running game when another starts", detail, games.close_running);
    });
}

/// Colours of surroundings without a picture: horizon, ground and grid.
type PlaceColors = [[u8; 3]; 3];

const PLACES: [(&str, PlaceColors); 5] = [
    ("Black", [[0x00, 0x00, 0x00], [0x00, 0x00, 0x00], [0x6D, 0x92, 0x9B]]),
    ("Day", [[0xF5, 0xFA, 0xFA], [0xE8, 0xD0, 0xA9], [0x6D, 0x92, 0x9B]]),
    ("Dusk", [[0xE6, 0xA8, 0x8A], [0x6E, 0x55, 0x50], [0xC7, 0x9A, 0x86]]),
    ("Night", [[0x1F, 0x33, 0x47], [0x18, 0x20, 0x2A], [0x3E, 0x5E, 0x70]]),
    ("Gray", [[0x3A, 0x3D, 0x40], [0x24, 0x26, 0x28], [0x55, 0x5A, 0x5E]]),
];

fn colors_of(place: &EnvironmentConfig) -> PlaceColors {
    [place.horizon.0, place.ground.0, place.grid.0]
}

/// How a colour of the configuration is set.
type SetColor = fn(&mut RuntimeConfig, [u8; 3]);

/// The parts of the surroundings that have a colour of their own: the name
/// of the row, its title, and how the colour is set.
fn color_parts() -> [(&'static str, &'static str, SetColor); 3] {
    [
        ("horizon-color", "Horizon", |c, v| c.environment.horizon = HexColor(v)),
        ("ground-color", "Ground", |c, v| c.environment.ground = HexColor(v)),
        ("grid-color", "Grid", |c, v| c.environment.grid = HexColor(v)),
    ]
}

/// Which colours of `place` can be seen: none behind a picture, only the
/// first, the horizon's, while the surroundings are off, and all of them
/// without a background.
fn colors_seen(place: &EnvironmentConfig) -> usize {
    match place.enabled {
        false => 1,
        true if place.picture(Picture::included).is_some() => 0,
        true => 3,
    }
}

fn surroundings(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let place = &state.config.environment;
    let seen = colors_seen(place);
    let colors = |ui: &mut Ui, rows: &mut Rows, act: &mut Vec<Action>| {
        let now = colors_of(place);
        for (part, (name, title, set)) in color_parts().into_iter().enumerate().take(seen) {
            // The colours this part has in each of the places above.
            let choices = PLACES.map(|(_, colors)| colors[part]);
            let colors = choices.map(|[r, g, b]| Color32::from_rgb(r, g, b));
            let selected = choices.iter().position(|c| *c == now[part]);
            // The only one isn't a horizon.
            let title = if seen == 1 { "Color" } else { title };
            if let Some(index) = rows.colors(ui, name, title, "", &colors, selected) {
                act.push(configure(name, choices[index], set));
            }
        }
    };
    group(ui, "When no game is running", |ui, rows| {
        switch!(ui, rows, state, act, "place", "Show surroundings", "", environment.enabled);
        if seen == 1 {
            colors(ui, rows, act);
        }
        number!(ui, rows, state, act, "brightness", "Brightness", "", environment.brightness, BRIGHTNESS, percent);
        if let Some(panorama) = place.panorama.as_ref().filter(|_| place.enabled) {
            let name = panorama.file_name().unwrap_or_default().to_string_lossy();
            if rows.button(ui, "panorama", "Your own picture", &name, Weight::Plain, "Remove", true) {
                act.push(configure("panorama", (), |c, ()| c.environment.panorama = None));
            }
        }
        if place.enabled {
            let now = Some(place.background.as_str()).filter(|_| place.panorama.is_none());
            if let Some(name) = backgrounds::choice(ui, rows, now) {
                act.push(configure("background", name, |c, name| (c.environment.panorama, c.environment.background) = (None, name.to_owned())));
            }
        }
    });
    if place.enabled {
        note(ui, "Add your own picture in the OpenVRX app on the PC");
    }
    match seen {
        0 => group(ui, "", |ui, rows| backgrounds::size(ui, rows, state, act)),
        3 => group(ui, "Colors", |ui, rows| {
            let names = PLACES.map(|(name, _)| name);
            let selected = PLACES.iter().position(|(_, colors)| *colors == colors_of(place));
            if let Some(index) = rows.choice(ui, "time", "Preset", "", &names, selected) {
                act.push(configure("time", PLACES[index].1, |c, [horizon, ground, grid]| {
                    let e = &mut c.environment;
                    (e.horizon, e.ground, e.grid) = (HexColor(horizon), HexColor(ground), HexColor(grid));
                }));
            }
            switch!(ui, rows, state, act, "grid", "Grid on the floor", "", environment.floor_grid);
            rows.fold(ui, "surroundings-colors", "Each color", "", false, |ui, rows| colors(ui, rows, act));
        }),
        _ => {}
    }
}

/// Colours the boundary, its parts and the devices' models can be seen in.
const WALLS: [[u8; 3]; 6] = [[0xAC, 0xD1, 0xE9], [0x62, 0xC8, 0xA0], [0xEE, 0xC8, 0x34], [0xE8, 0x8A, 0x4A], [0xD5, 0x61, 0x5C], [0xFF, 0xFF, 0xFF]];

/// The colours of [`WALLS`] to draw, and which of them `shown` is.
fn wall_colors(shown: HexColor) -> ([Color32; 6], Option<usize>) {
    (WALLS.map(|[r, g, b]| Color32::from_rgb(r, g, b)), WALLS.iter().position(|c| *c == shown.0))
}

/// How loud Windows' output and microphone are, and which devices are the
/// headset's.
fn sound(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    group(ui, "Volume", |ui, rows| {
        volume(ui, rows, state, Direction::Output, act);
        volume(ui, rows, state, Direction::Input, act);
    });
    group(ui, "", |ui, rows| {
        let audio = &state.config.audio;
        switch!(ui, rows, state, act, "dashboard-sounds", "Dashboard sounds", "", audio.dashboard_sounds);
        if audio.dashboard_sounds {
            let (value, span) = (audio.dashboard_volume, Span::new(0.0, 1.0, 0.05));
            if let Some(value) = rows.slider(ui, VOLUME, "Dashboard volume", "", value, span, &percent(value)) {
                act.push(configure(VOLUME, value, |c, v| c.audio.dashboard_volume = v));
            }
        }
    });
    sound_devices(ui, state, act);
}

fn volume(ui: &mut Ui, rows: &mut Rows, state: &State, direction: Direction, act: &mut Vec<Action>) {
    let (endpoint, name, title, mute, none) = match direction {
        Direction::Output => (&state.sound.output, "sound-output", "Speakers", "Mute speakers", sound::NO_SPEAKERS),
        Direction::Input => (&state.sound.input, "sound-input", "Microphone", "Mute microphone", sound::NO_INPUT),
    };
    let Some(endpoint) = endpoint else {
        rows.value(ui, none, "");
        return;
    };
    let (text, span) = (percent(endpoint.level), Span::new(0.0, 1.0, 0.02));
    if let Some(level) = rows.slider(ui, name, title, &endpoint.name, endpoint.level, span, &text) {
        act.push(Action::Sound(SoundChange::Level(direction, level)));
    }
    if let Some(on) = rows.toggle(ui, &format!("{name}-mute"), mute, "", endpoint.muted) {
        act.push(Action::Sound(SoundChange::Mute(direction, on)));
    }
}

/// How the runtime's settings name a sound device: `Output:` or `Input:`
/// and Windows' name, as the app on the PC writes them.
fn device_id(direction: Direction, name: &str) -> String {
    match direction {
        Direction::Output => format!("Output:{name}"),
        Direction::Input => format!("Input:{name}"),
    }
}

/// Windows' name in a device's id.
fn device_name(id: &str) -> &str {
    id.strip_prefix("Output:").or_else(|| id.strip_prefix("Input:")).unwrap_or(id)
}

/// A list of sound devices to choose one of, the first being none in
/// particular, under a row that names the one that is chosen.
struct DeviceList {
    name: &'static str,
    title: &'static str,
    /// What no device in particular is called, and what it means.
    none: (&'static str, &'static str),
    direction: Direction,
}

impl DeviceList {
    /// Returns the id of the one that was clicked, empty for none.
    fn show(&self, ui: &mut Ui, rows: &mut Rows, names: &[String], chosen: &str) -> Option<String> {
        let Self { name, title, none: (none, detail), direction } = *self;
        let mut ids: Vec<(String, &str)> = names.iter().map(|n| (device_id(direction, n), "")).collect();
        // One that is gone is nothing to be found only by looking for it.
        let gone = !chosen.is_empty() && !ids.iter().any(|(id, _)| id == chosen);
        if gone {
            ids.push((chosen.to_owned(), "Not connected"));
        }
        let now = if chosen.is_empty() { none } else { device_name(chosen) };
        let mut clicked = None;
        rows.fold(ui, name, title, now, gone, |ui, rows| {
            if rows.pick(ui, &format!("{name}:none"), none, detail, chosen.is_empty()) {
                clicked = Some(String::new());
            }
            for (index, (id, detail)) in ids.into_iter().enumerate() {
                if rows.pick(ui, &format!("{name}:{index}"), device_name(&id), detail, id == chosen) {
                    clicked = Some(id);
                }
            }
        });
        clicked
    }
}

/// Which devices are the headset's, and what happens when it comes and goes.
fn sound_devices(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let audio = &state.config.audio;
    let automatic = ("Automatic", "The headset's own, if it has any");
    let list = |name, title, none, direction| DeviceList { name, title, none, direction };
    group(ui, "Headset sound", |ui, rows| {
        let speakers = list("audio-output", "Headset speakers", automatic, Direction::Output);
        if let Some(id) = speakers.show(ui, rows, &state.sound.outputs, &audio.output_device) {
            act.push(configure("audio-output", id, |c, v| c.audio.output_device = v));
        }
        let microphone = list("audio-input", "Headset microphone", automatic, Direction::Input);
        if let Some(id) = microphone.show(ui, rows, &state.sound.inputs, &audio.input_device) {
            act.push(configure("audio-input", id, |c, v| c.audio.input_device = v));
        }
        let detail = "When the headset is turned on";
        switch!(ui, rows, state, act, "audio-follow", "Switch to the headset", detail, audio.auto_switch);
        let detail = "When the headset is turned off";
        switch!(ui, rows, state, act, "audio-restore", "Switch back afterwards", detail, audio.restore_on_exit);
        if !sound::CAN_MIRROR {
            rows.value(ui, "Also play on the PC", "Not here on Linux yet");
            return;
        }
        switch!(ui, rows, state, act, "audio-mirror", "Also play on the PC", "", audio.mirror_to_desktop);
        if audio.mirror_to_desktop {
            let mirror = list("audio-mirror-device", "Play on", ("The ones used before", ""), Direction::Output);
            if let Some(id) = mirror.show(ui, rows, &state.sound.outputs, &audio.mirror_device) {
                act.push(configure("audio-mirror-device", id, |c, v| c.audio.mirror_device = v));
            }
        }
    });
}

/// The headset's camera: whether it can be shown, and how.
fn camera(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let status = state.camera.as_ref();
    let present = status.is_some_and(|s| s.present);
    let config = &state.config.camera;
    group(ui, "Headset camera", |ui, rows| {
        let shown = status.is_some_and(|s| s.shown);
        let usable = present && config.enabled;
        let detail = match status {
            None => "One moment…".to_owned(),
            Some(s) if !s.present => s.problem.clone().unwrap_or_else(|| "This headset has no camera to show".to_owned()),
            Some(s) => match (&s.problem, s.streaming) {
                (Some(problem), _) => problem.clone(),
                (None, true) => format!("{:.0} pictures a second", s.rate),
                (None, false) if !config.enabled => "The camera is off".to_owned(),
                (None, false) => String::new(),
            },
        };
        let label = if shown { "Hide" } else { "Show" };
        if rows.button(ui, "camera-show", "Room view", &detail, Weight::Main, label, usable) {
            act.push(Action::ShowCamera(!shown));
        }
        switch!(ui, rows, state, act, "camera-enabled", "Use the camera", "", camera.enabled);
        let detail = "Of the system button";
        switch!(ui, rows, state, act, "camera-double", "Show with a double-click", detail, camera.double_click);
        switch!(ui, rows, state, act, "camera-dashboard", "Behind the dashboard", "", camera.in_dashboard);
        switch!(ui, rows, state, act, "camera-boundary", "Near the boundary", "", camera.near_boundary);
    });
    group(ui, "Look", |ui, rows| {
        let views = [CameraView::Full, CameraView::Panel];
        let selected = views.iter().position(|v| *v == config.view);
        if let Some(index) = rows.choice(ui, "camera-view", "View", "", &["All around", "On a screen"], selected) {
            act.push(configure("camera-view", views[index], |c, v| c.camera.view = v));
        }
        if config.view == CameraView::Full {
            let chosen = config.room_distance != 0.0;
            let detail = "How far away your walls and things are";
            if let Some(index) = rows.choice(ui, "camera-room", "Room distance", detail, &["Automatic", "Chosen"], Some(usize::from(chosen))) {
                let distance = if index == 1 { USUAL_ROOM_DISTANCE } else { 0.0 };
                act.push(configure("camera-room", distance, |c, v| c.camera.room_distance = v));
            }
            if chosen {
                number!(ui, rows, state, act, "camera-walls", "Distance", "Change it until things look right", camera.room_distance, span(ROOM_DISTANCE_RANGE, 0.1), metres);
            }
        } else {
            number!(ui, rows, state, act, "camera-distance", "Screen distance", "", camera.panel_distance, span(PANEL_DISTANCE_RANGE, 0.05), metres);
            number!(ui, rows, state, act, "camera-width", "Screen width", "", camera.panel_width, span(PANEL_WIDTH_RANGE, 0.05), metres);
            switch!(ui, rows, state, act, "camera-follows", "Screen follows your head", "", camera.panel_follows_head);
        }
        let detail = "Lower lets the game show through";
        number!(ui, rows, state, act, "camera-opacity", "Opacity", detail, camera.opacity, span(CAMERA_OPACITY, 0.05), percent);
        rows.fold(ui, "camera", "More", "", false, |ui, rows| {
            number!(ui, rows, state, act, "camera-brightness", "Brightness", "", camera.brightness, span(CAMERA_BRIGHTNESS, 0.05), percent);
            number!(ui, rows, state, act, "camera-contrast", "Contrast", "", camera.contrast, span(CONTRAST_RANGE, 0.05), percent);
            number!(ui, rows, state, act, "camera-color", "Color", "0 % is black and white", camera.saturation, span(SATURATION_RANGE, 0.05), percent);
            switch!(ui, rows, state, act, "camera-exposure", "Automatic exposure", "Adjusts to the light in the room", camera.auto_exposure);
            let rates: Vec<u32> = std::iter::once(0).chain(FRAME_RATES).collect();
            let names: Vec<String> = rates.iter().map(|r| if *r == 0 { "Auto".to_owned() } else { format!("{r} Hz") }).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let selected = rates.iter().position(|r| *r == config.frame_rate);
            if let Some(index) = rows.choice(ui, "camera-rate", "Frame rate", "Some cameras keep their own", &names, selected) {
                act.push(configure("camera-rate", rates[index], |c, v| c.camera.frame_rate = v));
            }
            let eyes = [CameraEyes::Both, CameraEyes::Left, CameraEyes::Right];
            let selected = eyes.iter().position(|e| *e == config.eyes);
            let names = ["Both", "Left", "Right"];
            if let Some(index) = rows.choice(ui, "camera-eyes", "Eyes", "For headsets with two cameras", &names, selected) {
                act.push(configure("camera-eyes", eyes[index], |c, v| c.camera.eyes = v));
            }
        });
    });
}

fn status(ui: &mut Ui, state: &State) {
    let compositor = &state.compositor;
    group(ui, "", |ui, rows| {
        let headset = state.device(Role::Headset).map_or("Not connected", |d| &d.model);
        rows.value(ui, "Headset", headset);
        if let Some(problem) = &compositor.problem {
            rows.value(ui, "Problem", problem);
        }
        if compositor.refresh_hz > 0.0 {
            rows.value(ui, "Refresh rate", &format!("{:.1} Hz", compositor.refresh_hz));
            rows.value(ui, "Resolution", &pixels(compositor.render_size, 1.0));
        }
        if !compositor.output.is_empty() {
            rows.value(ui, "Picture goes to", &compositor.output);
        }
        if !compositor.adapter.is_empty() {
            rows.value(ui, "Graphics card", &compositor.adapter);
        }
    });
    if state.refreshes.len() > 1 {
        timing(ui, state);
    }
}

/// How long the last pictures took.
fn timing(ui: &mut Ui, state: &State) {
    let p = palette();
    let refreshes = &state.refreshes;
    let mean = |of: fn(&RefreshTiming) -> f32| refreshes.iter().map(of).sum::<f32>() / refreshes.len() as f32;
    let app: Vec<f32> = refreshes.iter().map(|r| r.app_gpu_ms.max(r.app_cpu_ms)).collect();
    let own: Vec<f32> = refreshes.iter().map(|r| r.compositor_gpu_ms).collect();
    let missed: u32 = refreshes.iter().map(|r| r.missed).sum();
    let repeated = refreshes.iter().filter(|r| r.session != 0 && !r.fresh).count();
    let budget = if state.compositor.refresh_hz > 0.0 { 1000.0 / state.compositor.refresh_hz } else { 11.1 };
    group(ui, "Frame times", |ui, rows| {
        let rect = rows.next(ui, 168.0).shrink2(vec2(PAD, 16.0));
        let words = pos2(rect.left(), rect.top());
        let rect = rect.with_min_y(rect.top() + 24.0);
        let top = (budget * 1.6).max(app.iter().copied().fold(0.0, f32::max).min(budget * 4.0));
        drawn::paint_series(ui.painter(), rect, &app, (0.0, top), p.accent, true);
        drawn::paint_series(ui.painter(), rect, &own, (0.0, top), p.warm, false);
        let y = rect.bottom() - rect.height() * budget / top;
        let ends = [pos2(rect.left(), y), pos2(rect.right(), y)];
        ui.painter().add(egui::Shape::dashed_line(&ends, egui::Stroke::new(1.0, p.text_faint), 6.0, 5.0));
        let label = format!("Smooth while it stays below the dashed line, {budget:.1} ms");
        line(ui, words, Align2::LEFT_TOP, &label, font::regular(HELP), p.text_dim, rect.width());
        let application = format!("{:.1} ms CPU, {:.1} ms GPU", mean(|r| r.app_cpu_ms), mean(|r| r.app_gpu_ms));
        rows.value(ui, "Game", &application);
        rows.value(ui, "OpenVRX", &format!("{:.1} ms GPU", mean(|r| r.compositor_gpu_ms)));
        rows.value(ui, "Late frames", &format!("{} of {}", repeated + missed as usize, refreshes.len() + missed as usize));
    });
}

#[cfg(test)]
mod tests;
