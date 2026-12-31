//! The categories of the Settings window.

use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::{vec2, RichText, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_config::{BaseStationPower, RuntimeConfig};

use crate::app::{AppAction, Page, RuntimeView, WindowKind};
use crate::backend::{Backend, Command};
use crate::config_edit::{self, ConfigEditor};
use crate::model::{Model, Notice};
use crate::platform;
use crate::prefs::Prefs;
use crate::render::Renderer;

pub mod about;
pub mod apps;
pub mod audio;
mod bluetooth;
pub(crate) mod boundary;
mod camera;
mod dashboard;
pub mod devices;
pub mod diagnostics;
pub mod display;
pub mod drivers;
pub mod find;
pub mod general;
mod hardware;
mod output;
pub mod personalize;
mod power;
pub mod room;
pub mod startup;
pub mod steamvr;
pub mod tracking;
pub mod updates;

/// Everything a page may read or change.
pub struct PageCtx<'a> {
    pub model: &'a Model,
    pub backend: &'a Backend,
    pub prefs: &'a mut Prefs,
    pub state: &'a mut PageState,
    pub now: f64,
    pub view: RuntimeView,
    pub actions: &'a mut Vec<AppAction>,
    pub daemon_exe: Option<&'a Path>,
    /// Device artwork (SteamVR install and loaded assets).
    pub library: &'a Arc<openvrx_assets::AssetLibrary>,
    /// Draws the surroundings' preview.
    pub renderer: &'a Arc<Mutex<Renderer>>,
    /// Why the status window's background picture can't be shown.
    pub skin_error: Option<&'a str>,
    /// Why the chosen font isn't used.
    pub font_problem: Option<&'a str>,
}

impl PageCtx<'_> {
    /// The configuration to display (pending edits included).
    pub fn config(&self) -> Option<RuntimeConfig> {
        self.state.config.current(self.model)
    }

    /// Store an edited configuration; it is sent to the runtime shortly.  The
    /// user is told when a change can't be used.
    pub fn set_config(&mut self, config: RuntimeConfig) {
        let base = self.config();
        tracing::debug!(changed = ?config_edit::diff(base.as_ref(), &config), "configuration edited");
        if let Some(rest) = base.map(|base| base.power.base_stations).filter(|mode| *mode != BaseStationPower::Manual) {
            self.state.base_stations_rest = rest;
        }
        if let Err(notice) = self.state.config.set(config, self.now) {
            self.actions.push(AppAction::Notify(notice));
        }
    }

    /// Show a notification.
    pub fn notify(&mut self, tone: Tone, title: impl Into<String>, body: impl Into<String>) {
        self.actions.push(AppAction::Notify(Notice::new(tone, title, body)));
    }

    /// Open a folder, or the folder a file is in with the file selected.
    pub fn show_in_explorer(&mut self, path: &Path) {
        let shown = if path.is_dir() { platform::open_path(path) } else { platform::reveal_path(path) };
        if let Err(e) = shown {
            self.notify(Tone::Bad, format!("Couldn't open {}", platform::FILE_MANAGER), e.to_string());
        }
    }

    /// Send a command to the runtime.
    pub fn send(&self, cmd: Command) {
        self.backend.send(cmd);
    }
}

/// Per-page state that outlives a frame.
#[derive(Default)]
pub struct PageState {
    pub config: ConfigEditor,
    pub devices: devices::State,
    pub room: room::State,
    pub tracking: tracking::State,
    pub audio: audio::State,
    pub apps: apps::State,
    pub diagnostics: diagnostics::State,
    pub personalize: personalize::State,
    pub drivers: drivers::State,
    pub startup: startup::State,
    pub steamvr: steamvr::State,
    pub updates: updates::State,
    /// How base stations were put to rest when they last were: so again when
    /// the user turns that on again.
    pub base_stations_rest: BaseStationPower,
    /// Pairing, firmware updates and base stations.
    pub tools: crate::windows::device_tools::DeviceTools,
}

/// What of a page doesn't work where OpenVRX is only a preview, which is on
/// macOS.  Other pages say so themselves.
fn missing_here(page: Page) -> Option<&'static str> {
    if !platform::PREVIEW {
        return None;
    }
    Some(match page {
        Page::General => {
            "This is a preview for macOS with simulated devices. macOS has neither headset drivers nor VR games, so OpenVRX shows no picture \
             in a headset there and starts no VR apps."
        }
        Page::Video => "OpenVRX draws no picture on macOS, neither for a headset nor for the VR View. The settings here are kept, but nothing uses them.",
        Page::Camera => "The cameras of headsets aren't available on macOS.",
        Page::Dashboard => "The dashboard in the headset isn't available on macOS.",
        Page::Drivers => "Headset drivers aren't available on macOS.",
        Page::Apps => "Starting VR apps isn't available on macOS: there are none that could use OpenVRX.",
        Page::SteamVr => "There is no SteamVR for macOS whose settings could be taken over.",
        _ => return None,
    })
}

