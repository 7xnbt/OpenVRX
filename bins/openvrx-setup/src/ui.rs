//! The setup window: one page at a time, with the work on a background
//! thread so the window keeps drawing.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui::{self, vec2, Align, Layout, RichText, Sense, Ui, ViewportCommand};
use openvrx_brand::color::{IconColors, Mode, Swatches};
use openvrx_brand::icons;
use openvrx_brand::logo::{sequence, LogoPose};
use openvrx_brand::mark;
use openvrx_brand::theme::{self, c, font, palette, ThemeOptions, Tone};
use openvrx_brand::widgets::{self, Btn};

use crate::setup::{self, InstallReport, Installed, Options, UninstallReport};
use crate::win::Windows;

/// What the window opens on.
pub enum Start {
    /// Install or update.
    Install { options: Options, existing: Option<Installed> },
    /// Remove the install in `dir`; `data` holds settings and logs.
    Uninstall { dir: PathBuf, data: PathBuf },
    /// The installed copy was opened without `/uninstall`.
    Here { installed: Installed, data: PathBuf },
}

enum Msg {
    Step(String),
    Installed(Result<InstallReport, String>),
    Removed(Result<UninstallReport, String>),
}

enum Page {
    Install,
    Here,
    ConfirmUninstall,
    Busy,
    Installed(InstallReport),
    Removed(UninstallReport),
    Failed(String),
}

struct SetupApp {
    start: Start,
    page: Page,
    steps: Vec<String>,
    rx: Option<Receiver<Msg>>,
    uninstalling: bool,
    purge: bool,
    launch: bool,
    /// The installed program, to delete once the window has closed.
    remove_self: Option<PathBuf>,
    opened: Option<f64>,
}

/// Open the setup window and run it until it closes.
pub fn run(start: Start) -> Result<(), String> {
    let icon = mark::window_icon(256, &IconColors::from_swatches(&Swatches::COASTAL));
    let viewport = egui::ViewportBuilder::default()
        .with_title("OpenVRX Setup")
        .with_inner_size([600.0, 560.0])
        .with_resizable(false)
        .with_maximize_button(false)
        .with_icon(Arc::new(icon));
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        "OpenVRX Setup",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx, &ThemeOptions { swatches: Swatches::COASTAL, mode: Mode::Light, reduce_motion: false, text_scale: 1.0 });
            Ok(Box::new(SetupApp::new(start)))
        }),
    )
    .map_err(|e| e.to_string())
}

impl SetupApp {
    fn new(start: Start) -> SetupApp {
        let page = match &start {
            Start::Install { .. } => Page::Install,
            Start::Uninstall { .. } => Page::ConfirmUninstall,
            Start::Here { .. } => Page::Here,
        };
        SetupApp { start, page, steps: Vec::new(), rx: None, uninstalling: false, purge: false, launch: true, remove_self: None, opened: None }
    }

