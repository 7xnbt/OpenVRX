//! The settings an application has for itself.

use egui::{RichText, Ui};
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets;
use openvrx_config::{frame_limit, ApplicationProfile};

use crate::pages::display;

/// How many of the global settings a profile replaces.
pub fn overrides(p: &ApplicationProfile) -> usize {
    usize::from(p.render_scale.is_some())
        + usize::from(p.motion_smoothing.is_some() || p.motion_smoothing_half_rate.is_some())
        + usize::from(p.asynchronous_reprojection.is_some())
        + usize::from(p.frame_rate_cap.is_some())
        + usize::from(p.field_of_view.is_some())
        + usize::from(p.world_scale.is_some())
        + usize::from(p.action_manifest.is_some())
        + p.bindings.len()
}

/// The limits of one application.
pub fn editor(ui: &mut Ui, profile: &mut ApplicationProfile, global: &openvrx_config::CompositorConfig, hz: f32) {
    let p = palette();
    ui.vertical(|ui| {
        // Render scale.
        ui.horizontal(|ui| {
            let mut on = profile.render_scale.is_some();
            if widgets::toggle(ui, &mut on).changed() {
                profile.render_scale = on.then_some(global.render_scale);
            }
            ui.label(RichText::new("Render resolution").color(p.text));
            if let Some(scale) = profile.render_scale.as_mut() {
                let mut pct = *scale * 100.0;
                if ui.add(widgets::slider(&mut pct, 50.0..=200.0).suffix("%").decimals(0).fill()).changed() {
                    *scale = pct / 100.0;
                }
            } else {
                ui.label(RichText::new(format!("global ({:.0}%)", global.render_scale * 100.0)).color(p.text_faint));
            }
        });
        tri_state(ui, "Asynchronous reprojection", &mut profile.asynchronous_reprojection, global.asynchronous_reprojection);
        // Motion smoothing.
        ui.horizontal(|ui| {
            let mut own = profile.smoothing(global);
            let mut on = own.is_some();
            if widgets::toggle(ui, &mut on).changed() {
                own = on.then(|| global.smoothing());
                profile.set_smoothing(own);
            }
            ui.label(RichText::new("Motion smoothing").color(p.text)).on_hover_text(display::SMOOTHING_HELP);
            if let Some(smoothing) = own.as_mut() {
                if display::smoothing_control(ui, "own-smoothing", smoothing) {
                    profile.set_smoothing(own);
                }
            } else {
                ui.label(RichText::new(format!("global ({})", global.smoothing().name().to_lowercase())).color(p.text_faint));
            }
        });
        // Frame rate cap (throttling).
        ui.horizontal(|ui| {
            let mut on = profile.frame_rate_cap.is_some();
            if widgets::toggle(ui, &mut on).changed() {
                profile.frame_rate_cap = on.then_some(global.frame_rate_cap);
            }
            ui.label(RichText::new("Frame rate cap").color(p.text)).on_hover_text(display::FRAME_CAP_HELP);
            if let Some(cap) = profile.frame_rate_cap.as_mut() {
                display::frame_cap_control(ui, "own-frame-cap", cap, hz);
            } else {
                ui.label(RichText::new(format!("global: {}", frame_limit::name(frame_limit::refreshes_per_frame(global.frame_rate_cap, hz), hz))).color(p.text_faint));
            }
        });
        // Field of view.
        ui.horizontal(|ui| {
            let mut on = profile.field_of_view.is_some();
            if widgets::toggle(ui, &mut on).changed() {
                profile.field_of_view = on.then_some(global.field_of_view);
            }
            ui.label(RichText::new("Field of view").color(p.text)).on_hover_text(display::FIELD_OF_VIEW_HELP);
            if let Some(fov) = profile.field_of_view.as_mut() {
                ui.add(display::field_of_view_slider(fov).fill());
            } else {
                ui.label(RichText::new(format!("global ({:.0}%)", global.field_of_view * 100.0)).color(p.text_faint));
            }
        });
        // World scale.
        ui.horizontal(|ui| {
            let mut on = profile.world_scale.is_some();
            if widgets::toggle(ui, &mut on).changed() {
                profile.world_scale = on.then_some(global.world_scale);
            }
            ui.label(RichText::new("World scale").color(p.text)).on_hover_text(display::WORLD_SCALE_HELP);
            if let Some(scale) = profile.world_scale.as_mut() {
                ui.add(display::world_scale_slider(scale).fill());
            } else {
                ui.label(RichText::new(format!("global ({:.0}%)", global.world_scale * 100.0)).color(p.text_faint));
            }
        });
        if let Some(path) = &profile.action_manifest {
            ui.label(RichText::new(format!("Action manifest: {}", path.display())).font(font::regular(12.5)).color(p.text_dim));
        }
    });
}

fn tri_state(ui: &mut Ui, label: &str, value: &mut Option<bool>, global: bool) {
    let p = palette();
    ui.horizontal(|ui| {
        let mut on = value.is_some();
        if widgets::toggle(ui, &mut on).changed() {
            *value = on.then_some(global);
        }
        ui.label(RichText::new(label).color(p.text));
        match value {
            Some(v) => {
                widgets::segmented(ui, ("tri", label), v, &[(true, "On"), (false, "Off")]);
            }
            None => {
                ui.label(RichText::new(format!("global ({})", if global { "on" } else { "off" })).color(p.text_faint));
            }
        }
    });
}
