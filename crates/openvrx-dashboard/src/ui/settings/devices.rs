//! The devices, what they may do, when they are turned off, and how their
//! models look in the headset: the app's Devices page, and the device
//! models of its Personalize page, which are the runtime's settings too.
//! Devices show their drivers' own icons, in the colors chosen in the app's
//! Personalize; controllers and trackers can be
//! turned off where their drivers can do it, and the headset shows its IPD.

use egui::{pos2, vec2, Align2, Rect, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_config::models::{MODEL_OPACITY_RANGE, MODEL_REFLECTIONS_RANGE, MODEL_TINT_RANGE};
use openvrx_config::power::{HEADSET_IDLE_RANGE, IDLE_OFF_RANGE, STICK_DEADZONE_RANGE};
use openvrx_config::{BaseStationPower, HexColor};

use super::{configure, group, line, percent, span, wall_colors, widgets, Rows, Span, Weight, HELP, TITLE, WALLS};
use crate::state::{Action, Device, Picture, Role, State};
use crate::ui::header::{battery_color, battery_icon};

/// When OpenVRX may end by itself, in minutes, as the app offers it.
const EXITS: [(f32, &str); 6] = [(0.0, "Never"), (5.0, "5 min"), (15.0, "15 min"), (30.0, "30 min"), (60.0, "1 h"), (120.0, "2 h")];
/// What the controllers' idle time starts at when it is switched on.
const IDLE_MINUTES: f32 = 5.0;
/// What the headset's idle time starts at when it is switched on.
const IDLE_SECONDS: f32 = 60.0;

/// A time in seconds, in words short enough for the end of a slider.
fn seconds(value: f32) -> String {
    let value = value.round() as u32;
    match (value / 60, value % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m}:{s:02} min"),
    }
}

pub(super) fn devices(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    if state.devices.is_empty() {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 200.0));
        widgets::empty(ui, rect, icons::GAME_CONTROLLER, "No devices", "Switch on your controllers to see them here.");
    } else {
        group(ui, "", |ui, rows| {
            for device in &state.devices {
                let rect = rows.next(ui, 72.0);
                show_device(ui, rect, device, state, act);
            }
        });
    }
    power(ui, state, act);
    models(ui, state, act);
}

fn show_device(ui: &Ui, rect: Rect, device: &Device, state: &State, act: &mut Vec<Action>) {
    let p = palette();
    let glyph = match device.role {
        Role::Headset => icons::VIRTUAL_REALITY,
        Role::Left | Role::Right | Role::Controller => icons::GAME_CONTROLLER,
        Role::Tracker => icons::MAP_PIN,
        Role::Station => icons::BROADCAST,
    };
    let y = rect.center().y;
    // Its driver's own icon; a glyph where the driver has none.
    let place = Rect::from_center_size(pos2(rect.left() + 34.0, y), vec2(40.0, 40.0));
    match state.device_icons.get(&device.id) {
        Some(Picture::Ready { texture, .. }) => {
            let size = texture.size_vec2();
            let scale = (place.width() / size.x).min(place.height() / size.y);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), Rect::from_center_size(place.center(), size * scale), uv, egui::Color32::WHITE);
        }
        Some(Picture::Loading) => {}
        Some(Picture::Missing) | None => {
            let color = if device.connected { state.icon_colors(&p).glyph(device.icon.state, device.role.color(&p), &state.icon_skin.own(device.icon.kind, &device.serial)) } else { p.text_faint };
            widgets::icon(ui, place.center(), glyph, 28.0, color);
        }
    }
    let found = match () {
        _ if !device.connected => "Switched off",
        _ if device.tracked => "Tracked",
        _ => "Not tracked",
    };
    let mut right = rect.right() - 18.0;
    let hands_or_trackers = !matches!(device.role, Role::Headset | Role::Station);
    if device.connected && hands_or_trackers {
        let place = Rect::from_center_size(pos2(right - 40.0, y), vec2(80.0, 38.0));
        if widgets::button(ui, place, &format!("find:{}", device.id), Weight::Plain, "", "Find", true) {
            act.push(Action::Identify(device.id));
        }
    }
    right -= 80.0 + 22.0;
    // Turning off, as SteamVR's menu offers it: only where the driver can.
    let turning = state.turning_off.is_turning(device.id);
    if device.connected && hands_or_trackers {
        // Ten points left of "Find".
        let place = Rect::from_center_size(pos2(right - 7.0, y), vec2(38.0, 38.0));
        let possible = device.can_power_off && !turning;
        if widgets::icon_button(ui, place, &format!("turn-off:{}", device.id), icons::POWER, false, possible) {
            act.push(Action::TurnOff(device.id));
        }
        right -= 38.0 + 12.0;
    }
    if let Some(level) = device.battery.filter(|_| device.connected) {
        let color = battery_color(device);
        let text = line(ui, pos2(right, y), Align2::RIGHT_CENTER, &percent(level), font::semibold(TITLE), color, 70.0);
        widgets::icon(ui, pos2(text.left() - 18.0, y), battery_icon(device), 25.0, color);
    }
    right -= 90.0;
    let left = rect.left() + 66.0;
    let name = if device.model.is_empty() { device.role.name() } else { &device.model };
    line(ui, pos2(left, y - 10.0), Align2::LEFT_CENTER, name, font::regular(TITLE), p.text_strong, right - left);
    let mut detail = format!("{} · {found}", device.role.name());
    if let Some(ipd) = device.ipd.filter(|_| device.role == Role::Headset) {
        detail += &format!(" · IPD {:.1} mm", ipd * 1000.0);
    } else if turning {
        detail += " · Turning off";
    } else if device.connected && hands_or_trackers && !device.can_power_off {
        detail += " · Can't be turned off here";
    }
    line(ui, pos2(left, y + 11.0), Align2::LEFT_CENTER, &detail, font::regular(HELP), p.text_dim, right - left);
}

