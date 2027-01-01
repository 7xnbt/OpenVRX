//! General: what people change most.  The lines are those of the pages that
//! have the rest of it.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::RuntimeConfig;
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::{headset_tracking, HeadsetTracking};

use super::{bluetooth, display, personalize, power, startup, two_columns, updates, PageCtx};
use crate::app::{AppAction, RuntimeView, WindowKind};
use crate::backend::Command;
use crate::menu::NO_HEADSET;
use crate::model::Model;

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let prefs = ctx.prefs.clone();
    // The last one stays known when the runtime ends.
    let mut config = ctx.config().filter(|_| ctx.model.connected());
    let before = config.clone();
    two_columns(
        ui,
        0.5,
        &mut (&mut *ctx, &mut config),
        |ui, (ctx, config)| {
            match config {
                Some(config) => {
                    picture_card(ui, ctx.model, config);
                    play_area_card(ui, ctx);
                }
                None => without_runtime(ui, ctx),
            }
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::ROCKET_LAUNCH, "Starting", None, |_| {});
                startup::starting(ui, ctx);
            });
        },
        |ui, (ctx, config)| {
            if let Some(config) = config {
                widgets::card(ui, |ui| {
                    widgets::card_header(ui, icons::POWER, "Power", None, |_| {});
                    bluetooth::managed(ui, &mut config.power.base_stations, ctx.state.base_stations_rest);
                    power::devices_off(ui, &mut config.power);
                });
            }
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::PALETTE, "Appearance", None, |_| {});
                personalize::lines(ui, ctx);
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::DOWNLOAD_SIMPLE, "Updates", None, |_| {});
                updates::rows(ui, ctx);
            });
        },
    );
    if let Some(config) = config.filter(|config| before.as_ref() != Some(config)) {
        ctx.set_config(config);
    }
    if *ctx.prefs != prefs {
        ctx.actions.push(AppAction::SavePrefs);
    }
}

/// What stands in place of the settings that only the runtime has.
fn without_runtime(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let (title, help) = match ctx.view {
        _ if ctx.model.connected() => ("One moment…", ctx.model.config_error.as_deref().unwrap_or_default()),
        RuntimeView::Starting => ("Starting VR…", ""),
        RuntimeView::Stopping => ("Stopping VR…", ""),
        _ => ("VR isn't running", "Start it to see all settings"),
    };
    widgets::card(ui, |ui| {
        widgets::setting_row(ui, title, help, |ui| {
            if ctx.view == RuntimeView::Stopped && !ctx.model.connected() {
                if ui.add(Btn::primary("Start").icon(icons::PLAY)).clicked() {
                    ctx.actions.push(AppAction::StartRuntime);
                }
            } else {
                widgets::spinner(ui, 18.0);
            }
        });
    });
}

fn picture_card(ui: &mut Ui, model: &Model, config: &mut RuntimeConfig) {
    let compositor = &mut config.compositor;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::MONITOR, "Picture", None, |_| {});
        display::refresh_rate_row(ui, model, &mut compositor.forced_refresh_hz);
        display::render_scale_row(ui, model, &mut compositor.render_scale);
        display::smoothing_row(ui, compositor);
    });
}

fn play_area_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let model = ctx.model;
    let itself = headset_tracking(&model.devices) == HeadsetTracking::Itself;
    let state = match &model.room {
        None => model.room_error.clone().unwrap_or_else(|| "One moment…".into()),
        Some(room) if room.has_play_area() => format!("{} · {}", room.kind_name(), room.shape_text()),
        Some(_) if itself => "The headset has its own".into(),
        Some(room) => room.kind_name().into(),
    };
    let tracked = model.devices.iter().any(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.pose.result.is_valid());
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::BOUNDING_BOX, "Play area", None, |_| {});
        widgets::setting_row(ui, &state, "", |ui| {
            widgets::control_line(ui, |ui| {
                if ui.add(Btn::secondary("Set up").icon(icons::FOOTPRINTS)).clicked() {
                    ctx.actions.push(AppAction::Open(WindowKind::RoomSetup));
                }
                let recenter = ui.add_enabled(tracked, Btn::secondary("Recenter").icon(icons::CROSSHAIR));
                let help = "Resets the seated position: in seated games, forward is where the headset faces now";
                if recenter.on_hover_text(help).on_disabled_hover_text(NO_HEADSET).clicked() {
                    ctx.actions.push(AppAction::Send(Command::ResetSeated));
                }
            });
        });
    });
}

#[cfg(test)]
mod tests;
