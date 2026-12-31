//! Startup / Shutdown: what happens when the PC and OpenVRX start and stop,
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
    /// When that was read last.
    autostart_read: Option<f64>,
    compat: compat::View,
}

/// What starts with the PC and with OpenVRX, and how.
pub(super) fn starting(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if platform::AUTOSTART_SUPPORTED {
        // The system's own list of startup apps changes it too.
        let state = &mut ctx.state.startup;
        if state.autostart_read.is_none_or(|at| ctx.now - at >= 1.0) {
            state.autostart = platform::autostart_enabled();
            state.autostart_read = Some(ctx.now);
        }
        let when = if cfg!(windows) { "Open OpenVRX minimized when you sign in to Windows" } else { "Open OpenVRX minimized when you sign in" };
        widgets::setting_row(ui, "Launch at login", when, |ui| {
            let mut on = ctx.state.startup.autostart;
            if widgets::toggle(ui, &mut on).changed() {
                ctx.actions.push(AppAction::SetAutostart(on));
            }
        });
    }
    widgets::setting_row(ui, "Start the runtime with OpenVRX", "Launch it when the status window opens", |ui| {
        widgets::toggle(ui, &mut ctx.prefs.start_runtime_on_launch)
    });
    let instead = if cfg!(windows) { "Start in the taskbar instead of showing the status window" } else { "Start without showing the status window" };
    widgets::setting_row(ui, "Open minimized", instead, |ui| widgets::toggle(ui, &mut ctx.prefs.start_minimized));
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let before = ctx.prefs.clone();
    two_columns(
        ui,
        0.5,
        ctx,
        |ui, ctx| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::POWER, "Startup", None, |_| {});
                ui.add_space(8.0);
                starting(ui, ctx);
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
                let off = if platform::PREVIEW {
                    "Off: it keeps running when OpenVRX closes."
                } else {
                    "Off: it keeps running for games, and ends when SteamVR starts while nothing uses it."
                };
                widgets::setting_row(
                    ui,
                    "Stop the runtime on exit",
                    off,
                    |ui| widgets::toggle(ui, &mut ctx.prefs.stop_runtime_on_exit),
                );
            });
            // There are no games for it on macOS.
            if !platform::PREVIEW {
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
    use openvrx_config::compat::CompatConfig;
    use openvrx_config::RuntimeConfig;

    use super::PageCtx;
    use crate::app::{AppAction, RuntimeView};
    use crate::backend::Conn;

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
        /// The settings in the runtime's file, or why they can't be read.
        /// Only read while no runtime runs.
        stored: Option<Result<CompatConfig, String>>,
        /// Something that takes a while, on a thread of its own.
        work: Option<Arc<Mutex<Work>>>,
    }

    enum Work {
        Running(&'static str),
        Done(Tone, String),
    }

    impl View {
        fn look(&mut self, now: f64, stopped: bool) {
            if !stopped {
                self.stored = None;
            } else if self.stored.is_none() {
                self.looked_at = None;
            }
            if self.looked_at.is_some_and(|then| now - then < LOOK_EVERY) {
                return;
            }
            self.looked_at = Some(now);
            let files = openvrx_compat::runtime_files();
            self.registration = Some(openvrx_compat::registration(&files, &openvrx_compat::data_folder()));
            match steamvr::processes() {
                Ok(processes) => self.steamvr = processes,
                // What was seen last is a better guess than none.
                Err(error) => tracing::debug!(%error, "the running processes can't be listed"),
            }
            self.stored = stopped.then(|| openvrx_config::load(&RuntimeConfig::default_path()).map(|c| c.compat).map_err(|e| e.to_string()));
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
        let stopped = no_runtime(&ctx.model.conn, ctx.view);
        ctx.state.startup.compat.look(now, stopped);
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

    /// Whether no runtime runs that has the settings: then they are changed in
    /// its file, which it reads when it starts.
    fn no_runtime(conn: &Conn, view: RuntimeView) -> bool {
        matches!(conn, Conn::Down(_)) && view == RuntimeView::Stopped
    }

    fn settings(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let note = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).color(palette().text_dim));
        if ctx.model.connected() {
            let Some(mut config) = ctx.config() else {
                note(ui, "The runtime hasn't sent its settings yet.");
                return;
            };
            if rows(ui, &mut config.compat) {
                ctx.set_config(config);
            }
            return;
        }
        match ctx.state.startup.compat.stored.clone() {
            Some(Ok(mut compat)) => {
                if rows(ui, &mut compat) {
                    match store(&RuntimeConfig::default_path(), compat.clone()) {
                        Ok(()) => {
                            ctx.state.startup.compat.stored = Some(Ok(compat.clone()));
                            ctx.actions.push(AppAction::CompatStored(compat));
                        }
                        Err(error) => ctx.notify(Tone::Bad, "Couldn't save the change", error),
                    }
                }
            }
            Some(Err(error)) => widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("The settings can't be read: {error}")),
            None => {
                note(ui, "The runtime is starting or stopping. These settings are back in a moment.");
            }
        }
    }

    /// Change the settings in the runtime's file.  The rest of it stays as it
    /// is now.
    fn store(file: &Path, compat: CompatConfig) -> Result<(), String> {
        let mut config = openvrx_config::load(file).map_err(|e| e.to_string())?;
        config.compat = compat;
        openvrx_config::save(&config, file).map_err(|e| e.to_string())?;
        tracing::info!(file = %file.display(), "the settings for SteamVR's place were changed without a runtime");
        Ok(())
    }

    /// The settings themselves.  True when the user has changed one.
    fn rows(ui: &mut Ui, wanted: &mut CompatConfig) -> bool {
        let before = wanted.clone();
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
        // Without the first setting, nothing is left that Steam's games could use.
        let text = if cfg!(target_os = "linux") {
            "While OpenVRX is open, or a game or an overlay you opened uses it, SteamVR is closed again within a few seconds when it starts. \
             Linux has no way to keep it from starting."
        } else if wanted.act_as_steamvr {
            "While OpenVRX is open, or a game or an overlay you opened uses it, Windows refuses to run SteamVR. Steam can't update SteamVR meanwhile."
        } else {
            "While OpenVRX is open, or a game or an overlay you opened uses it, Windows refuses to run SteamVR, so games started from Steam \
             have no VR unless OpenVRX acts as SteamVR. Steam can't update SteamVR meanwhile."
        };
        widgets::setting_row(ui, "Keep SteamVR from starting", text, |ui| widgets::toggle(ui, &mut wanted.keep_steamvr_from_starting));
        widgets::setting_row(
            ui,
            "Warn when SteamVR runs too",
            "Both use the headset, so they get in each other's way. The warning shows here and in the headset.",
            |ui| widgets::toggle(ui, &mut wanted.warn_about_steamvr),
        );
        *wanted != before
    }

    fn has_steamvr(folder: &Path) -> bool {
        folder.join("bin").join(if cfg!(windows) { "win64/vrserver.exe" } else { "linux64/vrserver" }).is_file()
    }

    fn registration(ui: &mut Ui, view: &View) {
        let Some(registration) = &view.registration else { return };
        let text = match (&registration.first, registration.is_openvrx) {
            (_, true) => "OpenVRX".to_owned(),
            (Some(first), false) if has_steamvr(first) => "SteamVR".to_owned(),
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
        // On Linux it is a file of the user's, which this program changes.
        let asks = cfg!(windows);
        // Only OpenVRX's own program knows the command; the app on its own
        // starts the runtime from another file.
        let program = std::env::current_exe().ok().filter(|me| !asks || ctx.daemon_exe.is_some_and(|runtime| same_file(me, runtime)));
        let label = if ours { "Put back the previous OpenXR runtime" } else { "Make OpenVRX the OpenXR runtime" };
        let button = Btn::secondary(label).icon(if asks { icons::SHIELD_WARNING } else { icons::SWAP }).small();
        let hint = match &program {
            Some(_) if !asks => "Changes the runtime for your programs. It can be put back here.",
            Some(_) => "Needs administrator rights: Windows asks first. Changes the runtime for all users of this PC.",
            None => "Only OpenVRX's installed program can do this.",
        };
        let clicked = ui.add_enabled(program.is_some() && !view.busy(), button).on_hover_text(hint).on_disabled_hover_text(hint).clicked();
        if asks {
            ui.label(RichText::new("Needs administrator rights.").small().color(palette().text_dim));
        }
        if let (true, Some(program)) = (clicked, program) {
            let on = !ours;
            view.start(if asks { "Waiting for Windows…" } else { "Changing the OpenXR runtime…" }, move || {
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

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn without_a_runtime_the_settings_are_changed_in_its_file() {
            let down = Conn::Down("nobody is there".into());
            assert!(no_runtime(&down, RuntimeView::Stopped));
            // It has read the file already, or is about to.
            assert!(!no_runtime(&down, RuntimeView::Starting) && !no_runtime(&down, RuntimeView::Stopping));
            assert!(!no_runtime(&Conn::Connecting, RuntimeView::Stopped) && !no_runtime(&Conn::Connected, RuntimeView::Running));

            let folder = std::env::temp_dir().join(format!("openvrx-ui-stored-{}", std::process::id()));
            let file = folder.join("openvrx.toml");
            let mut wanted = CompatConfig { keep_steamvr_from_starting: false, ..CompatConfig::default() };
            store(&file, wanted.clone()).unwrap();
            assert_eq!(openvrx_config::load(&file).unwrap(), RuntimeConfig { compat: wanted.clone(), ..RuntimeConfig::default() });

            // What else is in the file stays.
            let mut config = openvrx_config::load(&file).unwrap();
            config.compositor.render_scale = 1.5;
            openvrx_config::save(&config, &file).unwrap();
            wanted.act_as_steamvr = true;
            store(&file, wanted.clone()).unwrap();
            config.compat = wanted.clone();
            assert_eq!(openvrx_config::load(&file).unwrap(), config);

            // One that can't be read isn't replaced.
            std::fs::write(&file, "render_scale = = 2").unwrap();
            assert!(store(&file, wanted).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "render_scale = = 2");
            std::fs::remove_dir_all(&folder).unwrap();
        }
    }
}