/// Draw a page body.
pub fn show(page: Page, ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    if let Some(missing) = missing_here(page) {
        widgets::callout(ui, icons::INFO, Tone::Info, missing);
        ui.add_space(14.0);
        // Nothing else is on that page.
        if page == Page::SteamVr {
            return;
        }
    }
    match page {
        Page::General => general::show(ui, ctx),
        Page::Video => display::show(ui, ctx),
        Page::Audio => audio::show(ui, ctx),
        Page::Camera => camera::show(ui, ctx),
        Page::Dashboard => dashboard::show(ui, ctx),
        Page::Devices => devices::show(ui, ctx, height),
        Page::Bluetooth => bluetooth::show(ui, ctx),
        Page::Tracking => tracking::show(ui, ctx),
        Page::Room => room::show(ui, ctx, height),
        Page::Drivers => drivers::show(ui, ctx),
        Page::Apps => apps::show(ui, ctx),
        Page::Personalize => personalize::show(ui, ctx),
        Page::Developer => diagnostics::show(ui, ctx, height),
        Page::SteamVr => steamvr::show(ui, ctx),
        Page::Startup => startup::show(ui, ctx),
        Page::About => about::show(ui, ctx),
    }
}

/// Buttons on the right of a page header.
pub fn header_actions(page: Page, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let connected = ctx.model.connected();
    match page {
        Page::Devices => {
            if ui.add_enabled(connected, Btn::secondary("Rescan").icon(icons::ARROWS_CLOCKWISE)).clicked() {
                ctx.send(Command::Rescan);
            }
        }
        Page::Apps => apps::header(ui, ctx),
        Page::Camera => camera::header(ui, ctx),
        Page::Dashboard => dashboard::header(ui, ctx),
        Page::Tracking => tracking::header(ui, ctx),
        Page::Personalize => personalize::header(ui, ctx),
        Page::Developer => {
            diagnostics::header(ui, ctx);
            if ui.add(Btn::secondary("Frame timing").icon(icons::CHART_LINE)).clicked() {
                ctx.actions.push(AppAction::Open(WindowKind::Performance));
            }
            if ui.add(Btn::secondary("Debug commands").icon(icons::TERMINAL_WINDOW)).clicked() {
                ctx.actions.push(AppAction::Open(WindowKind::Console));
            }
        }
        Page::Room => {
            room::header(ui, ctx);
            if ui
                .add(Btn::secondary("Reset seated position").icon(icons::ARMCHAIR))
                .on_hover_text("Make the headset's current position and direction the seated origin")
                .clicked()
            {
                ctx.send(Command::ResetSeated);
            }
        }
        _ => {}
    }
}

/// When the runtime is not running, draw a placeholder that offers to start
/// it and return `true` (the page should stop drawing).
pub fn runtime_required(ui: &mut Ui, ctx: &mut PageCtx<'_>, what: &str) -> bool {
    if ctx.model.connected() {
        return false;
    }
    let p = palette();
    widgets::card(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(20.0);
            match ctx.view {
                RuntimeView::Starting => {
                    widgets::spinner(ui, 30.0);
                    ui.add_space(6.0);
                    ui.label(RichText::new("Starting the runtime…").font(font::semibold(16.0)).color(p.text_strong));
                    ui.label(RichText::new(format!("{what} will appear in a moment.")).color(p.text_dim));
                }
                RuntimeView::Stopping => {
                    widgets::spinner(ui, 30.0);
                    ui.add_space(6.0);
                    ui.label(RichText::new("Stopping the runtime…").font(font::semibold(16.0)).color(p.text_strong));
                }
                _ => {
                    ui.label(RichText::new(icons::POWER).font(font::icon(36.0)).color(p.text_faint));
                    ui.add_space(4.0);
                    ui.label(RichText::new("The runtime isn't running").font(font::semibold(16.0)).color(p.text_strong));
                    ui.label(RichText::new(format!("Start it to see {what}.")).color(p.text_dim));
                    ui.add_space(10.0);
                    if ui.add(Btn::primary("Start runtime").icon(icons::PLAY)).clicked() {
                        ctx.actions.push(AppAction::StartRuntime);
                    }
                }
            }
            ui.add_space(26.0);
        });
    });
    true
}

/// Two columns with a fixed gap; the left takes `left_frac` of the width.
/// `state` is handed to both sides in turn.  Each column is confined to its
/// own rect, so a wide widget in one can't push the other off the window.
pub fn two_columns<S: ?Sized>(ui: &mut Ui, left_frac: f32, state: &mut S, left: impl FnOnce(&mut Ui, &mut S), right: impl FnOnce(&mut Ui, &mut S)) {
    let gap = 16.0;
    let total = ui.available_width();
    // Too narrow for two columns: stack them, as in SteamVR's settings.
    if total < 940.0 {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, metrics::gap(14.0));
            left(ui, state);
            right(ui, state);
        });
        return;
    }
    let lw = ((total - gap) * left_frac).floor();
    let rw = total - gap - lw;
    let top = ui.cursor().min;
    let column = |ui: &mut Ui, x: f32, w: f32, state: &mut S, add: &mut dyn FnMut(&mut Ui, &mut S)| -> f32 {
        let rect = egui::Rect::from_min_size(egui::pos2(x, top.y), vec2(w, f32::INFINITY));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        child.set_clip_rect(
            child.clip_rect().intersect(egui::Rect::from_min_max(egui::pos2(x - 2.0, f32::NEG_INFINITY), egui::pos2(x + w + 2.0, f32::INFINITY))),
        );
        child.spacing_mut().item_spacing = vec2(8.0, metrics::gap(14.0));
        child.set_width(w);
        add(&mut child, state);
        child.min_rect().height()
    };
    let mut left = Some(left);
    let mut right = Some(right);
    let lh = column(ui, top.x, lw, state, &mut |ui, s| (left.take().expect("left column"))(ui, s));
    let rh = column(ui, top.x + lw + gap, rw, state, &mut |ui, s| (right.take().expect("right column"))(ui, s));
    ui.allocate_rect(egui::Rect::from_min_size(top, vec2(total, lh.max(rh))), egui::Sense::hover());
}
