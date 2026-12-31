//! The groups about the surroundings in the VR View, with a picture of them.

use egui::{vec2, Align2, RichText, Sense, Stroke, StrokeKind, Ui};
use glam::{Mat4, Vec3};
use openvrx_brand::color::Rgb;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics, motion};

use super::editors::{self, Pick};
use super::{backgrounds, dome, PageCtx};
use crate::app::{AppAction, WindowKind};
use crate::prefs::{EnvironmentPrefs, Prefs};
use crate::render::{Renderer, Scene, SceneColors};
use crate::windows::vrview::{area, objects, origin, reflections, Orbit};

/// Height of the picture.
const HEIGHT: f32 = 220.0;

/// What the groups remember.
pub struct State {
    /// Where the picture is taken from: flatter than in the VR View, so that
    /// the sky takes up half of it.
    orbit: Orbit,
}

impl Default for State {
    fn default() -> Self {
        State { orbit: Orbit { yaw: 0.65, pitch: 0.1, distance: 4.2, target: Vec3::new(0.0, 1.3, 0.0) } }
    }
}

/// The surroundings as the VR View shows them.
pub fn preview(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let (failure, panorama_problem) = {
        let renderer = ctx.renderer.lock().unwrap_or_else(|e| e.into_inner());
        let stats = renderer.stats();
        let stats = stats.lock().unwrap_or_else(|e| e.into_inner());
        (stats.failure.clone(), stats.panorama_problem.clone())
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::drag());
    if let Some(why) = failure {
        ui.painter().rect_filled(rect, metrics::corner(12), p.well);
        let text = format!("The surroundings can't be shown: {why}");
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font::regular(13.5), p.text_dim);
    } else if ui.is_rect_visible(rect) {
        let orbit = &mut ctx.state.personalize.surroundings.orbit;
        orbit.turn(response.drag_delta());
        let env = ctx.prefs.environment.clone();
        let origin = origin(ctx.model);
        let (view, eye) = orbit.in_room(origin);
        let scene = Scene {
            view,
            proj: Mat4::perspective_rh_gl(50f32.to_radians(), rect.width() / rect.height(), 0.03, 400.0),
            eye,
            time: if motion::reduce_motion() { 0.0 } else { ctx.now as f32 },
            colors: SceneColors::of(&env, &ctx.prefs.look.swatches),
            area: area(ctx.model),
            origin,
            objects: objects(ctx.model, None),
            reflections: reflections(ctx.model),
            env,
        };
        ui.painter().add(Renderer::callback(ctx.renderer, rect, scene));
        ui.painter().rect_stroke(rect, 0, Stroke::new(1.0, p.stroke_hi), StrokeKind::Inside);
    }
    ui.horizontal_wrapped(|ui| {
        if ui.add(Btn::secondary("Display VR View").icon(icons::VIRTUAL_REALITY).small()).clicked() {
            ctx.actions.push(AppAction::Open(WindowKind::VrView));
        }
        ui.label(RichText::new("Drag the picture to look around.").font(font::regular(12.5)).color(p.text_dim));
    });
    if let Some(problem) = panorama_problem.filter(|_| ctx.prefs.environment.picture().is_some()) {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("The panorama can't be shown: {problem}"));
    }
}

// ---------------------------------------------------------------------------
// Scene

pub fn reset_scene(prefs: &mut Prefs) {
    let EnvironmentPrefs { enabled, brightness, panorama, background, dome, .. } = EnvironmentPrefs::default();
    let now = prefs.environment.clone();
    prefs.environment = EnvironmentPrefs { enabled, brightness, panorama, background, dome, ..now };
}

pub fn show_scene(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let env = &mut ctx.prefs.environment;
    widgets::setting_row(ui, "Show surroundings", "Off: devices on a plain backdrop", |ui| widgets::toggle(ui, &mut env.enabled));
    widgets::setting_row(ui, "Brightness", "", |ui| {
        ui.add(widgets::slider(&mut env.brightness, EnvironmentPrefs::BRIGHTNESS).percent());
    });
    if !env.enabled {
        return;
    }
    ui.label(RichText::new("Background").font(font::regular(14.0)).color(palette().text_strong));
    ui.label(
        RichText::new("A place all around you, a picture of yours, or plain colors.").font(font::regular(12.5)).color(palette().text_dim),
    );
    if let Some(name) = backgrounds::tiles(ui, env.panorama.is_none().then_some(env.background.as_str())) {
        (env.panorama, env.background) = (None, name);
    }
    if let Some(path) = env.panorama.clone() {
        if editors::chosen_file(ui, &path, "Show the background again") {
            env.panorama = None;
        }
    }
    let p = palette();
    ui.label(RichText::new("Pictures twice as wide as high fit without distortion.").font(font::regular(12.5)).color(p.text_dim));
    editors::pick_button(ui, ctx, "Choose a picture of yours…", icons::PANORAMA, Pick::Panorama);
    if ctx.prefs.environment.picture().is_some() {
        let in_headset = ctx.prefs.headset_environment.follow && dome::lacks_floor(ctx.model);
        dome::show(ui, &mut ctx.prefs.environment.dome, in_headset);
    }
}

// ---------------------------------------------------------------------------
// Colors

pub fn reset_colors(prefs: &mut Prefs) {
    let EnvironmentPrefs { horizon, ground, .. } = EnvironmentPrefs::default();
    (prefs.environment.horizon, prefs.environment.ground) = (horizon, ground);
}

pub fn show_colors(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let env = &mut ctx.prefs.environment;
    if !env.enabled {
        ui.label(RichText::new("These show when the surroundings are on.").color(palette().text_dim));
        return;
    }
    for (title, detail, color) in [("Horizon", "What the ground fades into far away", &mut env.horizon), ("Ground", "", &mut env.ground)] {
        widgets::setting_row(ui, title, detail, |ui| ui.horizontal(|ui| editors::color_field(ui, title, color)));
    }
}

// ---------------------------------------------------------------------------
// Floor and devices

pub fn reset_floor(prefs: &mut Prefs) {
    let EnvironmentPrefs { grid, grid_spacing, grid_color, play_area, show_devices, .. } = EnvironmentPrefs::default();
    let now = prefs.environment.clone();
    prefs.environment = EnvironmentPrefs { grid, grid_spacing, grid_color, play_area, show_devices, ..now };
}

pub fn show_floor(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let env = &mut ctx.prefs.environment;
    widgets::setting_row(ui, "Grid", "Lines on the floor", |ui| widgets::toggle(ui, &mut env.grid));
    if env.grid && env.enabled {
        widgets::setting_row(ui, "Between two lines", "", |ui| {
            ui.add(widgets::slider(&mut env.grid_spacing, EnvironmentPrefs::GRID_SPACING).suffix(" m").step_by(0.25).decimals(2));
        });
        let stock = SceneColors::of(&EnvironmentPrefs { grid_color: None, ..env.clone() }, &ctx.prefs.look.swatches);
        editors::optional_color(ui, "Grid color", "", &mut env.grid_color, Rgb::from_linear(stock.grid));
    }
    widgets::setting_row(ui, "Play area", "The outline of your room setup", |ui| widgets::toggle(ui, &mut env.play_area));
    widgets::setting_row(ui, "Devices", "Your hardware where it is tracked, with SteamVR's models", |ui| widgets::toggle(ui, &mut env.show_devices));
}
