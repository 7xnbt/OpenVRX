//! The headset's camera in a window on the desktop: its picture and nothing
//! else.  For a headset with two cameras, the choice between them comes with
//! the mouse and goes again, like the controls of a video.
//!
//! The runtime turns the camera on because this window asks for its pictures,
//! and off once it stops asking: when the window is closed, minimized or
//! covered by another.  The lens's distortion is taken out here, so that
//! straight lines are straight; when the driver doesn't describe the lens, the
//! picture is shown as it is.

mod pictures;

use std::time::Duration;

use egui::epaint::{Mesh, Vertex};
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Pos2, Rect, RichText, Sense, Ui, Vec2};
use glam::Vec3;
use openvrx_brand::motion;
use openvrx_brand::theme::font;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::CameraEyes;
use openvrx_core::camera::Lens;
use openvrx_core::display::Fov;
use openvrx_ipc::protocol::{CameraPart, CameraStatus};
use openvrx_ipc::shared::camera_block_name;

use self::pictures::Pictures;
use crate::app::{AppAction, RuntimeView};
use crate::pages::PageCtx;
use crate::windows::herald::{Cover, WAITING_S};
use crate::windows::WindowKind;

/// A camera may take so long until its first picture arrives, in seconds.  The
/// runtime says after five what is wrong.
const STARTING_S: f64 = 7.0;
/// Between the pictures of two cameras.
const GAP: f32 = 4.0;
/// The picture is straightened piece by piece: so many to each side.
const PIECES: usize = 48;
/// The choice between two cameras goes when the mouse has kept still for this
/// long, in seconds.
const RESTS_S: f64 = 2.0;

/// The window's state.  What was chosen in it is in the preferences.
#[derive(Default)]
pub struct CameraWindow {
    pictures: Pictures,
    cover: Cover,
    /// Where the mouse is over the picture, and when it moved last.
    mouse: (Option<Pos2>, f64),
    /// Where the choice between two cameras is, while it is there.
    choice: Option<Rect>,
}

impl CameraWindow {
    /// Nobody looks any more: the camera can go off.
    pub fn close(&mut self) {
        self.pictures.close();
    }

    /// Draw the window.
    pub fn show(&mut self, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        self.show_from(&camera_block_name(), ui, ctx);
    }

    /// With the pictures of the shared memory called `block`.
    fn show_from(&mut self, block: &str, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let status = ctx.model.live.camera.clone().and_then(Result::ok).filter(|_| ctx.view == RuntimeView::Running);
        let usable = status.as_ref().is_some_and(|status| status.present && status.allowed);
        let minimized = ui.input(|i| i.viewport().minimized == Some(true));
        let covered = self.cover.hides(WindowKind::Camera, ctx.now);
        if !usable || minimized {
            self.pictures.close();
        } else if covered {
            self.pictures.pause(ctx.now);
        } else {
            self.pictures.update(ui.ctx(), block, ctx.now);
        }
        // A new picture has the window drawn.
        ui.ctx().request_repaint_after(Duration::from_secs_f64(WAITING_S));
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        ui.painter().rect_filled(full, CornerRadius::ZERO, Color32::BLACK);
        let Some(status) = status.filter(|_| !covered) else { return };
        if let Some(texture) = self.pictures.newest(ctx.now) {
            let (texture, size) = (texture.id(), texture.size_vec2());
            let views = views(&status, size);
            draw(ui, full, texture, &views, ctx.prefs.camera_window.eyes);
            if views.len() > 1 {
                self.choose(ui, full, ctx);
            }
            return;
        }
        let Some(help) = help(&status, self.pictures.waited(ctx.now), self.pictures.connected()) else { return };
        let middle = Rect::from_center_size(full.center(), vec2((full.width() - 48.0).clamp(80.0, 420.0), full.height()));
        let place = egui::UiBuilder::new().max_rect(middle).layout(egui::Layout::top_down(Align::Center));
        ui.scope_builder(place, |ui| {
            ui.add_space((full.height() * 0.5 - 34.0).max(0.0));
            ui.label(RichText::new(help.text).font(font::regular(13.5)).color(Color32::from_gray(180)));
            ui.add_space(12.0);
            if help.allows && ui.add(Btn::primary("Allow the camera")).clicked() {
                if let Some(mut config) = ctx.config() {
                    config.camera.enabled = true;
                    ctx.set_config(config);
                }
            }
        });
    }

    /// The choice between two cameras, over the picture.
    fn choose(&mut self, ui: &Ui, full: Rect, ctx: &mut PageCtx<'_>) {
        let at = ui.input(|i| i.pointer.hover_pos()).filter(|at| full.contains(*at));
        if self.mouse.0 != at {
            self.mouse = (at, ctx.now);
        }
        let used = at.is_some_and(|at| self.choice.is_some_and(|place| place.contains(at)) || ctx.now - self.mouse.1 < RESTS_S);
        let come = motion::bool(ui.ctx(), Id::new("camera-window-choice-come"), used, 0.18);
        self.choice = None;
        if come <= 0.0 {
            return;
        }
        let above = full.center_top() + vec2(0.0, 12.0);
        let area = egui::Area::new(Id::new("camera-window-choice")).order(egui::Order::Foreground).pivot(Align2::CENTER_TOP).fixed_pos(above);
        let shown = area.show(ui.ctx(), |ui| {
            ui.multiply_opacity(come);
            let choices = [(CameraEyes::Left, "Left"), (CameraEyes::Right, "Right"), (CameraEyes::Both, "Both")];
            widgets::segmented(ui, "camera-window-eyes", &mut ctx.prefs.camera_window.eyes, &choices).changed()
        });
        if shown.inner {
            ctx.actions.push(AppAction::SavePrefs);
        }
        self.choice = Some(shown.response.rect);
    }
}

/// What the user can do when no picture comes.
#[derive(Debug, PartialEq)]
struct Help {
    text: String,
    /// The settings don't let the camera be used, which can be changed here.
    allows: bool,
}

/// `None` when there is nothing to do: the Camera page has what else there is
/// to know.  `waited`: for how long pictures were asked for, in seconds.
/// `connected`: the runtime's shared memory for them is there.
fn help(status: &CameraStatus, waited: f64, connected: bool) -> Option<Help> {
    let say = |text: &str| Some(Help { text: text.to_owned(), allows: false });
    if !status.present {
        return None;
    }
    if !status.allowed {
        return Some(Help { text: "The camera is switched off.".into(), allows: true });
    }
    if let Some(problem) = &status.problem {
        // Written for the middle of a sentence.
        let mut letters = problem.trim_end_matches('.').chars();
        let first = letters.next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
        return say(&format!("{first}{}.", letters.as_str()));
    }
    if waited >= STARTING_S && !connected {
        return say("The camera's picture can't be shown here. Restarting the runtime may help.");
    }
    None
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
fn draw(ui: &Ui, full: Rect, texture: egui::TextureId, views: &[View], eyes: CameraEyes) {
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
