//! VR View: what the headset shows, as the compositor sends it ([`mirror`]),
//! or drawn here.
//!
//! The drawn view has the surroundings and every tracked device, seen from
//! the headset or from a free spectator camera.  It has no applications in
//! it, and says so.

mod mirror;

use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Rect, RichText, Sense, Ui};
use glam::{Mat4, Quat, Vec3};
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_core::device::DeviceClass;
use openvrx_core::DeviceSnapshot;
use openvrx_ipc::shared::mirror_block_name;

use self::mirror::Mirror;
use crate::app::AppAction;
use crate::model::Model;
use crate::pages::personalize::Section;
use crate::prefs::{EnvironmentPrefs, Prefs};
use crate::render::{self, Renderer, Scene, SceneColors, SceneObject};

/// Which camera the view uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EyeMode {
    Left,
    Right,
    Both,
    Spectator,
}

/// A free orbit camera.
#[derive(Debug, Clone, Copy)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
}

impl Default for Orbit {
    fn default() -> Self {
        Orbit { yaw: 0.65, pitch: 0.36, distance: 2.9, target: Vec3::new(0.0, 1.0, 0.0) }
    }
}

impl Orbit {
    /// Where it is.
    pub fn eye(&self) -> Vec3 {
        self.target + Vec3::new(self.pitch.cos() * self.yaw.sin(), self.pitch.sin(), self.pitch.cos() * self.yaw.cos()) * self.distance
    }

    /// World to camera.
    pub fn view(&self) -> Mat4 {
        Mat4::look_at_rh(self.eye(), self.target, Vec3::Y)
    }

    /// Turn it along with the mouse.
    pub fn turn(&mut self, drag: egui::Vec2) {
        self.yaw -= drag.x * 0.008;
        self.pitch = (self.pitch + drag.y * 0.006).clamp(-0.1, 1.45);
    }
}

/// Where the picture of an eye comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// The compositor: what the headset shows.
    Headset,
    /// Drawn for this window.
    Drawn,
}

/// VR View window state.
pub struct VrView {
    pub mode: EyeMode,
    pub orbit: Orbit,
    pub source: Source,
    mirror: Mirror,
}

impl Default for VrView {
    fn default() -> Self {
        VrView { mode: EyeMode::Both, orbit: Orbit::default(), source: Source::Headset, mirror: Mirror::default() }
    }
}

/// Interpupillary distance used for the two eye cameras (m).
const IPD: f32 = 0.063;
/// Vertical field of view of the drawn eyes.  The lenses' real one is only
/// in the compositor's picture.
const EYE_FOV_DEG: f32 = 100.0;

fn tracked_hmd(model: &Model) -> Option<&DeviceSnapshot> {
    model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.connected && d.pose.result.is_valid())
}

/// Scene objects for every device, optionally without the headset.
pub fn objects(model: &Model, include_hmd: bool, highlight: Option<u32>) -> Vec<SceneObject> {
    model
        .devices
        .iter()
        .filter(|d| d.connected && (include_hmd || d.descriptor.class != DeviceClass::HeadMountedDisplay))
        .filter(|d| d.pose.result.is_valid() || d.descriptor.class == DeviceClass::TrackingReference)
        .map(|d| SceneObject {
            model: d.descriptor.appearance.render_model.clone().unwrap_or_else(|| render::fallback_for(d).to_owned()),
            fallback: render::fallback_for(d),
            transform: render::pose_matrix(&d.pose),
            highlight: if highlight == Some(d.descriptor.id.0) { 0.8 } else { 0.0 },
        })
        .collect()
}

/// The play area of the current room setup (a 2 m square without one).
pub fn area(model: &Model) -> Vec<[f32; 2]> {
    match &model.room {
        Some(room) => render::play_area(room),
        None => vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]],
    }
}

