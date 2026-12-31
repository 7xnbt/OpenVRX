//! SteamVR's power settings, the controllers' vibration and the dead zone of
//! their thumbsticks.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets;
use openvrx_config::power::{PowerConfig, HEADSET_IDLE_RANGE, IDLE_OFF_RANGE, STICK_DEADZONE_RANGE};

use super::PageCtx;

/// When controllers and trackers are turned off.
pub(super) fn devices_off(ui: &mut Ui, power: &mut PowerConfig) {
    widgets::setting_row(ui, "Turn devices off when OpenVRX ends", "Drivers are asked to put their devices to sleep", |ui| {
        widgets::toggle(ui, &mut power.turn_off_on_exit);
    });
    let mut idle_off = power.idle_off_minutes > 0.0;
    widgets::setting_row(ui, "Turn unused devices off", "Controllers and trackers that neither move nor are touched", |ui| {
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
        widgets::setting_row(ui, "Only while no game runs", "Trackers on a body stand still a lot in games", |ui| {
            widgets::toggle(ui, &mut power.idle_off_without_app_only);
        });
    }
}

/// The card about power and vibration.  Changes apply at once.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(mut config) = ctx.config() else { return };
    let before = (config.power.clone(), config.controllers.clone());
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::POWER, "Power and vibration", Some("For controllers and trackers, and the headset"), |_| {});
        ui.add_space(4.0);
        let power = &mut config.power;
        devices_off(ui, power);
        let mut headset_idle = power.headset_idle_seconds > 0.0;
        let help = "Games pause as when it is taken off; for headsets without a sensor that tells";
        widgets::setting_row(ui, "Headset lying still counts as taken off", help, |ui| widgets::toggle(ui, &mut headset_idle));
        match (headset_idle, power.headset_idle_seconds > 0.0) {
            (true, false) => power.headset_idle_seconds = 60.0,
            (false, true) => power.headset_idle_seconds = 0.0,
            _ => {}
        }
        if headset_idle {
            widgets::setting_row(ui, "After", "", |ui| {
                ui.add(widgets::slider(&mut power.headset_idle_seconds, 10.0..=*HEADSET_IDLE_RANGE.end()).suffix(" s").decimals(0).logarithmic());
            });
        }
        let help = "On while a headset tracked by them is in use, at rest when OpenVRX ends. Base stations 1.0 have no standby and sleep.";
        widgets::setting_row(ui, "Base stations", help, |ui| {
            use openvrx_config::BaseStationPower as Mode;
            widgets::chips(ui, "base-stations", &mut power.base_stations, &[(Mode::Manual, "By hand"), (Mode::Sleep, "Sleep"), (Mode::Standby, "Standby")]);
        });
        widgets::setting_row(ui, "Pause VR when the computer is locked", "Games pause as when the headset is taken off", |ui| {
            widgets::toggle(ui, &mut power.pause_when_locked);
        });
        let help = "After no game has run and the headset hasn't moved for this long";
        widgets::setting_row(ui, "Exit OpenVRX", help, |ui| {
            let minutes = [(0.0, "Never"), (5.0, "5 min"), (15.0, "15 min"), (30.0, "30 min"), (60.0, "1 h"), (120.0, "2 h")];
            if !minutes.iter().any(|(value, _)| *value == power.exit_after_minutes) {
                // A number typed into the file stays until another is chosen.
                ui.label(format!("{:.0} min", power.exit_after_minutes));
            }
            widgets::chips(ui, "exit-after", &mut power.exit_after_minutes, &minutes);
        });
        widgets::setting_row(ui, "Vibration", "Off: games can't make the controllers vibrate", |ui| {
            widgets::toggle(ui, &mut config.controllers.haptics);
        });
        let help = "Thumbsticks that don't rest at the middle any more: within this, they count as at rest";
        widgets::setting_row(ui, "Thumbstick dead zone", help, |ui| {
            ui.add(widgets::slider(&mut config.controllers.stick_deadzone, STICK_DEADZONE_RANGE).percent().step_by(0.01));
        });
    });
    if (config.power.clone(), config.controllers.clone()) != before {
        ctx.set_config(config);
    }
}
