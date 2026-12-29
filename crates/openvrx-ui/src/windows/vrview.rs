//! VR View: what the headset shows, as the compositor sends it ([`mirror`]),
//! or the room and its devices from a spectator camera.
//!
//! When the headset sends no picture, the view says what is missing.

mod mirror;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Rect, Sense, Ui};
use glam::{Mat4, Vec3};
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets;
use openvrx_brand::{icons, metrics};
use openvrx_config::DeviceModelsConfig;
use openvrx_core::device::DeviceClass;
use openvrx_ipc::shared::mirror_block_name;

use self::mirror::Mirror;
use crate::app::{AppAction, RuntimeView};
use crate::live::headset_troubles;
use crate::model::Model;
use crate::platform;
use crate::prefs::Prefs;
use crate::render::{self, Renderer, Scene, SceneColors, SceneObject};
use crate::windows::WindowKind;

pub use crate::prefs::EyeMode;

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

/// VR View window state.  What was chosen in it is in the preferences.
#[derive(Default)]
pub struct VrView {
    /// The spectator camera.
    pub orbit: Orbit,
    mirror: Mirror,
    /// When it was looked whether another window covers this one, and whether
    /// one does.
    covered: Option<(f64, bool)>,
}

/// How often it is looked whether another window covers this one, and how
/// often one that nobody sees is drawn, in seconds.
const UNSEEN_S: f64 = 0.25;
/// The room moves with the devices, which are asked for as often.
const ROOM: Duration = Duration::from_millis(33);

/// How strongly the devices reflect the light: as in the headset.
pub fn reflections(model: &Model) -> f32 {
    model.config.as_ref().map_or_else(|| DeviceModelsConfig::default().reflections, |config| config.device_models.reflections)
}