/// SteamVR's power settings, and the controllers' vibration.
fn power(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let power = &state.config.power;
    group(ui, "Power", |ui, rows| {
        switch!(ui, rows, state, act, "power-exit-off", "Turn devices off on exit", "", power.turn_off_on_exit);
        let idle = power.idle_off_minutes;
        if let Some(on) = rows.toggle(ui, "power-idle-on", "Turn unused devices off", "Controllers and trackers", idle > 0.0) {
            act.push(configure("power-idle", if on { IDLE_MINUTES } else { 0.0 }, |c, v| c.power.idle_off_minutes = v));
        }
        if idle > 0.0 {
            let minutes = Span::new(1.0, *IDLE_OFF_RANGE.end(), 1.0);
            if let Some(value) = rows.slider(ui, "power-idle", "After", "", idle, minutes, &format!("{idle:.0} min")) {
                act.push(configure("power-idle", value, |c, v| c.power.idle_off_minutes = v));
            }
            let detail = "Body trackers often stand still in games";
            switch!(ui, rows, state, act, "power-idle-games", "Only while no game runs", detail, power.idle_off_without_app_only);
        }
        let modes = [BaseStationPower::Manual, BaseStationPower::Sleep, BaseStationPower::Standby];
        let selected = modes.iter().position(|mode| *mode == power.base_stations);
        let detail = "When not in use";
        if let Some(index) = rows.choice(ui, "base-stations", "Base stations", detail, &["By hand", "Sleep", "Standby"], selected) {
            act.push(configure("base-stations", modes[index], |c, v| c.power.base_stations = v));
        }
        rows.fold(ui, "power", "More", "", false, |ui, rows| rare_power(ui, rows, state, act));
    });
    group(ui, "Controllers", |ui, rows| {
        switch!(ui, rows, state, act, "haptics", "Vibration", "", controllers.haptics);
        let detail = "Raise it if a stick drifts";
        number!(ui, rows, state, act, "stick-deadzone", "Thumbstick dead zone", detail, controllers.stick_deadzone, span(STICK_DEADZONE_RANGE, 0.01), percent);
    });
}

/// When VR pauses and ends by itself.
fn rare_power(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let power = &state.config.power;
    let still = power.headset_idle_seconds;
    if let Some(on) = rows.toggle(ui, "power-headset-on", "Pause when the headset lies still", "", still > 0.0) {
        act.push(configure("power-headset", if on { IDLE_SECONDS } else { 0.0 }, |c, v| c.power.headset_idle_seconds = v));
    }
    if still > 0.0 {
        let time = Span { min: 10.0, max: *HEADSET_IDLE_RANGE.end(), step: 1.0, logarithmic: true };
        if let Some(value) = rows.slider(ui, "power-headset", "Pause after", "", still, time, &seconds(still)) {
            act.push(configure("power-headset", value, |c, v| c.power.headset_idle_seconds = v));
        }
    }
    switch!(ui, rows, state, act, "power-locked", "Pause when the PC is locked", "", power.pause_when_locked);
    let exit = power.exit_after_minutes;
    let selected = EXITS.iter().position(|(minutes, _)| *minutes == exit);
    // A number written on the PC stays until another is chosen.
    let detail = if selected.is_none() { format!("After {exit:.0} min now") } else { String::new() };
    if let Some(index) = rows.choice(ui, "power-exit", "Close OpenVRX when unused", &detail, &EXITS.map(|(_, name)| name), selected) {
        act.push(configure("power-exit", EXITS[index].0, |c, v| c.power.exit_after_minutes = v));
    }
}

/// Which models of the drivers are drawn, and how.
fn models(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let models = &state.config.device_models;
    group(ui, "", |ui, rows| {
        rows.fold(ui, "models", "Devices you see in VR", "", false, |ui, rows| {
            switch!(ui, rows, state, act, "models-controllers", "Controllers", "", device_models.controllers);
            switch!(ui, rows, state, act, "models-trackers", "Trackers", "", device_models.trackers);
            switch!(ui, rows, state, act, "models-stations", "Base stations", "", device_models.base_stations);
            switch!(ui, rows, state, act, "models-other", "Other devices", "", device_models.other);
            number!(ui, rows, state, act, "models-opacity", "Opacity", "", device_models.opacity, span(MODEL_OPACITY_RANGE, 0.05), percent);
            let (colors, selected) = wall_colors(models.tint);
            if let Some(index) = rows.colors(ui, "models-tint", "Tint", "", &colors, selected) {
                act.push(configure("models-tint", WALLS[index], |c, v| c.device_models.tint = HexColor(v)));
            }
            let strength = span(MODEL_TINT_RANGE, 0.05);
            number!(ui, rows, state, act, "models-strength", "Tint strength", "0 % shows no tint", device_models.tint_strength, strength, percent);
            let span = span(MODEL_REFLECTIONS_RANGE, 0.05);
            number!(ui, rows, state, act, "models-reflections", "Reflections", "", device_models.reflections, span, percent);
        });
    });
}
