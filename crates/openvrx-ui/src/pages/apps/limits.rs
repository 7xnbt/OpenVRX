//! The settings an application has for itself.

use egui::Ui;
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
    let percent = |value: &f32| format!("{:.0}%", value * 100.0);
    let steps = |cap: &f32| frame_limit::name(frame_limit::refreshes_per_frame(*cap, hz), hz);
    own(ui, "Render resolution", "", &mut profile.render_scale, global.render_scale, percent, |ui, scale| display::render_scale(ui, scale));
    let mut smoothing = profile.smoothing(global);
    let before = smoothing;
    own(ui, "Motion smoothing", display::SMOOTHING_HINT, &mut smoothing, global.smoothing(), |s| s.name().to_lowercase(), |ui, smoothing| {
        display::smoothing_control(ui, "own-smoothing", smoothing);
    });
    if smoothing != before {
        profile.set_smoothing(smoothing);
    }
    own(ui, "Frame rate limit", display::FRAME_LIMIT_HINT, &mut profile.frame_rate_cap, global.frame_rate_cap, steps, |ui, cap| {
        display::frame_cap_control(ui, "own-frame-cap", cap, hz);
    });
    own(ui, "Field of view", display::FIELD_OF_VIEW_HELP, &mut profile.field_of_view, global.field_of_view, percent, |ui, fov| {
        ui.add(display::field_of_view_slider(fov));
    });
    own(ui, "World scale", display::WORLD_SCALE_HELP, &mut profile.world_scale, global.world_scale, percent, |ui, scale| {
        ui.add(display::world_scale_slider(scale));
    });
    let on_off = |on: &bool| if *on { "on".to_owned() } else { "off".to_owned() };
    let global = global.asynchronous_reprojection;
    own(ui, "Smooth late frames", display::REPROJECTION_HELP, &mut profile.asynchronous_reprojection, global, on_off, |ui, on| {
        widgets::toggle(ui, on);
    });
    if let Some(path) = &profile.action_manifest {
        widgets::note(ui, format!("Action manifest: {}", path.display()));
    }
}

/// A setting that is the one for everything until the application gets its
/// own, which starts with the same value.
fn own<T: Copy>(
    ui: &mut Ui,
    title: &str,
    hint: &str,
    value: &mut Option<T>,
    global: T,
    name: impl Fn(&T) -> String,
    control: impl FnOnce(&mut Ui, &mut T),
) {
    let same = if value.is_none() { format!("Same as everywhere: {}", name(&global)) } else { String::new() };
    widgets::setting_row_hint(ui, title, &same, hint, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let mut on = value.is_some();
        if widgets::segmented(ui, ("own", title), &mut on, &[(false, "Same"), (true, "Own")]).changed() {
            *value = on.then_some(global);
        }
        if let Some(value) = value {
            control(ui, value);
        }
    });
}
