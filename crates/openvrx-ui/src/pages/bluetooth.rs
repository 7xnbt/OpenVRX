//! Base stations: waking them over this PC's Bluetooth and putting them to
//! rest (`power.base_stations`), and those that were found.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::BaseStationPower as Mode;

use super::PageCtx;
use crate::app::AppAction;
use crate::windows::WindowKind;

/// Whether base stations are turned on and off by themselves.  `rest`: how they
/// are put to rest when the user turns that on.
pub(super) fn managed(ui: &mut Ui, power: &mut Mode, rest: Mode) {
    let mut managed = *power != Mode::Manual;
    let help = "On while a headset needs them";
    widgets::setting_row(ui, "Turn base stations on and off", help, |ui| widgets::toggle(ui, &mut managed));
    match (managed, *power) {
        (true, Mode::Manual) => *power = rest,
        (false, _) => *power = Mode::Manual,
        _ => {}
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let (backend, now, connected) = (ctx.backend, ctx.now, ctx.model.connected());
    ctx.state.tools.stations.poll(backend, connected, now);
    if connected {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }

    widgets::card(ui, |ui| {
        let stations = &mut ctx.state.tools.stations;
        widgets::card_header(ui, icons::LIGHTHOUSE, "Base stations", None, |ui| {
            if connected {
                stations.header(ui, backend, now);
            }
        });
        if !connected {
            widgets::note(ui, "Shown while VR runs");
            return;
        }
        if let Some(Some(problem)) = stations.bluetooth() {
            widgets::callout(ui, icons::BLUETOOTH_X, Tone::Warn, &format!("This PC's Bluetooth can't be used: {}", capital(problem)));
        }
        stations.list(ui, backend, now, false);
        if ui.add(Btn::secondary("Base station settings").icon(icons::SLIDERS)).clicked() {
            ctx.actions.push(AppAction::Open(WindowKind::BaseStations));
        }
    });

    let Some(mut config) = ctx.config() else { return };
    let before = config.power.base_stations;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::POWER, "Power", None, |_| {});
        managed(ui, &mut config.power.base_stations, ctx.state.base_stations_rest);
        if config.power.base_stations != Mode::Manual {
            let hint = "Base stations 1.0 have no standby, so they sleep";
            widgets::setting_row_hint(ui, "When not in use", "Sleep saves more, standby is faster", hint, |ui| {
                widgets::segmented(ui, "bluetooth-rest", &mut config.power.base_stations, &[(Mode::Sleep, "Sleep"), (Mode::Standby, "Standby")]);
            });
        }
    });
    if config.power.base_stations != before {
        ctx.set_config(config);
    }
}

/// A sentence starts with a capital.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}
