//! Bluetooth: what OpenVRX does with this PC's Bluetooth, which is waking
//! base stations and putting them to rest (`power.base_stations`), and the
//! base stations it heard.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::BaseStationPower as Mode;

use super::PageCtx;
use crate::app::AppAction;
use crate::windows::WindowKind;

/// Whether base stations are turned on and off by themselves.  `rest`: how they
/// are put to rest when the user turns that on.
pub(super) fn managed(ui: &mut Ui, power: &mut Mode, rest: Mode) {
    let mut managed = *power != Mode::Manual;
    let help = "On while a headset tracked by them is in use, at rest when OpenVRX ends";
    widgets::setting_row(ui, "Turn base stations on and off", help, |ui| widgets::toggle(ui, &mut managed));
    match (managed, *power) {
        (true, Mode::Manual) => *power = rest,
        (false, _) => *power = Mode::Manual,
        _ => {}
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let (backend, now, connected) = (ctx.backend, ctx.now, ctx.model.connected());
    ctx.state.tools.stations.poll(backend, connected, now);
    if connected {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }

    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::BLUETOOTH, "This PC's Bluetooth", Some("Base stations are reached over it; they need no pairing"), |_| {});
        ui.add_space(4.0);
        let (text, tone) = match ctx.state.tools.stations.bluetooth() {
            _ if !connected => ("Shown while the runtime runs".to_owned(), Tone::Neutral),
            None => ("Asking the runtime…".to_owned(), Tone::Neutral),
            Some(None) => ("Ready".to_owned(), Tone::Ok),
            Some(Some(problem)) => (capital(problem), Tone::Warn),
        };
        widgets::setting_row(ui, "State", if cfg!(windows) { "Windows' Bluetooth, as the runtime finds it" } else { "The PC's Bluetooth, as the runtime finds it" }, |ui| widgets::pill(ui, &text, tone));
    });
    ui.add_space(10.0);

    if let Some(mut config) = ctx.config() {
        let before = config.power.base_stations;
        widgets::card(ui, |ui| {
            widgets::card_header(ui, icons::LIGHTHOUSE, "Base station power management", None, |_| {});
            ui.add_space(4.0);
            managed(ui, &mut config.power.base_stations, ctx.state.base_stations_rest);
            if config.power.base_stations != Mode::Manual {
                let help = "Standby keeps them ready to start at once; base stations 1.0 have none and sleep";
                widgets::setting_row(ui, "When OpenVRX ends", help, |ui| {
                    widgets::chips(ui, "bluetooth-rest", &mut config.power.base_stations, &[(Mode::Sleep, "Sleep"), (Mode::Standby, "Standby")]);
                });
            }
        });
        if config.power.base_stations != before {
            ctx.set_config(config);
        }
        ui.add_space(10.0);
    }

    widgets::card(ui, |ui| {
        let stations = &mut ctx.state.tools.stations;
        widgets::card_header(ui, icons::LIGHTHOUSE, "Base stations", Some("Those the headset sees and those heard over Bluetooth"), |ui| {
            if connected {
                stations.header(ui, backend, now);
            }
        });
        ui.add_space(4.0);
        if !connected {
            ui.label(RichText::new("Shown while the runtime runs.").color(p.text_dim));
            return;
        }
        stations.list(ui, backend, now, false);
        ui.add_space(4.0);
        if ui.add(Btn::secondary("Base station settings").icon(icons::SLIDERS)).clicked() {
            ctx.actions.push(AppAction::Open(WindowKind::BaseStations));
        }
    });
}

/// A sentence starts with a capital.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}
