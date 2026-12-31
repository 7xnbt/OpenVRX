//! VR View: what the headset shows, as the compositor sends it ([`mirror`]),
//! or the room and its devices from a spectator camera.
//!
//! When there is no picture, the view is black, and nothing is written over
//! one that is there.  What is wrong is told where something can be done about
//! it: about the headset's in the status window, about the room's under
//! Personalize and in the performance window.
//!
//! In fullscreen, and when the user wants it so, the bar above the picture is
//! only there while the mouse is at the upper edge ([`reveal`]).

mod mirror;
pub(crate) mod options;
mod reveal;
mod shot;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, Id, Key, Rect, Sense, Ui, ViewportCommand, WindowLevel};
use glam::{Mat4, Vec3};
use openvrx_brand::theme::palette;
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, motion};
use openvrx_config::DeviceModelsConfig;
use openvrx_core::device::DeviceClass;
use openvrx_ipc::shared::mirror_block_name;

use self::mirror::Mirror;
use self::options::Situation;
use self::reveal::Reveal;
use self::shot::Shots;
use crate::app::{AppAction, RuntimeView};
use crate::model::Model;
use crate::platform;
use crate::prefs::Prefs;
use crate::render::{self, Renderer, Scene, SceneColors, SceneObject};
use crate::windows::herald::{Cover, WAITING_S};
use crate::windows::WindowKind;

pub use crate::prefs::EyeMode;

/// A free orbit camera, in the space of the room's [`origin`]: it goes around
/// the middle of the play area, wherever the tracking has its own.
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
    /// World to camera and where the camera is, for a room with this origin.
    pub fn in_room(&self, origin: Mat4) -> (Mat4, Vec3) {
        let away = Vec3::new(self.pitch.cos() * self.yaw.sin(), self.pitch.sin(), self.pitch.cos() * self.yaw.cos()) * self.distance;
        let eye = self.target + away;
        (Mat4::look_at_rh(eye, self.target, Vec3::Y) * origin.inverse(), origin.transform_point3(eye))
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
    cover: Cover,
    /// The monitor's rate, and when it was asked for.
    monitor: Option<(f64, Option<f32>)>,
    reveal: Reveal,
    shots: Shots,
    /// The options are open.
    options: bool,
    /// What the window was told: whether it stays on top, and since when it has
    /// the keyboard's attention.
    on_top: Option<(bool, bool)>,
    /// The window has been shown since it was opened.
    begun: bool,
    /// Its picture in points, for a window of the same shape.
    picture: Option<Rect>,
}

/// Height of the bar.
const BAR: f32 = 50.0;
/// What the spectator's view is, and what the mouse does in it.
const SPECTATOR: &str = "Your room and devices, without applications. Drag to turn, scroll to zoom, double-click to reset.";
/// How often it is looked on which monitor the window is, in seconds.
const MONITOR_S: f64 = 2.0;
/// The room moves with the devices, which are asked for as often.
const ROOM: Duration = Duration::from_millis(33);

/// How strongly the devices reflect the light: as in the headset.
pub fn reflections(model: &Model) -> f32 {
    model.config.as_ref().map_or_else(|| DeviceModelsConfig::default().reflections, |config| config.device_models.reflections)
}

