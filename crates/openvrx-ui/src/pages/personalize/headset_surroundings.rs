//! The group about the surroundings in the headset, which the runtime draws.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets;
use openvrx_config::headset::BRIGHTNESS_RANGE;
use openvrx_config::EnvironmentConfig;

use super::backgrounds::{self, Chosen, Now};
use super::editors::{self, Pick};
use super::PageCtx;
use crate::pages::boundary::{hex, rgb};

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let mut follow = ctx.prefs.headset_environment.follow;
    widgets::setting_row(ui, "Like here", "The same horizon, ground, grid and background", |ui| widgets::toggle(ui, &mut follow));
    let config = ctx.config();
    if follow != ctx.prefs.headset_environment.follow {
        ctx.prefs.headset_environment.follow = follow;
        if follow {
            let now = config.as_ref().map(|c| c.environment.clone()).unwrap_or_default();
            ctx.prefs.headset_environment.start(&now);
        }
    }
    if follow {
        let text = "The distance between the grid's lines, the play area's outline and the devices are only in the VR View. \
                    What you change in the dashboard stays until you change something here.";
        ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
        return;
    }
    let Some(mut config) = config else {
        ui.label(RichText::new("These are settings of the runtime, which isn't running.").color(p.text_dim));
        return;
    };
    let before = config.environment.clone();
    own(ui, ctx, &mut config.environment);
    if config.environment != before {
        ctx.set_config(config);
    }
}

/// The controls for surroundings that don't follow.
fn own(ui: &mut Ui, ctx: &mut PageCtx<'_>, env: &mut EnvironmentConfig) {
    widgets::setting_row(ui, "Show surroundings", "Off: an empty space in the horizon's color", |ui| widgets::toggle(ui, &mut env.enabled));
    widgets::setting_row(ui, "Brightness", "", |ui| ui.add(widgets::slider(&mut env.brightness, BRIGHTNESS_RANGE).percent()));
    for (title, color) in [("Horizon", &mut env.horizon), ("Ground", &mut env.ground), ("Grid", &mut env.grid)] {
        let mut chosen = rgb(*color);
        widgets::setting_row(ui, title, "", |ui| ui.horizontal(|ui| editors::color_field(ui, title, &mut chosen)));
        *color = hex(chosen);
    }
    widgets::setting_row(ui, "Grid on the floor", "", |ui| widgets::toggle(ui, &mut env.floor_grid));
    ui.label(RichText::new("Background").font(font::regular(14.0)).color(palette().text_strong));
    let now = Now { own: env.panorama.as_deref(), drawn: env.drawn, steamvr: &env.steamvr_background };
    match backgrounds::tiles(ui, now) {
        Some(Chosen::SteamVr(name)) => (env.panorama, env.drawn, env.steamvr_background) = (None, false, name),
        Some(Chosen::Drawn) => (env.panorama, env.drawn) = (None, true),
        None => {}
    }
    if let Some(path) = env.panorama.clone() {
        if editors::chosen_file(ui, &path, "Show SteamVR's background again") {
            env.panorama = None;
        }
    }
    editors::pick_button(ui, ctx, "Choose a panorama of yours…", icons::PANORAMA, Pick::HeadsetPanorama);
}
