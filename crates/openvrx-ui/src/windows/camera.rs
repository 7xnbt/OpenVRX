//! The headset's camera in a window on the desktop.
//!
//! The runtime turns the camera on because this window asks for its pictures,
//! and off once it stops asking: when the window is closed or minimized.  The
//! lens's distortion is taken out here, so that straight lines are straight;
//! when the driver doesn't describe the lens, the picture is shown as it is.

mod pictures;

use std::time::Duration;

use egui::epaint::{Mesh, Vertex};
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Ui, Vec2};
use glam::Vec3;
use openvrx_brand::icons;
use openvrx_brand::theme::{palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::CameraEyes;
use openvrx_core::camera::Lens;
use openvrx_core::display::Fov;
use openvrx_ipc::protocol::{CameraPart, CameraStatus};
use openvrx_ipc::shared::camera_block_name;

use self::pictures::Pictures;
use super::vrview::{caption, message};
use crate::app::{AppAction, RuntimeView};
use crate::pages::PageCtx;

/// A camera may take so long until its first picture arrives, in seconds.  The
/// runtime says after five what is wrong.
const STARTING_S: f64 = 7.0;
/// Between the pictures of two cameras.
const GAP: f32 = 4.0;
/// The picture is straightened piece by piece: so many to each side.
const PIECES: usize = 48;

/// The window's state.  What was chosen in it is in the preferences.
#[derive(Default)]
pub struct CameraWindow {
    pictures: Pictures,
}

impl CameraWindow {
    /// Nobody looks any more: the camera can go off.
    pub fn close(&mut self) {
        self.pictures.close();
    }

    /// Draw the window.
    pub fn show(&mut self, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let status = ctx.model.live.camera.clone();
        let known = status.as_ref().and_then(|status| status.as_ref().ok());
        let usable = ctx.view == RuntimeView::Running && known.is_some_and(|status| status.present && status.allowed);
        let minimized = ui.input(|i| i.viewport().minimized == Some(true));
        if usable && !minimized {
            self.pictures.update(ui.ctx(), &camera_block_name(), ctx.now);
            ui.ctx().request_repaint_after(Duration::from_millis(8));
        } else {
            self.pictures.close();
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let picture = self.pictures.newest(ctx.now).map(|texture| (texture.id(), texture.size_vec2()));
        let shown = known.zip(picture);
        bar(ui, ctx, known, shown.is_some());

        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        ui.painter().rect_filled(full, CornerRadius::ZERO, openvrx_brand::theme::c(ctx.prefs.look.swatches.slate.shade(0.7)));
        if let Some((status, (texture, size))) = shown {
            draw(ui, full, texture, size, &views(status, size), ctx.prefs.camera_window.eyes);
            return;
        }
        let missing = missing(ctx.view, status.as_ref(), self.pictures.waited(ctx.now), self.pictures.connected());
        message(ui, full, icons::VIDEO_CAMERA, &missing.title, &missing.text);
        if missing.switched_off {
            let below = Rect::from_center_size(full.center() + vec2(0.0, 84.0), vec2(200.0, 34.0));
            let place = egui::UiBuilder::new().max_rect(below).layout(egui::Layout::top_down(Align::Center));
            let clicked = ui.scope_builder(place, |ui| ui.add(Btn::primary("Allow the camera")).clicked()).inner;
            if let Some(mut config) = ctx.config().filter(|_| clicked) {
                config.camera.enabled = true;
                ctx.set_config(config);
            }
        }
    }
}

/// The choice of cameras, and whether it is live.
fn bar(ui: &mut Ui, ctx: &mut PageCtx<'_>, status: Option<&CameraStatus>, live: bool) {
    egui::Frame::new().fill(palette().bg1).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            if status.is_some_and(|status| status.cameras > 1) {
                let choices = [(CameraEyes::Left, "Left camera"), (CameraEyes::Right, "Right camera"), (CameraEyes::Both, "Both")];
                if widgets::segmented(ui, "camera-window-eyes", &mut ctx.prefs.camera_window.eyes, &choices).changed() {
                    ctx.actions.push(AppAction::SavePrefs);
                }
            } else {
                ui.label(RichText::new("The headset's camera").color(palette().text_strong));
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let (text, tone) = if live { ("Live", Tone::Ok) } else { ("No picture", Tone::Neutral) };
                let when = "The camera is on while this window is open, or while the headset shows it. Minimized, the window doesn't keep it on.";
                widgets::status_pill(ui, text, tone, live).on_hover_text(when);
            });
        });
    });
}

/// Why there is no picture.
#[derive(Debug, PartialEq)]
struct Missing {
    title: String,
    text: String,
    /// The settings don't let the camera be used, which can be changed here.
    switched_off: bool,
}

/// `waited`: for how long pictures were asked for, in seconds.  `connected`:
/// the runtime's shared memory for them is there.
fn missing(view: RuntimeView, camera: Option<&Result<CameraStatus, String>>, waited: f64, connected: bool) -> Missing {
    let say = |title: &str, text: &str| Missing { title: title.to_owned(), text: text.to_owned(), switched_off: false };
    match view {
        RuntimeView::Starting => return say("The runtime is starting", "The camera's picture follows once the headset is there."),
        RuntimeView::Stopping => return say("The runtime is stopping", ""),
        RuntimeView::Stopped => {
            return say("The runtime isn't running", "In the menu of the status window, Developer > Start runtime starts it.");
        }
        RuntimeView::Running => {}
    }
    let status = match camera {
        None => return say("Asking the runtime about the camera", ""),
        Some(Err(why)) => return say("The runtime can't tell about the camera", why),
        Some(Ok(status)) => status,
    };
    if !status.present {
        let text = status.problem.as_deref().unwrap_or("The headset's driver offers no camera, or no headset is connected.");
        return say("There is no camera", text);
    }
    if !status.allowed {
        let text = "The settings don't let anything use the headset's camera.";
        return Missing { switched_off: true, ..say("The camera is switched off", text) };
    }
    if let Some(problem) = &status.problem {
        return say("The camera can't be used", problem);
    }
    if waited < STARTING_S {
        return say("The camera is starting", "");
    }
    if !connected {
        return say("The camera's picture can't be shown here", "The runtime has no shared memory for it. Its log says why; restarting it may help.");
    }
    say("The camera sends no picture", "It was asked for one, but nothing has arrived. The runtime's log says what the driver does.")
}

