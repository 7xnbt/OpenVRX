//! SteamVR's power settings, the controllers' vibration and the dead zone of
//! their thumbsticks.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets;
use openvrx_config::power::{PowerConfig, HEADSET_IDLE_RANGE, IDLE_OFF_RANGE, STICK_DEADZONE_RANGE};

use super::PageCtx;

/// When controllers and trackers are turned off.
pub(super) fn devices_off(ui: &mut Ui, power: &mut PowerConfig) {
    widgets::setting_row(ui, "Turn devices off on exit", "Controllers and trackers, when VR stops", |ui| {
        widgets::toggle(ui, &mut power.turn_off_on_exit);
    });
    let mut idle_off = power.idle_off_minutes > 0.0;
    widgets::setting_row(ui, "Turn unused devices off", "Controllers and trackers that lie still", |ui| {
        widgets::toggle(ui, &mut idle_off);
    });
    match (idle_off, power.idle_off_minutes > 0.0) {
        (true, false) => power.idle_off_minutes = 5.0,
        (false, true) => power.idle_off_minutes = 0.0,
        _ => {}
    }
    if idle_off {
        widgets::setting_row(ui, "After", "", |ui| {
            ui.add(widgets::slider(&mut power.idle_off_minutes, 1.0..=*IDLE_OFF_RANGE.end()).suffix(" min").decimals(0));
        });
        widgets::setting_row(ui, "Only while no game runs", "Trackers you wear can be still for long in a game", |ui| {
            widgets::toggle(ui, &mut power.idle_off_without_app_only);
        });
    }
}

/// The cards about power and about controllers.  Changes apply at once.
pub fn cards(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(mut config) = ctx.config() else { return };
    let before = (config.power.clone(), config.controllers.clone());
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::POWER, "Power", None, |_| {});
        devices_off(ui, &mut config.power);
        widgets::more(ui, "devices-power", |ui| pauses(ui, &mut config.power));
    });
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::GAME_CONTROLLER, "Controllers", None, |_| {});
        widgets::setting_row(ui, "Vibration", "", |ui| widgets::toggle(ui, &mut config.controllers.haptics));
        widgets::setting_row(ui, "Thumbstick dead zone", "Raise it when a thumbstick drifts", |ui| {
            ui.add(widgets::slider(&mut config.controllers.stick_deadzone, STICK_DEADZONE_RANGE).percent().step_by(0.01));
        });
    });
    if (config.power.clone(), config.controllers.clone()) != before {
        ctx.set_config(config);
    }
}

/// When games pause by themselves, and OpenVRX closes.
fn pauses(ui: &mut Ui, power: &mut PowerConfig) {
    let mut headset_idle = power.headset_idle_seconds > 0.0;
    widgets::setting_row(ui, "Pause when the headset lies still", "For headsets that can't tell when they are taken off", |ui| {
        widgets::toggle(ui, &mut headset_idle)
    });
    match (headset_idle, power.headset_idle_seconds > 0.0) {
        (true, false) => power.headset_idle_seconds = 60.0,
        (false, true) => power.headset_idle_seconds = 0.0,
        _ => {}
    }
    if headset_idle {
        widgets::setting_row(ui, "Pause after", "", |ui| {
            ui.add(widgets::slider(&mut power.headset_idle_seconds, 10.0..=*HEADSET_IDLE_RANGE.end()).suffix(" s").decimals(0).logarithmic());
        });
    }
    widgets::setting_row(ui, "Pause when the PC is locked", "", |ui| widgets::toggle(ui, &mut power.pause_when_locked));
    widgets::setting_row(ui, "Close OpenVRX when unused", "When no game runs and the headset lies still", |ui| {
        let mut minutes = vec![
            (0.0, "Never"),
            (5.0, "After 5 min"),
            (15.0, "After 15 min"),
            (30.0, "After 30 min"),
            (60.0, "After 1 h"),
            (120.0, "After 2 h"),
        ];
        // A number typed into the file stays until another is chosen.
        let typed = format!("After {:.0} min", power.exit_after_minutes);
        if !minutes.iter().any(|(value, _)| *value == power.exit_after_minutes) {
            minutes.push((power.exit_after_minutes, &typed));
        }
        widgets::dropdown(ui, "exit-after", &mut power.exit_after_minutes, &minutes);
    });
}
