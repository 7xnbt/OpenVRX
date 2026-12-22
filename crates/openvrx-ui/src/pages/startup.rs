//! Startup / Shutdown: what happens when Windows and OpenVRX start and stop,
//! and how OpenVRX stands in for SteamVR (openvrx-compat).

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets;

use super::{two_columns, PageCtx};
use crate::app::AppAction;
use crate::platform;

/// Startup page state.
#[derive(Default)]
pub struct State {
    pub autostart: bool,
    autostart_loaded: bool,
    #[cfg(windows)]
    compat: compat::View,
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if !ctx.state.startup.autostart_loaded {
        ctx.state.startup.autostart = platform::autostart_enabled();
        ctx.state.startup.autostart_loaded = true;
    }
    let before = ctx.prefs.clone();
    two_columns(
        ui,
        0.5,
        ctx,
        |ui, ctx| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::POWER, "Startup", None, |_| {});
                ui.add_space(8.0);
                if platform::AUTOSTART_SUPPORTED {
                    widgets::setting_row(ui, "Launch at login", "Open OpenVRX minimized when you sign in to Windows", |ui| {
                        let mut on = ctx.state.startup.autostart;
                        if widgets::toggle(ui, &mut on).changed() {
                            ctx.actions.push(AppAction::SetAutostart(on));
                        }
                    });
                }
                widgets::setting_row(ui, "Start the runtime with OpenVRX", "Launch it when the status window opens", |ui| {
                    widgets::toggle(ui, &mut ctx.prefs.start_runtime_on_launch)
                });
                widgets::setting_row(ui, "Open minimized", "Start in the taskbar instead of showing the status window", |ui| {
                    widgets::toggle(ui, &mut ctx.prefs.start_minimized)
                });
                widgets::setting_row(ui, "Start-up animation", "Play the logo animation when the status window opens", |ui| {
                    widgets::toggle(ui, &mut ctx.prefs.show_splash)
                });
                let mut guide = !ctx.prefs.guide_seen;
                widgets::setting_row(ui, "Show Getting Started", "Open the guide the next time OpenVRX starts", |ui| {
                    if widgets::toggle(ui, &mut guide).changed() {
                        ctx.prefs.guide_seen = !guide;
                    }
                });
            });
        },
        |ui, ctx| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::SIGN_OUT, "Shutdown", None, |_| {});
                ui.add_space(8.0);
                widgets::setting_row(
                    ui,
                    "Stop the runtime on exit",
                    "Shut it down when you close OpenVRX. Off: apps keep their devices after the status window closes.",
                    |ui| widgets::toggle(ui, &mut ctx.prefs.stop_runtime_on_exit),
                );
            });
            #[cfg(windows)]
            {
                ui.add_space(12.0);
                compat::show(ui, ctx);
            }
        },
    );
    if *ctx.prefs != before {
        ctx.actions.push(AppAction::SavePrefs);
    }
}

/// SteamVR's place: the OpenVR registration, programs that start the
/// runtime, SteamVR running at the same time, and the OpenXR runtime.
#[cfg(windows)]
mod compat {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use egui::{RichText, Ui};
    use openvrx_brand::icons;
    use openvrx_brand::theme::{palette, Tone};
    use openvrx_brand::widgets::{self, Btn};
    use openvrx_compat::steamvr::{self, Closed};
    use openvrx_compat::{openxr, Registration};

    use super::PageCtx;

    /// How long SteamVR may take to close by itself before the rest of it is
    /// ended by force.
    const GRACE: Duration = Duration::from_secs(10);
    /// How often the registration and the processes are looked at.
    const LOOK_EVERY: f64 = 1.0;

    /// What the card shows, looked at about once a second.
    #[derive(Default)]
    pub struct View {
        looked_at: Option<f64>,
        registration: Option<Registration>,
        steamvr: Vec<steamvr::SteamVrProcess>,
        openxr: (Option<PathBuf>, bool),
        /// Something that takes a while, on a thread of its own.
        work: Option<Arc<Mutex<Work>>>,
    }

    enum Work {
        Running(&'static str),
        Done(Tone, String),
    }

