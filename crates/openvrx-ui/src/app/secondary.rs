//! The windows beside the status window.

use std::time::Duration;

use egui::{Frame, Margin, RichText, ViewportCommand, ViewportId};
use openvrx_brand::motion;
use openvrx_brand::theme::{self, palette};

use super::{App, AppAction, RuntimeView};
use crate::backend::{Command, PollRate, Watch};
use crate::page::Page;
use crate::pages::{self, PageCtx};
use crate::platform;
use crate::windows::{self, guide, WindowKind};

/// How long the status window may take to be minimized, in seconds.
const MINIMIZES_WITHIN: f64 = 2.0;

/// What the remembered VR View waits for when OpenVRX starts minimized.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum VrViewWait {
    /// The status window was told to minimize when it was drawn first, at
    /// `asked`.  That may take a few frames, in which it only looks restored.
    Minimized { asked: Option<f64> },
    /// The user restores the status window.
    Restored,
}

impl App {
    /// Open the VR View because it was open when OpenVRX was last used.
    /// Nobody asked for it just now, so it doesn't take the keyboard.
    pub(super) fn restore_vr_view(&mut self) {
        self.add_window(WindowKind::VrView);
        if let Some((_, window)) = self.open.get_mut(WindowKind::VrView.key()) {
            window.builder = window.builder.clone().with_active(false);
        }
    }

    /// Minimize the status window in the first frame, if OpenVRX is to start
    /// so.  The VR View that waits for it opens when it is restored.
    pub(super) fn start_minimized(&mut self, ctx: &egui::Context, now: f64) {
        if std::mem::take(&mut self.minimize_pending) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let Some(wait) = self.vr_view_waits else { return };
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        match wait {
            VrViewWait::Minimized { .. } if minimized => self.vr_view_waits = Some(VrViewWait::Restored),
            VrViewWait::Minimized { asked } => {
                let asked = asked.unwrap_or(now);
                let left = MINIMIZES_WITHIN - (now - asked);
                if left > 0.0 {
                    self.vr_view_waits = Some(VrViewWait::Minimized { asked: Some(asked) });
                    ctx.request_repaint_after(Duration::from_secs_f64(left));
                } else {
                    tracing::warn!("the status window wasn't minimized; the VR View opens anyway");
                    self.restore_vr_view();
                }
            }
            VrViewWait::Restored if minimized => {}
            VrViewWait::Restored => self.restore_vr_view(),
        }
    }

    /// Whether nothing is open beside the status window but windows with
    /// pictures from the runtime.  Those come without asking, and have the
    /// windows drawn when there is a new one.
    fn only_pictures(&self) -> bool {
        self.open.values().all(|(kind, _)| matches!(kind, WindowKind::VrView | WindowKind::Camera))
    }

    /// How long the windows wait for their next frame when nothing asks for
    /// one.  While the runtime runs, whatever arrives or moves in the status
    /// window and in those with pictures does; they are open beside a game.
    pub(super) fn frame_wait(&self, view: RuntimeView) -> Option<Duration> {
        let beside = view == RuntimeView::Running && self.only_pictures();
        if view != RuntimeView::Stopped && !beside && !motion::reduce_motion() {
            return Some(Duration::from_millis(100));
        }
        (view == RuntimeView::Running).then_some(Duration::from_secs(1))
    }