impl VrView {
    pub fn show(&mut self, ui: &mut Ui, model: &Model, prefs: &mut Prefs, renderer: &Arc<Mutex<Renderer>>, now: f64, actions: &mut Vec<AppAction>) {
        let p = palette();
        let hmd = tracked_hmd(model);
        let failure = renderer.lock().ok().and_then(|r| r.stats().lock().ok().and_then(|s| s.failure.clone()));
        let sent = model.live.drawing() && self.mode != EyeMode::Spectator;

        let modes = [(EyeMode::Left, "Left eye"), (EyeMode::Right, "Right eye"), (EyeMode::Both, "Both eyes"), (EyeMode::Spectator, "Spectator")];
        let sources = [(Source::Headset, "Headset picture"), (Source::Drawn, "Drawn view")];
        egui::Frame::new().fill(p.bg1).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::segmented(ui, "vr-view-mode", &mut self.mode, &modes);
                ui.add_space(12.0);
                if sent {
                    widgets::segmented(ui, "vr-view-source", &mut self.source, &sources);
                }
                if !sent || self.source == Source::Drawn {
                    surroundings_controls(ui, prefs, actions);
                }
            });
        });

        let full = ui.available_rect_before_wrap();
        // Around the eye views: a deep slate rather than pure black.
        ui.painter().rect_filled(full, CornerRadius::ZERO, openvrx_brand::theme::c(prefs.look.swatches.slate.shade(0.7)));
        let response = ui.allocate_rect(full, Sense::click_and_drag());

        if sent && self.source == Source::Headset {
            if self.headset_picture(ui, full, model.live.presenting(), now) {
                return;
            }
        } else {
            self.mirror.close();
        }

        if let Some(why) = failure {
            ui.painter().text(
                full.center(),
                Align2::CENTER_CENTER,
                format!("3D view unavailable: {why}"),
                font::regular(14.0),
                Color32::from_gray(200),
            );
            return;
        }

        let eye_mode = if hmd.is_none() { EyeMode::Spectator } else { self.mode };
        let env = prefs.environment.clone();
        let colors = SceneColors::of(&env, &prefs.look.swatches);
        let area = area(model);
        let time = now as f32;

        // Spectator camera input.
        if eye_mode == EyeMode::Spectator {
            if response.dragged() {
                self.orbit.turn(response.drag_delta());
            }
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    self.orbit.distance = (self.orbit.distance * (1.0 - scroll * 0.0015)).clamp(1.2, 14.0);
                }
            }
            if response.double_clicked() {
                self.orbit = Orbit::default();
            }
        }

        let views: Vec<(Rect, Mat4, Mat4, Vec3)> = match (eye_mode, hmd) {
            (EyeMode::Spectator, _) | (_, None) => {
                let aspect = full.width() / full.height().max(1.0);
                let proj = Mat4::perspective_rh_gl(55f32.to_radians(), aspect, 0.03, 400.0);
                vec![(full, self.orbit.view(), proj, self.orbit.eye())]
            }
            (mode, Some(h)) => {
                let eye_aspect = h.display_modes.first().map(|m| m.width as f32 / m.height.max(1) as f32).unwrap_or(0.9).clamp(0.5, 1.5);
                let eyes: Vec<f32> = match mode {
                    EyeMode::Left => vec![-1.0],
                    EyeMode::Right => vec![1.0],
                    _ => vec![-1.0, 1.0],
                };
                let n = eyes.len() as f32;
                let gap = 8.0;
                let max_w = (full.width() - gap * (n - 1.0)) / n;
                let h_px = full.height().min(max_w / eye_aspect);
                let w_px = h_px * eye_aspect;
                let total = w_px * n + gap * (n - 1.0);
                let left = full.center().x - total * 0.5;
                eyes.iter()
                    .enumerate()
                    .map(|(i, side)| {
                        let rect = Rect::from_min_size(pos2(left + i as f32 * (w_px + gap), full.center().y - h_px * 0.5), vec2(w_px, h_px));
                        let (q, pos): (Quat, Vec3) = (h.pose.orientation, h.pose.position);
                        let eye = pos + q * Vec3::new(side * IPD * 0.5, 0.0, 0.0);
                        let view = Mat4::from_rotation_translation(q, eye).inverse();
                        let proj = Mat4::perspective_rh_gl(EYE_FOV_DEG.to_radians(), eye_aspect, 0.03, 400.0);
                        (rect, view, proj, eye)
                    })
                    .collect()
            }
        };
        let include_hmd = eye_mode == EyeMode::Spectator;
        let objs = objects(model, include_hmd, None);
        for (rect, view, proj, eye) in &views {
            let scene = Scene { view: *view, proj: *proj, eye: *eye, time, env: env.clone(), colors, area: area.clone(), objects: objs.clone() };
            ui.painter().add(Renderer::callback(renderer, *rect, scene));
        }

        if views.len() == 2 {
            caption(ui, views[0].0.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, "Left eye");
            caption(ui, views[1].0.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, "Right eye");
        }
        let note = match (self.mode, hmd) {
            (EyeMode::Spectator, _) => "Spectator · drag to orbit, scroll to zoom, double-click to reset".to_owned(),
            (_, None) => "No headset is being tracked, so this is the spectator camera".to_owned(),
            (_, Some(_)) => format!("Drawn from the headset's position, about {EYE_FOV_DEG:.0}° wide"),
        };
        caption(ui, full.left_bottom() + vec2(10.0, -10.0), Align2::LEFT_BOTTOM, &note);
        let why = if sent && self.source == Source::Headset {
            "Drawn here: the headset's picture isn't arriving"
        } else {
            "Drawn here, without applications"
        };
        caption(ui, full.right_bottom() + vec2(-10.0, -10.0), Align2::RIGHT_BOTTOM, why);
        let panorama = renderer.lock().ok().and_then(|r| r.stats().lock().ok().and_then(|s| s.panorama_problem.clone()));
        if let Some(problem) = panorama.filter(|_| prefs.environment.picture().is_some()) {
            caption(ui, full.left_top() + vec2(10.0, 40.0), Align2::LEFT_TOP, &format!("The panorama can't be shown: {problem}"));
        }
        let missing = renderer.lock().ok().and_then(|r| r.stats().lock().ok().map(|s| s.missing_models.clone())).unwrap_or_default();
        if !missing.is_empty() {
            let text = format!("Not in your SteamVR install, shown with OpenVRX art: {}", missing.join(", "));
            caption(ui, full.right_top() + vec2(-10.0, 10.0), Align2::RIGHT_TOP, &text);
        }
        ui.ctx().request_repaint();
    }

    /// Show the compositor's picture in `full`.  False when none arrives.
    fn headset_picture(&mut self, ui: &Ui, full: Rect, sent: bool, now: f64) -> bool {
        let pixels = full.size() * ui.ctx().pixels_per_point();
        let size = [pixels.x.max(1.0) as u32, pixels.y.max(1.0) as u32];
        ui.ctx().request_repaint();
        let mode = self.mode;
        let overdue = self.mirror.overdue(now);
        let Some(texture) = self.mirror.update(ui.ctx(), &mirror_block_name(), mode, size, now) else {
            if !overdue {
                let text = "Waiting for the headset's picture…";
                ui.painter().text(full.center(), Align2::CENTER_CENTER, text, font::regular(14.0), Color32::from_gray(200));
            }
            return !overdue;
        };
        let image = texture.size_vec2();
        let scale = (full.width() / image.x).min(full.height() / image.y);
        let rect = Rect::from_center_size(full.center(), image * scale);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
        if mode == EyeMode::Both {
            caption(ui, rect.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, "Left eye");
            caption(ui, rect.center_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, "Right eye");
        }
        caption(
            ui,
            full.left_bottom() + vec2(10.0, -10.0),
            Align2::LEFT_BOTTOM,
            if sent { "What the headset shows" } else { "What the headset would show; it gets no picture" },
        );
        true
    }
}