    impl View {
        fn look(&mut self, now: f64) {
            if self.looked_at.is_some_and(|then| now - then < LOOK_EVERY) {
                return;
            }
            self.looked_at = Some(now);
            let files = openvrx_compat::runtime_files();
            self.registration = Some(openvrx_compat::registration(&files, &openvrx_compat::data_folder()));
            self.steamvr = steamvr::processes().unwrap_or_else(|error| {
                tracing::debug!(%error, "the running processes can't be listed");
                Vec::new()
            });
            self.openxr = openxr::openxr_runtime(&files);
        }

        fn busy(&self) -> bool {
            self.work.as_ref().is_some_and(|work| matches!(*work.lock().unwrap_or_else(PoisonError::into_inner), Work::Running(_)))
        }

        /// Do `job` on a thread of its own; its answer is shown on the card.
        fn start(&mut self, what: &'static str, job: impl FnOnce() -> (Tone, String) + Send + 'static) {
            let work = Arc::new(Mutex::new(Work::Running(what)));
            let done = Arc::clone(&work);
            let started = std::thread::Builder::new().name("compat-ui".into()).spawn(move || {
                let answer = job();
                *done.lock().unwrap_or_else(PoisonError::into_inner) = Work::Done(answer.0, answer.1);
            });
            if let Err(error) = started {
                *work.lock().unwrap_or_else(PoisonError::into_inner) = Work::Done(Tone::Bad, format!("It can't be started: {error}"));
            }
            self.work = Some(work);
            self.looked_at = None;
        }
    }

    pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let now = ctx.now;
        ctx.state.startup.compat.look(now);
        widgets::card(ui, |ui| {
            widgets::card_header(ui, icons::VIRTUAL_REALITY, "Games made for SteamVR", None, |_| {});
            ui.add_space(8.0);
            settings(ui, ctx);
            ui.add_space(6.0);
            registration(ui, &ctx.state.startup.compat);
            steamvr_running(ui, ctx);
            ui.add_space(6.0);
            openxr_runtime(ui, ctx);
            work(ui, &ctx.state.startup.compat);
        });
        if ctx.state.startup.compat.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        } else {
            ui.ctx().request_repaint_after(Duration::from_secs_f64(LOOK_EVERY));
        }
    }

    fn settings(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let Some(mut config) = ctx.config() else {
            ui.label(RichText::new("Start the runtime to change these settings.").color(palette().text_dim));
            return;
        };
        let before = config.compat.clone();
        let wanted = &mut config.compat;
        widgets::setting_row(
            ui,
            "Act as SteamVR while OpenVRX runs",
            "Games started from Steam or a shortcut use OpenVRX. The runtime that was set before comes back when OpenVRX closes.",
            |ui| widgets::toggle(ui, &mut wanted.act_as_steamvr),
        );
        widgets::setting_row(
            ui,
            "Games start the runtime",
            "A game started while the runtime is off starts it, as SteamVR does. Off: the game is told that no VR is available.",
            |ui| widgets::toggle(ui, &mut wanted.start_runtime_for_programs),
        );
        widgets::setting_row(
            ui,
            "Warn when SteamVR runs too",
            "Both use the headset, so they get in each other's way. The warning shows here and in the headset.",
            |ui| widgets::toggle(ui, &mut wanted.warn_about_steamvr),
        );
        if config.compat != before {
            ctx.set_config(config);
        }
    }

    fn registration(ui: &mut Ui, view: &View) {
        let Some(registration) = &view.registration else { return };
        let text = match (&registration.first, registration.is_openvrx) {
            (_, true) => "OpenVRX".to_owned(),
            (Some(first), false) if first.join("bin").join("win64").join("vrserver.exe").is_file() => "SteamVR".to_owned(),
            (Some(first), false) => first.display().to_string(),
            (None, false) => "none".to_owned(),
        };
        widgets::kv(ui, "OpenVR runtime for games", text);
    }

    fn steamvr_running(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let view = &mut ctx.state.startup.compat;
        if !steamvr::runs(&view.steamvr) {
            return;
        }
        ui.add_space(6.0);
        widgets::callout(
            ui,
            icons::WARNING,
            Tone::Warn,
            "SteamVR is running. It and OpenVRX both use the headset, and while it runs games started from Steam use SteamVR.",
        );
        ui.add_space(4.0);
        let button = Btn::danger("Close SteamVR").icon(icons::STOP_CIRCLE).small();
        let clicked = ui.add_enabled(!view.busy(), button).on_hover_text("Asks SteamVR to close, and ends what is left of it after 10 s").clicked();
        if clicked {
            view.start("Closing SteamVR…", || match steamvr::close(GRACE) {
                Ok(closed) => closed_text(&closed),
                Err(error) => (Tone::Bad, format!("SteamVR's processes can't be listed: {error}")),
            });
        }
    }

    fn closed_text(closed: &Closed) -> (Tone, String) {
        if let Some((process, reason)) = closed.failed.first() {
            return (Tone::Bad, format!("{} of SteamVR still runs: {reason}", process.name));
        }
        match (closed.ended.len(), closed.forced.len()) {
            (0, 0) => (Tone::Info, "SteamVR wasn't running any more.".to_owned()),
            (_, 0) => (Tone::Ok, "SteamVR has closed.".to_owned()),
            (_, forced) => (Tone::Ok, format!("SteamVR has closed; {forced} of its processes had to be ended.")),
        }
    }

    fn openxr_runtime(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let view = &mut ctx.state.startup.compat;
        let (active, ours) = view.openxr.clone();
        let text = match (&active, ours) {
            (_, true) => "OpenVRX".to_owned(),
            (Some(active), false) => active.file_stem().map_or_else(|| active.display().to_string(), |s| s.to_string_lossy().into_owned()),
            (None, false) => "none".to_owned(),
        };
        widgets::kv(ui, "OpenXR runtime", text);
        // Only OpenVRX's own program knows the command; the app on its own
        // starts the runtime from another file.
        let program = std::env::current_exe().ok().filter(|me| ctx.daemon_exe.is_some_and(|runtime| same_file(me, runtime)));
        let label = if ours { "Put back the previous OpenXR runtime" } else { "Make OpenVRX the OpenXR runtime" };
        let button = Btn::secondary(label).icon(icons::SHIELD_WARNING).small();
        let hint = match &program {
            Some(_) => "Needs administrator rights: Windows asks first. Changes the runtime for all users of this PC.",
            None => "Only OpenVRX's installed program can do this.",
        };
        let clicked = ui.add_enabled(program.is_some() && !view.busy(), button).on_hover_text(hint).on_disabled_hover_text(hint).clicked();
        ui.label(RichText::new("Needs administrator rights.").small().color(palette().text_dim));
        if let (true, Some(program)) = (clicked, program) {
            let on = !ours;
            view.start("Waiting for Windows…", move || {
                let files = openvrx_compat::runtime_files();
                match openxr::change_as_administrator(&program, on, &files, &openvrx_compat::openxr_data_folder()) {
                    Ok(()) if on => (Tone::Ok, "OpenVRX is the OpenXR runtime now.".to_owned()),
                    Ok(()) => (Tone::Ok, "The previous OpenXR runtime is back.".to_owned()),
                    Err(text) => (Tone::Warn, text),
                }
            });
        }
    }

    fn work(ui: &mut Ui, view: &View) {
        let Some(work) = &view.work else { return };
        ui.add_space(6.0);
        match &*work.lock().unwrap_or_else(PoisonError::into_inner) {
            Work::Running(what) => {
                ui.horizontal(|ui| {
                    widgets::spinner(ui, 14.0);
                    ui.label(*what);
                });
            }
            Work::Done(tone, text) => widgets::callout(ui, icons::INFO, *tone, text),
        }
    }

    fn same_file(a: &Path, b: &Path) -> bool {
        a.parent().zip(b.parent()).is_some_and(|(a, b)| openvrx_compat::same_folder(a, b))
            && a.file_name().map(|n| n.to_ascii_lowercase()) == b.file_name().map(|n| n.to_ascii_lowercase())
    }
}
