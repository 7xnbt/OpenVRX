//! The group about the surroundings in the headset, which the runtime draws.

use egui::{RichText, Ui};
use openvrx_assets::backgrounds::Picture;
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets;
use openvrx_config::headset::BRIGHTNESS_RANGE;
use openvrx_config::EnvironmentConfig;

use super::editors::{self, Pick};
use super::{backgrounds, dome, PageCtx};
use crate::pages::boundary::{hex, rgb};

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let mut follow = ctx.prefs.headset_environment.follow;
    widgets::setting_row(ui, "Like here", "The same horizon, ground, grid, background and size", |ui| widgets::toggle(ui, &mut follow));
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
    // A picture hides the colors, and without the surroundings there is only
    // the first.
    let plain = env.enabled && env.picture(Picture::included).is_none();
    let mut colors = Vec::new();
    if plain || !env.enabled {
        colors.push(("Horizon", &mut env.horizon));
    }
    if plain {
        colors.extend([("Ground", &mut env.ground), ("Grid", &mut env.grid)]);
    }
    for (title, color) in colors {
        let mut chosen = rgb(*color);
        widgets::setting_row(ui, title, "", |ui| ui.horizontal(|ui| editors::color_field(ui, title, &mut chosen)));
        *color = hex(chosen);
    }
    if plain {
        widgets::setting_row(ui, "Grid on the floor", "", |ui| widgets::toggle(ui, &mut env.floor_grid));
    }
    if !env.enabled {
        return;
    }
    ui.label(RichText::new("Background").font(font::regular(14.0)).color(palette().text_strong));
    if let Some(name) = backgrounds::tiles(ui, env.panorama.is_none().then_some(env.background.as_str())) {
        (env.panorama, env.background) = (None, name);
    }
    if let Some(path) = env.panorama.clone() {
        if editors::chosen_file(ui, &path, "Show the background again") {
            env.panorama = None;
        }
    }
    editors::pick_button(ui, ctx, "Choose a panorama of yours…", icons::PANORAMA, Pick::HeadsetPanorama);
    if env.picture(Picture::included).is_some() {
        dome::show(ui, &mut env.dome, dome::lacks_floor(ctx.model));
    }
}