/// Text on a dark patch over the picture.
fn caption(ui: &Ui, at: egui::Pos2, align: Align2, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font::regular(12.0), Color32::WHITE);
    let r = align.anchor_size(at, galley.size()).expand2(vec2(8.0, 4.0));
    ui.painter().rect_filled(r, metrics::corner(6), Color32::from_black_alpha(130));
    ui.painter().galley(r.min + vec2(8.0, 4.0), galley, Color32::WHITE);
}

/// The surroundings of the drawn view, in its toolbar.
fn surroundings_controls(ui: &mut Ui, prefs: &mut Prefs, actions: &mut Vec<AppAction>) {
    let p = palette();
    ui.label(RichText::new("Surroundings").color(p.text_dim));
    if widgets::toggle(ui, &mut prefs.environment.enabled).changed() {
        actions.push(AppAction::SavePrefs);
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.add(Btn::ghost("More settings").icon(icons::SLIDERS).small()).clicked() {
            actions.push(AppAction::Personalize(Section::Surroundings));
        }
        // What is left of the line; a narrow window has no room for it.
        let room = ui.available_width() - 40.0;
        if room < 60.0 {
            return;
        }
        ui.spacing_mut().slider_width = room.min(150.0);
        let r = ui.add(widgets::slider(&mut prefs.environment.brightness, EnvironmentPrefs::BRIGHTNESS).without_value()).on_hover_text("Brightness");
        if r.drag_stopped() || r.lost_focus() {
            actions.push(AppAction::SavePrefs);
        }
        ui.label(RichText::new(icons::SUN).font(font::icon(15.0)).color(p.text_dim));
    });
}