    /// The folder to uninstall and the data folder, if this run can uninstall.
    fn uninstall_target(&self) -> Option<(PathBuf, PathBuf)> {
        match &self.start {
            Start::Uninstall { dir, data } => Some((dir.clone(), data.clone())),
            Start::Here { installed, data } => Some((installed.dir.clone(), data.clone())),
            Start::Install { .. } => None,
        }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Step(s) => self.steps.push(s),
                Msg::Installed(Ok(r)) => {
                    // A running OpenVRX keeps the old version; starting a
                    // second copy would only bring that one forward.
                    self.launch = !r.was_running;
                    self.page = Page::Installed(r);
                }
                Msg::Removed(Ok(r)) => {
                    self.remove_self = r.remove_self.clone();
                    self.page = Page::Removed(r);
                }
                Msg::Installed(Err(e)) | Msg::Removed(Err(e)) => self.page = Page::Failed(e),
            }
        }
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        let Start::Install { options, .. } = &self.start else { return };
        let options = options.clone();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let me = std::env::current_exe().unwrap_or_default();
            let (step_tx, step_ctx) = (tx.clone(), ctx.clone());
            let result = setup::install(&options, &me, &Windows, &mut |s| {
                crate::log(s);
                let _ = step_tx.send(Msg::Step(s.to_owned()));
                step_ctx.request_repaint();
            });
            match &result {
                Ok(r) => crate::log(&format!("installed into {}", r.dir.display())),
                Err(e) => crate::log(&format!("install failed: {e}")),
            }
            let _ = tx.send(Msg::Installed(result));
            ctx.request_repaint();
        });
        self.begin(rx, false);
    }

    fn start_uninstall(&mut self, ctx: &egui::Context) {
        let Some((dir, data)) = self.uninstall_target() else { return };
        let purge = self.purge;
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let me = std::env::current_exe().unwrap_or_default();
            let (step_tx, step_ctx) = (tx.clone(), ctx.clone());
            let result = setup::uninstall(&dir, &me, &data, purge, &Windows, &mut |s| {
                crate::log(s);
                let _ = step_tx.send(Msg::Step(s.to_owned()));
                step_ctx.request_repaint();
            });
            match &result {
                Ok(_) => crate::log("uninstalled"),
                Err(e) => crate::log(&format!("uninstall failed: {e}")),
            }
            let _ = tx.send(Msg::Removed(result));
            ctx.request_repaint();
        });
        self.begin(rx, true);
    }

    fn begin(&mut self, rx: Receiver<Msg>, uninstalling: bool) {
        self.rx = Some(rx);
        self.steps.clear();
        self.uninstalling = uninstalling;
        self.page = Page::Busy;
    }

    fn header(&self, ui: &mut Ui, t: f32) {
        let p = palette();
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            let pose = if t < sequence::BOOT_SECS {
                sequence::boot(t)
            } else if matches!(self.page, Page::Busy) {
                sequence::busy(t)
            } else {
                LogoPose::LIT
            };
            let s = p.swatches;
            mark::paint_logo_flat(ui.painter(), rect, &pose, c(s.slate), c(s.sand), c(s.sky));
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("OpenVRX").font(font::semibold(26.0)).color(p.text_strong));
                ui.label(RichText::new(format!("Setup · version {}", setup::VERSION)).color(p.text_dim));
            });
        });
    }

    fn body(&mut self, ui: &mut Ui) {
        let p = palette();
        let target = self.uninstall_target();
        let title = |ui: &mut Ui, text: &str| {
            ui.label(RichText::new(text).font(font::semibold(19.0)).color(p.text_strong));
            ui.add_space(2.0);
        };
        let para = |ui: &mut Ui, text: &str| {
            ui.add(egui::Label::new(RichText::new(text).color(p.text_dim)).wrap());
        };
        let done = |ui: &mut Ui, text: &str| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::CHECK_CIRCLE).font(font::icon(24.0)).color(p.ok));
                ui.label(RichText::new(text).font(font::semibold(19.0)).color(p.text_strong));
            });
            ui.add_space(2.0);
        };
        match &mut self.page {
            Page::Install => {
                let Start::Install { options, existing } = &mut self.start else { return };
                title(ui, "Install OpenVRX");
                para(ui, "One program with the runtime, the dashboard, the settings and everything they need. It is installed for your Windows account only and doesn't need administrator rights.");
                if let Some(e) = existing {
                    ui.add_space(4.0);
                    widgets::callout(ui, icons::INFO, Tone::Info, &format!("OpenVRX {} is installed. Installing replaces it; your settings and room setup stay.", e.version));
                }
                ui.add_space(8.0);
                widgets::card(ui, |ui| {
                    ui.label(RichText::new("Install folder").font(font::semibold(13.5)).color(p.text));
                    ui.add(egui::Label::new(RichText::new(options.dir.display().to_string()).font(font::mono(12.0)).color(p.text_dim)).truncate())
                        .on_hover_text(options.dir.display().to_string());
                    ui.add_space(4.0);
                    widgets::setting_row(ui, "Start menu shortcut", "", |ui| widgets::toggle(ui, &mut options.start_menu));
                    widgets::setting_row(ui, "Desktop shortcut", "", |ui| widgets::toggle(ui, &mut options.desktop));
                    widgets::setting_row(ui, "Start OpenVRX when you sign in", "", |ui| widgets::toggle(ui, &mut options.autostart));
                });
            }
            Page::Here => {
                let Start::Here { installed, .. } = &self.start else { return };
                title(ui, &format!("OpenVRX {} is installed", installed.version));
                para(ui, "To update it, open the new version's openvrx.exe and install that. To remove OpenVRX from this PC, choose Uninstall.");
            }
            Page::ConfirmUninstall => {
                let Some((dir, data)) = target else { return };
                title(ui, "Uninstall OpenVRX");
                para(ui, &format!("Removes the program in {}, the shortcuts, start at sign-in and the Apps & features entry.", dir.display()));
                ui.add_space(8.0);
                widgets::card(ui, |ui| {
                    widgets::setting_row(ui, "Also delete settings, room setup and logs", &data.display().to_string(), |ui| widgets::toggle(ui, &mut self.purge));
                });
            }
            Page::Busy => {
                title(ui, if self.uninstalling { "Uninstalling…" } else { "Installing…" });
                ui.add_space(6.0);
                let n = self.steps.len();
                for (i, s) in self.steps.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if i + 1 == n {
                            widgets::spinner(ui, 16.0);
                        } else {
                            ui.label(RichText::new(icons::CHECK_CIRCLE).font(font::icon(16.0)).color(p.ok));
                        }
                        ui.label(RichText::new(s).color(if i + 1 == n { p.text_strong } else { p.text_dim }));
                    });
                }
            }
            Page::Installed(r) => {
                done(ui, "OpenVRX is installed");
                para(ui, &format!("It is in {}.", r.dir.display()));
                if !r.shortcuts.is_empty() {
                    para(ui, "Find it in the Start menu as OpenVRX.");
                }
                if r.was_running {
                    ui.add_space(4.0);
                    widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("OpenVRX was running during the update. Restart it to use version {}.", setup::VERSION));
                }
                ui.add_space(8.0);
                widgets::card(ui, |ui| {
                    widgets::setting_row(ui, "Open OpenVRX now", "", |ui| widgets::toggle(ui, &mut self.launch));
                });
            }
            Page::Removed(r) => {
                done(ui, "OpenVRX was removed");
                if let Some(d) = &r.kept_data {
                    para(ui, &format!("Your settings, room setup and logs are still in {}. Delete that folder if you don't need them.", d.display()));
                }
                if !r.leftovers.is_empty() {
                    let names: Vec<String> = r.leftovers.iter().map(|p| p.display().to_string()).collect();
                    ui.add_space(4.0);
                    widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("These files couldn't be removed: {}", names.join(", ")));
                }
            }
            Page::Failed(e) => {
                title(ui, if self.uninstalling { "Uninstall stopped" } else { "Install stopped" });
                if let Some(step) = self.steps.last() {
                    para(ui, &format!("Step: {step}"));
                }
                ui.add_space(4.0);
                widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, e);
                ui.add_space(4.0);
                para(ui, &format!("The log is in {}.", crate::log_path().display()));
            }
        }
    }

    fn actions(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let close = |ctx: &egui::Context| ctx.send_viewport_cmd(ViewportCommand::Close);
        match &self.page {
            Page::Install => {
                if ui.add(Btn::primary("Install").icon(icons::DOWNLOAD_SIMPLE)).clicked() {
                    self.start_install(ctx);
                }
                if ui.add(Btn::ghost("Cancel")).clicked() {
                    close(ctx);
                }
            }
            Page::Here => {
                if ui.add(Btn::secondary("Close")).clicked() {
                    close(ctx);
                }
                if ui.add(Btn::ghost("Uninstall…").icon(icons::TRASH)).clicked() {
                    self.page = Page::ConfirmUninstall;
                }
            }
            Page::ConfirmUninstall => {
                if ui.add(Btn::danger("Uninstall").icon(icons::TRASH)).clicked() {
                    self.start_uninstall(ctx);
                }
                if ui.add(Btn::ghost("Cancel")).clicked() {
                    close(ctx);
                }
            }
            Page::Busy => {}
            Page::Installed(r) => {
                if ui.add(Btn::primary("Finish")).clicked() {
                    if self.launch {
                        let exe = r.dir.join(setup::PROGRAM);
                        if let Err(e) = std::process::Command::new(&exe).current_dir(&r.dir).spawn() {
                            crate::log(&format!("couldn't start {}: {e}", exe.display()));
                        }
                    }
                    close(ctx);
                }
            }
            Page::Removed(_) | Page::Failed(_) => {
                if ui.add(Btn::primary("Close")).clicked() {
                    close(ctx);
                }
            }
        }
    }
}

impl eframe::App for SetupApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        // Closing mid-way would leave a half-done install.
        if matches!(self.page, Page::Busy) && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        let p = palette();
        let now = ctx.input(|i| i.time);
        let t = (now - *self.opened.get_or_insert(now)) as f32;

        egui::TopBottomPanel::bottom("actions")
            .frame(egui::Frame::new().fill(p.bg1).inner_margin(egui::Margin::symmetric(24, 14)))
            .show(ctx, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.actions(ui, ctx));
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg0).inner_margin(egui::Margin { left: 28, right: 28, top: 24, bottom: 16 }))
            .show(ctx, |ui| {
                self.header(ui, t);
                ui.add_space(18.0);
                self.body(ui);
            });
        if t < sequence::BOOT_SECS + 0.1 || matches!(self.page, Page::Busy) {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(exe) = self.remove_self.take() {
            if let Err(e) = setup::remove_after_exit(&exe) {
                crate::log(&e);
            }
        }
    }
}
