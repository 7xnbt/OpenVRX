//! The windows beside the status window.

use egui::{Frame, Margin, RichText, ViewportCommand, ViewportId};
use openvrx_brand::theme::{self, palette};

use super::{App, AppAction};
use crate::backend::{Command, PollRate, Watch};
use crate::page::Page;
use crate::pages::{self, PageCtx};
use crate::windows::{self, guide, WindowKind};

impl App {
    pub(super) fn poll_rates(&mut self, ctx: &egui::Context) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let live = self.is_open(WindowKind::VrView)
            || self.is_open(WindowKind::RoomSetup)
            || self.is_open(WindowKind::Performance)
            || (self.is_open(WindowKind::Settings) && self.settings.page.live());
        let rate = if live {
            PollRate::Live
        } else if minimized && self.open.is_empty() {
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
            let focus = std::mem::take(&mut win.focus);
            let refit = std::mem::take(&mut win.refit).then(|| self.prefs.windows.get(kind.key()).map(|place| place.size)).flatten();
            let builder = win.builder.clone().with_visible(win.painted);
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
            let perf = &mut self.perf;
            let console = &mut self.console;
            let report = &mut self.report;
            let mut place = None;
            let mut open = true;
            ctx.show_viewport_immediate(ViewportId::from_hash_of(("openvrx-window", kind.key())), builder, |ctx, _| {
                crate::tour::collect(ctx);
                if focus {
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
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
                    WindowKind::Settings | WindowKind::RoomSetup | WindowKind::Pairing | WindowKind::Firmware | WindowKind::BaseStations => {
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
                            WindowKind::Pairing => windows::pairing::show(ui, &mut pctx),
                            WindowKind::Firmware => windows::firmware::show(ui, &mut pctx),
                            WindowKind::BaseStations => windows::base_stations::show(ui, &mut pctx),
                            _ => room_window(ui, &mut pctx),
                        }
                    }
                    WindowKind::VrView => vrview.show(ui, model, prefs, renderer, now, actions),
                    WindowKind::Performance => perf.show(ui, model, render_stats, vr_open, actions),
                    WindowKind::Console => console.show(ui, model, actions),
                    WindowKind::Report => report.show(ui, model, now, actions),
                    WindowKind::Guide => guide::show(ui, model, prefs, view, now, actions),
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
        for kind in closed {
            self.open.remove(kind.key());
            if kind == WindowKind::Guide {
                self.prefs.guide_seen = true;
            }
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