    pub(super) fn poll_rates(&mut self, ctx: &egui::Context) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let live = (self.is_open(WindowKind::VrView) && self.vrview.follows_devices(&self.prefs))
            || self.is_open(WindowKind::RoomSetup)
            || self.is_open(WindowKind::Performance)
            || (self.is_open(WindowKind::Settings) && self.settings.page.live());
        let rate = if live {
            PollRate::Live
        } else if minimized && self.only_pictures() {
            PollRate::Background
        } else {
            PollRate::Normal
        };
        if self.rate != Some(rate) {
            self.rate = Some(rate);
            self.backend.send(Command::SetRate(rate));
        }
        let performance = self.is_open(WindowKind::Performance) || (self.prefs.status_graph && !minimized);
        let watch =
            Watch { loops: performance, frames: performance, applications: self.is_open(WindowKind::Settings) && self.settings.page == Page::Apps };
        if watch != self.watch {
            self.watch = watch;
            self.backend.send(Command::Watch(watch));
        }
    }

    pub(super) fn windows(&mut self, ctx: &egui::Context, now: f64, actions: &mut Vec<AppAction>) {
        let view = self.view();
        let keys: Vec<&'static str> = self.open.keys().copied().collect();
        let vr_open = self.is_open(WindowKind::VrView);
        let daemon_exe = self.daemon.exe().map(|p| p.to_path_buf());
        let skin_error = self.status.picture_error().map(str::to_owned);
        let font_problem = self.font_problem.clone();
        let mut closed = Vec::new();
        let mut places = Vec::new();
        for key in keys {
            let Some((kind, win)) = self.open.get_mut(key) else { continue };
            let kind = *kind;
            let refit = std::mem::take(&mut win.refit).then(|| self.prefs.windows.get(kind.key()).map(|place| place.size)).flatten();
            let builder = win.builder.clone().with_visible(win.painted);
            let focus = &mut win.focus;
            if !std::mem::replace(&mut win.painted, true) {
                ctx.request_repaint();
            }
            let model = &self.model;
            let backend = &self.backend;
            let library = &self.library;
            let renderer = &self.renderer;
            let render_stats = &self.render_stats;
            let prefs = &mut self.prefs;
            let state = &mut self.state;
            let settings = &mut self.settings;
            let vrview = &mut self.vrview;
            let camera = &mut self.camera;
            let perf = &mut self.perf;
            let console = &mut self.console;
            let report = &mut self.report;
            let mut place = None;
            let mut open = true;
            ctx.show_viewport_immediate(ViewportId::from_hash_of(("openvrx-window", kind.key())), builder, |ctx, _| {
                crate::tour::collect(ctx);
                // A new window isn't on the screen yet; then it is the next
                // frame's turn.
                if *focus {
                    *focus = !platform::bring_to_front(ctx, kind.title());
                    ctx.request_repaint();
                }
                if ctx.input(|i| i.viewport().close_requested()) {
                    // An update must finish: it starts the runtime again.
                    if kind == WindowKind::Firmware && state.tools.firmware.busy() {
                        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    } else {
                        open = false;
                    }
                }
                match refit {
                    Some([width, height]) => ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(width, height))),
                    None => place = windows::place_of(ctx),
                }
                egui::CentralPanel::default().frame(Frame::new().fill(palette().bg0)).show(ctx, |ui| match kind {
                    WindowKind::Settings
                    | WindowKind::Camera
                    | WindowKind::RoomSetup
                    | WindowKind::Pairing
                    | WindowKind::Firmware
                    | WindowKind::BaseStations => {
                        let mut pctx = PageCtx {
                            model,
                            backend,
                            prefs,
                            state,
                            now,
                            view,
                            actions,
                            daemon_exe: daemon_exe.as_deref(),
                            library,
                            renderer,
                            skin_error: skin_error.as_deref(),
                            font_problem: font_problem.as_deref(),
                        };
                        match kind {
                            WindowKind::Settings => settings.show(ui, &mut pctx),
                            WindowKind::Camera => camera.show(ui, &mut pctx),
                            WindowKind::Pairing => windows::pairing::show(ui, &mut pctx),
                            WindowKind::Firmware => windows::firmware::show(ui, &mut pctx),
                            WindowKind::BaseStations => windows::base_stations::show(ui, &mut pctx),
                            _ => room_window(ui, &mut pctx),
                        }
                    }
                    WindowKind::VrView => vrview.show(ui, model, view, prefs, renderer, now, actions),
                    WindowKind::Performance => perf.show(ui, model, render_stats, vr_open, actions),
                    WindowKind::Console => console.show(ui, model, actions),
                    WindowKind::Report => report.show(ui, model, now, actions),
                    WindowKind::Guide => guide::show(ui, model, state.config.current(model).as_ref(), prefs, view, now, actions),
                });
            });
            if let Some(place) = place {
                places.push((kind, place));
            }
            if !open {
                closed.push(kind);
            }
        }
        for (kind, place) in places {
            if self.prefs.windows.get(kind.key()) != Some(&place) {
                self.prefs.windows.insert(kind.key().to_owned(), place);
                self.prefs_dirty_at.get_or_insert(now);
            }
        }
        for kind in &closed {
            self.open.remove(kind.key());
            if *kind == WindowKind::Camera {
                self.camera.close();
            }
            if *kind == WindowKind::VrView {
                self.vrview.close();
            }
            if *kind == WindowKind::Guide {
                self.prefs.guide_seen = true;
            }
        }
        let vr_open = self.vr_view_waits.is_some() || self.is_open(WindowKind::VrView);
        if std::mem::replace(&mut self.prefs.vr_view.open, vr_open) != vr_open {
            self.prefs_dirty_at.get_or_insert(now);
        }
        if !closed.is_empty() {
            self.save_prefs(now);
        }
    }
}

/// Room setup in a window of its own: the settings page with a title.
fn room_window(ui: &mut egui::Ui, ctx: &mut PageCtx<'_>) {
    Frame::new().inner_margin(Margin { left: 24, right: 24, top: 18, bottom: 12 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Room setup").text_style(theme::text::title()).color(palette().text_strong));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| pages::header_actions(Page::Room, ui, ctx));
        });
        ui.add_space(10.0);
        let height = ui.available_height();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| pages::room::show(ui, ctx, height));
    });
}

#[cfg(all(test, windows))]
mod cost;
#[cfg(test)]
mod tests;