/// Scene objects for every device.
pub fn objects(model: &Model, highlight: Option<u32>) -> Vec<SceneObject> {
    model
        .devices
        .iter()
        .filter(|d| d.connected)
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

/// What is missing when the headset sends no picture: a title and what to do.
/// `waited`: for how long one was asked for, in seconds; `None` while nobody
/// draws any.
fn missing(view: RuntimeView, model: &Model, waited: Option<f64>) -> (String, String) {
    let say = |title: &str, text: &str| (title.to_owned(), text.to_owned());
    match view {
        RuntimeView::Starting => return say("The runtime is starting", "The headset's picture follows in a moment."),
        RuntimeView::Stopping => return say("The runtime is stopping", ""),
        RuntimeView::Stopped => {
            return say("The runtime isn't running", "In the menu of the status window, Developer > Start runtime starts it.");
        }
        RuntimeView::Running => {}
    }
    if let Some(waited) = waited {
        return if waited < mirror::PATIENCE_S {
            say("Waiting for the headset's picture", "")
        } else {
            say("The headset's picture doesn't arrive", "The runtime draws it, but it hasn't sent any for a while.")
        };
    }
    if let Some(trouble) = headset_troubles(model, model.config.as_ref()).into_iter().next() {
        return (format!("{} isn't ready", trouble.name), trouble.text);
    }
    if !model.devices.iter().any(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.connected) {
        return say("No headset is connected", "What it shows appears here once it is. Spectator shows your other devices.");
    }
    match model.live.compositor.as_ref().and_then(|c| c.problem.clone()) {
        Some(problem) => ("The headset gets no picture".to_owned(), problem),
        None => say("Waiting for the headset's picture", ""),
    }
}

impl VrView {
    /// Whether the user can see the window: it isn't minimized, and no other
    /// covers it, as a game's on the desktop may.
    fn is_seen(&mut self, ui: &Ui, now: f64) -> bool {
        if ui.input(|i| i.viewport().minimized == Some(true)) {
            return false;
        }
        let (_, covered) = match self.covered {
            Some(known) if (0.0..UNSEEN_S * 0.8).contains(&(now - known.0)) => known,
            _ => *self.covered.insert((now, platform::own_window_is_covered(WindowKind::VrView.title()))),
        };
        !covered
    }

    /// Whether it shows devices, which have to be asked for often then.
    pub fn follows_devices(&self, prefs: &Prefs) -> bool {
        prefs.vr_view.eyes == EyeMode::Spectator
    }

    /// Draw the window.  `view`: how the runtime is.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        model: &Model,
        view: RuntimeView,
        prefs: &mut Prefs,
        renderer: &Arc<Mutex<Renderer>>,
        now: f64,
        actions: &mut Vec<AppAction>,
    ) {
        let modes = [(EyeMode::Left, "Left eye"), (EyeMode::Right, "Right eye"), (EyeMode::Both, "Both eyes"), (EyeMode::Spectator, "Spectator")];
        egui::Frame::new().fill(palette().bg1).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if widgets::segmented(ui, "vr-view-mode", &mut prefs.vr_view.eyes, &modes).changed() {
                actions.push(AppAction::SavePrefs);
            }
        });

        let full = ui.available_rect_before_wrap();
        // Around the eye views: a deep slate rather than pure black.
        ui.painter().rect_filled(full, CornerRadius::ZERO, openvrx_brand::theme::c(prefs.look.swatches.slate.shade(0.7)));
        if !self.is_seen(ui, now) {
            self.mirror.pause();
            ui.ctx().request_repaint_after(Duration::from_secs_f64(UNSEEN_S));
            return;
        }
        if prefs.vr_view.eyes == EyeMode::Spectator {
            self.mirror.close();
            self.spectator(ui, full, model, prefs, renderer, now);
        } else {
            ui.allocate_rect(full, Sense::hover());
            self.headset(ui, full, model, view, prefs.vr_view.eyes, now);
        }
    }

    /// The room from a camera that the mouse moves.
    fn spectator(&mut self, ui: &mut Ui, full: Rect, model: &Model, prefs: &Prefs, renderer: &Arc<Mutex<Renderer>>, now: f64) {
        let response = ui.allocate_rect(full, Sense::click_and_drag());
        let stats = renderer.lock().ok().and_then(|r| r.stats().lock().ok().map(|s| s.clone())).unwrap_or_default();
        if let Some(why) = &stats.failure {
            message(ui, full, icons::VIRTUAL_REALITY, "The room can't be drawn", why);
            return;
        }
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

        let env = prefs.environment.clone();
        let scene = Scene {
            view: self.orbit.view(),
            proj: Mat4::perspective_rh_gl(55f32.to_radians(), full.width() / full.height().max(1.0), 0.03, 400.0),
            eye: self.orbit.eye(),
            time: now as f32,
            colors: SceneColors::of(&env, &prefs.look.swatches),
            env,
            area: area(model),
            objects: objects(model, None),
            reflections: reflections(model),
        };
        ui.painter().add(Renderer::callback(renderer, full, scene));

        let note = "Spectator · drag to orbit, scroll to zoom, double-click to reset";
        caption(ui, full.left_bottom() + vec2(10.0, -10.0), Align2::LEFT_BOTTOM, note);
        caption(ui, full.right_bottom() + vec2(-10.0, -10.0), Align2::RIGHT_BOTTOM, "Drawn here, without applications");
        if let Some(problem) = stats.panorama_problem.filter(|_| prefs.environment.picture().is_some()) {
            caption(ui, full.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, &format!("The panorama can't be shown: {problem}"));
        }
        if let Some(text) = stats.missing_models.text() {
            caption(ui, full.right_top() + vec2(-10.0, 10.0), Align2::RIGHT_TOP, &text);
        }
        ui.ctx().request_repaint_after(ROOM);
    }

    /// The compositor's picture in `full`, or what is missing for one.
    fn headset(&mut self, ui: &Ui, full: Rect, model: &Model, view: RuntimeView, eyes: EyeMode, now: f64) {
        let drawing = view == RuntimeView::Running && model.live.drawing();
        if drawing {
            if self.picture(ui, full, eyes, model.live.presenting(), now) {
                return;
            }
        } else {
            self.mirror.close();
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let waited = drawing.then(|| self.mirror.waited(now));
        // A change of eyes takes a few images; nothing to talk about.
        if waited.is_none_or(|waited| waited > 0.4) {
            let (title, text) = missing(view, model, waited);
            message(ui, full, icons::VIRTUAL_REALITY, &title, &text);
        }
    }

    /// Show the compositor's picture in `full`.  False when there is none.
    fn picture(&mut self, ui: &Ui, full: Rect, eyes: EyeMode, sent: bool, now: f64) -> bool {
        let pixels = full.size() * ui.ctx().pixels_per_point();
        let size = [pixels.x.max(1.0) as u32, pixels.y.max(1.0) as u32];
        // A new picture has the window drawn.  Without one, this goes on
        // asking, which the compositor wants to hear twice a second.
        ui.ctx().request_repaint_after(Duration::from_secs_f64(UNSEEN_S));
        let Some(texture) = self.mirror.update(ui.ctx(), &mirror_block_name(), eyes, size, now) else { return false };
        let image = texture.size_vec2();
        let scale = (full.width() / image.x).min(full.height() / image.y);
        let rect = Rect::from_center_size(full.center(), image * scale);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
        if eyes == EyeMode::Both {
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

/// Words in the middle of an empty view.
pub(super) fn message(ui: &Ui, full: Rect, icon: &str, title: &str, text: &str) {
    let width = (full.width() - 48.0).clamp(80.0, 420.0);
    let lay_out = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.halign = Align::Center;
        ui.painter().layout_job(job)
    };
    let mark = lay_out(icon, font::icon(34.0), Color32::from_gray(140));
    let title = lay_out(title, font::semibold(17.0), Color32::from_gray(232));
    let text = (!text.is_empty()).then(|| lay_out(text, font::regular(13.5), Color32::from_gray(180)));
    let parts = [Some((mark, 0.0)), Some((title, 12.0)), text.map(|text| (text, 6.0))];
    let height: f32 = parts.iter().flatten().map(|(galley, above)| galley.size().y + above).sum();
    let mut y = full.center().y - height * 0.5;
    for (galley, above) in parts.into_iter().flatten() {
        y += above;
        let next = y + galley.size().y;
        // Laid out around its own middle.
        ui.painter().galley(pos2(full.center().x, y), galley, Color32::WHITE);
        y = next;
    }
}

/// Text on a dark patch over the picture.
pub(super) fn caption(ui: &Ui, at: egui::Pos2, align: Align2, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font::regular(12.0), Color32::WHITE);
    let r = align.anchor_size(at, galley.size()).expand2(vec2(8.0, 4.0));
    ui.painter().rect_filled(r, metrics::corner(6), Color32::from_black_alpha(130));
    ui.painter().galley(r.min + vec2(8.0, 4.0), galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::status::CompositorStatus;

    use super::*;
    use crate::backend::Conn;
    use crate::model::test_device;

    #[test]
    fn an_empty_view_says_what_is_missing() {
        let mut model = Model::default();
        let title = |view, model: &Model, waited| missing(view, model, waited).0;
        assert_eq!(title(RuntimeView::Stopped, &model, None), "The runtime isn't running");
        assert_eq!(title(RuntimeView::Starting, &model, None), "The runtime is starting");
        model.conn = Conn::Connected;
        assert_eq!(title(RuntimeView::Running, &model, None), "No headset is connected");
        model.devices = vec![test_device(0, DeviceClass::HeadMountedDisplay)];
        assert_eq!(title(RuntimeView::Running, &model, None), "Waiting for the headset's picture");
        model.live.compositor = Some(CompositorStatus { problem: Some("Its cable is out.".into()), ..CompositorStatus::default() });
        assert_eq!(missing(RuntimeView::Running, &model, None), ("The headset gets no picture".into(), "Its cable is out.".into()));
        // Somebody draws; it just takes long.
        assert_eq!(title(RuntimeView::Running, &model, Some(0.5)), "Waiting for the headset's picture");
        assert_eq!(title(RuntimeView::Running, &model, Some(9.0)), "The headset's picture doesn't arrive");
    }
}