/// One camera's picture as it is drawn.
struct View {
    /// Its part of the texture, a little smaller, so that the other camera's
    /// pixels don't get in.
    part: Rect,
    /// The lens and the part of the view that is shown.
    lens: Option<(Lens, Fov)>,
    /// Width and height, in the same measure for every camera.
    size: Vec2,
}

/// The cameras of a picture of `size` pixels.
fn views(status: &CameraStatus, size: Vec2) -> Vec<View> {
    let whole = [CameraPart { part: [0.0, 0.0, 1.0, 1.0], lens: None }];
    let parts = if status.views.is_empty() { &whole[..] } else { &status.views };
    let straight = parts.iter().all(|part| part.lens.is_some());
    let view = |camera: &CameraPart| {
        let [u0, v0, u1, v1] = camera.part;
        let part = Rect::from_min_max(pos2(u0, v0), pos2(u1, v1));
        let lens = camera.lens.filter(|_| straight).map(Lens::from).map(|lens| (lens, lens.flat_view()));
        let shown = match &lens {
            Some((_, fov)) => vec2(fov.width(), fov.height()),
            None => part.size() * size / (part.height() * size.y).max(1.0),
        };
        View { part: part.shrink2(vec2(0.5, 0.5) / size), lens, size: shown }
    };
    parts.iter().map(view).collect()
}

/// Where each picture goes, side by side and as large as fits, in its shape.
fn places(full: Rect, sizes: &[Vec2]) -> Vec<Rect> {
    let gaps = GAP * sizes.len().saturating_sub(1) as f32;
    let (width, height) = sizes.iter().fold((0.0f32, 0.0f32), |(w, h), size| (w + size.x, h.max(size.y)));
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let scale = ((full.width() - gaps).max(1.0) / width).min(full.height() / height);
    let mut left = full.center().x - (width * scale + gaps) * 0.5;
    let mut place = |size: &Vec2| {
        let size = *size * scale;
        let rect = Rect::from_min_size(pos2(left, full.center().y - size.y * 0.5), size);
        left += size.x + GAP;
        rect
    };
    sizes.iter().map(&mut place).collect()
}

/// Draw the chosen cameras in `full`.
fn draw(ui: &Ui, full: Rect, texture: egui::TextureId, size: Vec2, views: &[View], eyes: CameraEyes) {
    let chosen = match eyes {
        CameraEyes::Both => views,
        CameraEyes::Left => &views[..1],
        CameraEyes::Right => &views[views.len() - 1..],
    };
    let sizes: Vec<Vec2> = chosen.iter().map(|view| view.size).collect();
    let rects = places(full, &sizes);
    for (view, rect) in chosen.iter().zip(&rects) {
        ui.painter().add(mesh(texture, *rect, view));
    }
    if let ([left, right], CameraEyes::Both) = (&rects[..], eyes) {
        caption(ui, left.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, "Left camera");
        caption(ui, right.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, "Right camera");
    }
    let mut note = format!("Live from the headset's camera, {} × {}", size.x, size.y);
    if chosen.iter().any(|view| view.lens.is_none()) {
        note += ". The driver doesn't describe its lens, so it is shown as it is";
    }
    caption(ui, full.left_bottom() + vec2(10.0, -10.0), Align2::LEFT_BOTTOM, &note);
}

/// A camera's picture in `rect`, without its lens's distortion.
fn mesh(texture: egui::TextureId, rect: Rect, view: &View) -> Mesh {
    let mut mesh = Mesh::with_texture(texture);
    let pieces = if view.lens.is_some() { PIECES } else { 1 };
    for row in 0..=pieces {
        for column in 0..=pieces {
            let at = vec2(column as f32, row as f32) / pieces as f32;
            let uv = seen_at(view, at);
            mesh.vertices.push(Vertex { pos: rect.min + at * rect.size(), uv, color: Color32::WHITE });
        }
    }
    let line = pieces as u32 + 1;
    for row in 0..pieces as u32 {
        for first in (row * line..).take(pieces) {
            mesh.add_triangle(first, first + 1, first + line);
            mesh.add_triangle(first + 1, first + line + 1, first + line);
        }
    }
    mesh
}

/// Where in the texture is what a view shows at a place (0..1 from its upper
/// left)?
fn seen_at(view: &View, at: Vec2) -> Pos2 {
    let within = match &view.lens {
        Some((lens, fov)) => {
            let direction = Vec3::new(fov.left + at.x * fov.width(), fov.up - at.y * fov.height(), -1.0);
            // The view was chosen so that the lens is known everywhere in it.
            lens.project(direction).map_or(at, |[x, y]| vec2(x, y))
        }
        None => at,
    };
    (view.part.min + within.clamp(Vec2::ZERO, Vec2::splat(1.0)) * view.part.size()).clamp(view.part.min, view.part.max)
}

#[cfg(test)]
mod tests;
