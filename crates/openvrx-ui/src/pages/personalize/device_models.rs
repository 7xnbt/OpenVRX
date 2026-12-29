//! The group about the devices' render models in the headset.
//!
//! The models always come from the drivers; here only which kinds are shown
//! and how they are colored.  These are settings of the runtime.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::models::{MODEL_OPACITY_RANGE, MODEL_REFLECTIONS_RANGE, MODEL_TINT_RANGE};
use openvrx_config::DeviceModelsConfig;

use super::editors;
use super::PageCtx;
use crate::pages::boundary::{hex, rgb};

/// The group: which models show, their opacity and tint.
pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let Some(mut config) = ctx.config() else {
        ui.label(RichText::new("These are settings of the runtime, which isn't running.").color(p.text_dim));
        return;
    };
    let text = "Controllers, trackers and base stations are drawn with the models of their drivers \
                while the dashboard is open or no game is shown.";
    ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
    let before = config.device_models.clone();
    controls(ui, &mut config.device_models);
    ui.horizontal(|ui| {
        let changed = config.device_models != DeviceModelsConfig::default();
        if ui.add_enabled(changed, Btn::secondary("Reset device models").icon(icons::ARROW_COUNTER_CLOCKWISE).small()).clicked() {
            config.device_models = DeviceModelsConfig::default();
        }
    });
    if config.device_models != before {
        ctx.set_config(config);
    }
}

fn controls(ui: &mut Ui, models: &mut DeviceModelsConfig) {
    widgets::setting_row(ui, "Controllers", "", |ui| widgets::toggle(ui, &mut models.controllers));
    widgets::setting_row(ui, "Trackers", "", |ui| widgets::toggle(ui, &mut models.trackers));
    widgets::setting_row(ui, "Base stations", "", |ui| widgets::toggle(ui, &mut models.base_stations));
    widgets::setting_row(ui, "Other devices", "Such as a second headset", |ui| widgets::toggle(ui, &mut models.other));
    widgets::setting_row(ui, "Opacity", "Lower lets you see through them", |ui| {
        ui.add(widgets::slider(&mut models.opacity, MODEL_OPACITY_RANGE).percent())
    });
    let mut tint = rgb(models.tint);
    widgets::setting_row(ui, "Tint", "A color laid over the drivers' own", |ui| ui.horizontal(|ui| editors::color_field(ui, "Tint", &mut tint)));
    models.tint = hex(tint);
    widgets::setting_row(ui, "Tint strength", "None leaves them as their drivers made them", |ui| {
        ui.add(widgets::slider(&mut models.tint_strength, MODEL_TINT_RANGE).percent())
    });
    widgets::setting_row(ui, "Reflections", "How much of the light that falls on them they reflect", |ui| {
        ui.add(widgets::slider(&mut models.reflections, MODEL_REFLECTIONS_RANGE).percent())
    });
}