/// Scene objects for every device, as high above the scene's floor as it is
/// above the room's.
pub fn objects(model: &Model, highlight: Option<u32>) -> Vec<SceneObject> {
    let floor = model.room.as_ref().and_then(|room| room.floor_height).unwrap_or(0.0);
    model
        .devices
        .iter()
        .filter(|d| d.connected)
        .filter(|d| d.pose.result.is_valid() || d.descriptor.class == DeviceClass::TrackingReference)
        .map(|d| SceneObject {
            model: d.descriptor.appearance.render_model.clone().unwrap_or_else(|| render::fallback_for(d).to_owned()),
            fallback: render::fallback_for(d),
            transform: Mat4::from_translation(Vec3::NEG_Y * floor) * render::pose_matrix(&d.pose),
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

/// Where the surroundings stand in that room, see [`Scene::origin`].
pub fn origin(model: &Model) -> Mat4 {
    model.room.as_ref().map_or(Mat4::IDENTITY, render::origin)
}

impl VrView {
    /// Whether the user can see the window: it isn't minimized, and no other
    /// covers it.
    fn is_seen(&mut self, ui: &Ui, now: f64) -> bool {
        ui.input(|i| i.viewport().minimized != Some(true)) && !self.cover.hides(WindowKind::VrView, now)
    }

    /// Whether it shows devices, which have to be asked for often then.
    pub fn follows_devices(&self, prefs: &Prefs) -> bool {
        prefs.vr_view.eyes == EyeMode::Spectator
    }

    /// One whose options are open, or that has just saved a screenshot, for its
    /// picture.
    #[cfg(all(test, windows))]
    pub fn showing(options: bool, saved: bool) -> VrView {
        VrView { options, shots: if saved { Shots::showing() } else { Shots::default() }, ..VrView::default() }
    }

    /// The window was closed.
    pub fn close(&mut self) {
        *self = VrView { orbit: self.orbit, ..VrView::default() };
    }

    /// The rate of the monitor the window is on.
    fn monitor_hz(&mut self, now: f64) -> Option<f32> {
        match self.monitor {
            Some((at, rate)) if (0.0..MONITOR_S).contains(&(now - at)) => rate,
            _ => self.monitor.insert((now, platform::refresh_rate(WindowKind::VrView.title()))).1,
        }
    }

    /// Bring the window into the state the user has chosen, and carry out the
    /// keys.  Returns whether it fills the screen.
    fn follow_the_user(&mut self, ui: &Ui, prefs: &mut Prefs, actions: &mut Vec<AppAction>) -> bool {
        let (was, focused) = ui.input(|i| (i.viewport().fullscreen, i.viewport().focused == Some(true)));
        let fullscreen = was.unwrap_or(prefs.vr_view.fullscreen && self.begun);
        let mut wanted = fullscreen;
        if !std::mem::replace(&mut self.begun, true) {
            wanted |= prefs.vr_view.fullscreen && prefs.vr_view.fullscreen_again;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F11)) {
            wanted = !wanted;
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            if self.options {
                self.options = false;
            } else {
                wanted = false;
            }
        }
        self.set_fullscreen(ui, wanted, fullscreen, prefs, actions);
        // Bringing the window to the front takes it off the top again.
        let level = (prefs.vr_view.on_top, focused);
        if self.on_top != Some(level) && (level.0 || self.on_top.is_some_and(|(before, _)| before)) {
            ui.ctx().send_viewport_cmd(ViewportCommand::WindowLevel(if level.0 { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }));
        }
        self.on_top = Some(level);
        fullscreen
    }

    /// Fill the screen the window is on, or give it its own size again.
    fn set_fullscreen(&mut self, ui: &Ui, wanted: bool, is: bool, prefs: &mut Prefs, actions: &mut Vec<AppAction>) {
        if wanted != is {
            ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(wanted));
            ui.ctx().request_repaint();
        }
        if prefs.vr_view.fullscreen != wanted {
            prefs.vr_view.fullscreen = wanted;
            actions.push(AppAction::SavePrefs);
        }
    }

    /// The bar's content.  Returns whether fullscreen was pressed.
    fn bar(&mut self, ui: &mut Ui, fullscreen: bool, prefs: &mut Prefs, actions: &mut Vec<AppAction>, now: f64) -> bool {
        let short = ui.available_width() < 500.0;
        let modes = [
            (EyeMode::Left, if short { "Left" } else { "Left eye" }),
            (EyeMode::Right, if short { "Right" } else { "Right eye" }),
            (EyeMode::Both, if short { "Both" } else { "Both eyes" }),
            (EyeMode::Spectator, "Spectator"),
        ];
        let mut toggled = false;
        ui.horizontal(|ui| {
            let id = ui.make_persistent_id("vr-view-mode");
            if widgets::segmented(ui, "vr-view-mode", &mut prefs.vr_view.eyes, &modes).changed() {
                actions.push(AppAction::SavePrefs);
            }
            // The parts of the choice are numbered.
            if let Some(spectator) = ui.ctx().read_response(id.with(modes.len() - 1)) {
                spectator.on_hover_text(SPECTATOR);
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (icon, hint) = if fullscreen { (icons::CORNERS_IN, "Leave fullscreen (Esc)") } else { (icons::CORNERS_OUT, "Fullscreen (F11)") };
                toggled = widgets::icon_button(ui, icon, hint).clicked();
                if widgets::icon_button(ui, icons::SLIDERS_HORIZONTAL, "Options").clicked() {
                    self.options = !self.options;
                }
                if prefs.vr_view.eyes != EyeMode::Spectator {
                    let free = self.picture.is_some() && !self.shots.busy();
                    let button = ui.add_enabled(free, Btn::ghost("").icon(icons::CAMERA).small());
                    if button.on_hover_text("Take a screenshot").clicked() {
                        self.shots.ask(now);
                        self.mirror.keep_next();
                    }
                }
            });
        });
        toggled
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
        let fullscreen = self.follow_the_user(ui, prefs, actions);
        // The picture begins right below the bar.
        ui.spacing_mut().item_spacing.y = 0.0;
        let window = ui.max_rect();
        let hides = fullscreen || prefs.vr_view.hide_bar;
        let pointer = ui.input(|i| i.pointer.latest_pos()).map(|at| [at.x - window.left(), at.y - window.top()]);
        let bar_shown = self.reveal.update(now, hides, pointer, BAR, self.options);
        if let Some(left) = self.reveal.next_change(now) {
            ui.ctx().request_repaint_after(Duration::from_secs_f64(left + 0.01));
        }
        if fullscreen && self.reveal.pointer_rests(now) {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        let mut toggled = false;
        let come = motion::bool(ui.ctx(), Id::new("vr-view-bar-come"), bar_shown, 0.18);
        let frame = egui::Frame::new().fill(palette().bg1).inner_margin(egui::Margin::symmetric(16, 10));
        if !hides {
            frame.show(ui, |ui| toggled = self.bar(ui, fullscreen, prefs, actions, now));
        } else if come > 0.0 {
            // Over the picture, which stays as it is.
            let place = window.min - vec2(0.0, (1.0 - come) * BAR);
            egui::Area::new(Id::new("vr-view-bar")).order(egui::Order::Foreground).constrain(false).fixed_pos(place).show(ui.ctx(), |ui| {
                ui.set_width(window.width());
                frame.show(ui, |ui| {
                    ui.set_width(window.width() - 32.0);
                    toggled = self.bar(ui, fullscreen, prefs, actions, now);
                });
            });
        }

        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, CornerRadius::ZERO, Color32::BLACK);
        let below_bar = if hides { full.with_min_y(full.top() + BAR * come) } else { full };
        self.over_the_picture(ui, full, below_bar, fullscreen, prefs, actions, now);
        if toggled {
            self.set_fullscreen(ui, !fullscreen, fullscreen, prefs, actions);
        }
        if !self.is_seen(ui, now) {
            self.mirror.pause();
            ui.ctx().request_repaint_after(Duration::from_secs_f64(WAITING_S));
            return;
        }
        if prefs.vr_view.eyes == EyeMode::Spectator {
            self.mirror.close();
            self.picture = None;
            self.spectator(ui, full, model, prefs, renderer, now);
        } else {
            let response = ui.allocate_rect(full, Sense::click());
            if response.double_clicked() {
                self.set_fullscreen(ui, !fullscreen, fullscreen, prefs, actions);
            }
            let drawn = view == RuntimeView::Running && model.live.drawing();
            self.headset(ui, full, drawn.then(mirror_block_name).as_deref(), prefs, now);
        }
    }

    /// The options, and what came of a screenshot, in `free`.  `full`: where the
    /// picture has its place, also below a bar that only covers it.
    #[allow(clippy::too_many_arguments)]
    fn over_the_picture(
        &mut self,
        ui: &Ui,
        full: Rect,
        free: Rect,
        fullscreen: bool,
        prefs: &mut Prefs,
        actions: &mut Vec<AppAction>,
        now: f64,
    ) {
        let come = motion::bool(ui.ctx(), Id::new("vr-view-options-come"), self.options, motion::FAST);
        if come > 0.0 {
            let empty_edges = self.picture.is_some_and(|picture| (full.size() - picture.size()).max_elem() > 1.0);
            let situation = Situation { monitor_hz: self.monitor_hz(now), fullscreen, empty_edges };
            let before = prefs.vr_view.clone();
            let (pressed, place) = options::show(ui, free, come, &mut prefs.vr_view, situation);
            if prefs.vr_view != before {
                actions.push(AppAction::SavePrefs);
            }
            if let Some(picture) = self.picture.filter(|_| pressed.fit_window) {
                let bar = ui.max_rect().height() - full.height();
                ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(picture.size() + vec2(0.0, bar)));
            }
            // A press on the picture closes them.
            let beside = |at: egui::Pos2| free.contains(at) && !place.expand(4.0).contains(at);
            if self.options && ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(beside)) {
                self.options = false;
            }
        }
        let Some(outcome) = self.shots.outcome(now).cloned() else { return };
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        let below = free.center_bottom() + vec2(0.0, -20.0);
        let area = egui::Area::new(Id::new("vr-view-shot")).order(egui::Order::Foreground).pivot(Align2::CENTER_BOTTOM).fixed_pos(below);
        area.show(ui.ctx(), |ui| {
            widgets::card_frame().inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.horizontal(|ui| match &outcome {
                    Ok(path) => {
                        ui.label("Screenshot saved in Pictures, OpenVRX");
                        if ui.add(Btn::secondary("Open the folder").small()).clicked() {
                            actions.push(AppAction::ShowFile(path.clone()));
                        }
                    }
                    Err(why) => {
                        ui.label(format!("The screenshot couldn't be saved: {why}"));
                    }
                });
            });
        });
    }

    /// The room from a camera that the mouse moves; black when it can't be
    /// drawn.
    fn spectator(&mut self, ui: &mut Ui, full: Rect, model: &Model, prefs: &Prefs, renderer: &Arc<Mutex<Renderer>>, now: f64) {
        let response = ui.allocate_rect(full, Sense::click_and_drag());
        if renderer.lock().is_ok_and(|r| r.stats().lock().is_ok_and(|stats| stats.failure.is_some())) {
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
        let origin = origin(model);
        let (view, eye) = self.orbit.in_room(origin);
        let scene = Scene {
            view,
            proj: Mat4::perspective_rh_gl(55f32.to_radians(), full.width() / full.height().max(1.0), 0.03, 400.0),
            eye,
            time: now as f32,
            colors: SceneColors::of(&env, &prefs.look.swatches),
            env,
            area: area(model),
            origin,
            objects: objects(model, None),
            reflections: reflections(model),
        };
        ui.painter().add(Renderer::callback(renderer, full, scene));
        ui.ctx().request_repaint_after(ROOM);
    }

    /// The compositor's newest picture in `full`, which stays as black as it is
    /// while there is none.  `mirror`: where the pictures are; `None` while
    /// nobody draws any.
    fn headset(&mut self, ui: &Ui, full: Rect, mirror: Option<&str>, prefs: &Prefs, now: f64) {
        self.picture = None;
        let Some(mirror) = mirror else {
            self.mirror.close();
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            return;
        };
        let swapped = prefs.vr_view.swaps();
        let pixels = full.size() * ui.ctx().pixels_per_point();
        let size = [pixels.x.max(1.0) as u32, pixels.y.max(1.0) as u32];
        // A new picture has the window drawn.
        ui.ctx().request_repaint_after(Duration::from_secs_f64(WAITING_S));
        let request = prefs.vr_view.request(size, self.monitor_hz(now));
        let Some(texture) = self.mirror.update(ui.ctx(), mirror, request, now) else { return };
        let (texture, image) = (texture.id(), texture.size_vec2());
        if let Some(kept) = self.mirror.kept() {
            self.shots.take(ui.ctx(), kept, swapped, now);
        }
        let scale = (full.width() / image.x).min(full.height() / image.y);
        let rect = Rect::from_center_size(full.center(), image * scale);
        // On whole pixels, or a picture of just the right size is blurred.
        let rect = Rect::from_min_size(snapped(ui, rect.min), rect.size());
        self.picture = Some(rect);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        if swapped {
            let half = vec2(rect.width() / 2.0, rect.height());
            let halves = [(rect.min, pos2(0.5, 0.0)), (rect.min + vec2(half.x, 0.0), pos2(0.0, 0.0))];
            for (place, corner) in halves {
                ui.painter().image(texture, Rect::from_min_size(place, half), Rect::from_min_size(corner, vec2(0.5, 1.0)), Color32::WHITE);
            }
        } else {
            ui.painter().image(texture, rect, uv, Color32::WHITE);
        }
    }
}

/// The nearest corner of a pixel.
fn snapped(ui: &Ui, at: egui::Pos2) -> egui::Pos2 {
    let scale = ui.ctx().pixels_per_point();
    pos2((at.x * scale).round() / scale, (at.y * scale).round() / scale)
}

#[cfg(test)]
mod tests;
