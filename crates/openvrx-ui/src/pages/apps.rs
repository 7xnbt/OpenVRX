//! Apps: the VR applications on this PC, what is running, and the settings an
//! application has for itself.

mod binding_editor;
mod bindings;
mod library;
mod limits;
mod picture;
mod steamvr;

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{vec2, Align, Layout, RichText, Sense, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_config::compat::CompatConfig;
use openvrx_config::{ApplicationProfile, RuntimeConfig};
use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::{ApplicationSource, SessionSummary};
use openvrx_ipc::switching::WaitingStart;

use super::{display, runtime_required, PageCtx};
use crate::backend::Command;
use crate::platform;

/// Apps page state.
#[derive(Default)]
pub struct State {
    search: String,
    new_key: String,
    /// The application whose own page is shown, by key.
    pub open: Option<String>,
    import: Option<Result<Vec<String>, String>>,
    /// The open dialog for a program to add.
    adding: Option<Receiver<Option<PathBuf>>>,
    /// The controller bindings of the application whose page is shown.
    bindings: bindings::State,
    /// The picture that is being chosen for an application.
    picture: picture::State,
}

/// The button in the page header.
pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let button = Btn::secondary("Refresh").icon(icons::ARROWS_CLOCKWISE);
    if ui.add_enabled(ctx.model.connected(), button).on_hover_text("Look for VR applications again").clicked() {
        ctx.send(Command::ListApplications);
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if runtime_required(ui, ctx, "your VR applications") {
        return;
    }
    let Some(mut config) = ctx.config() else {
        let why = ctx.model.config_error.as_deref().unwrap_or("Waiting for the runtime…");
        widgets::card(ui, |ui| widgets::empty_state(ui, icons::APP_WINDOW, "Settings unavailable", why));
        return;
    };
    add_chosen(ctx);
    let before = config.clone();
    picture::advance(ui, ctx, &mut config);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, metrics::gap(14.0));
        if let Some(key) = ctx.state.apps.open.clone() {
            one_application(ui, ctx, &mut config, &key);
        } else {
            running_card(ui, ctx, &mut config);
            library::card(ui, ctx);
            // Up here while games may start without VR.
            let elsewhere = Elsewhere::of(&before.compat);
            if elsewhere == Elsewhere::NoVr {
                games_card(ui, elsewhere, &mut config);
            }
            profiles_card(ui, ctx, &mut config);
            import_card(ui, ctx, &mut config);
            if elsewhere != Elsewhere::NoVr {
                games_card(ui, elsewhere, &mut config);
            }
        }
    });
    if config != before {
        ctx.set_config(config);
    }
}

/// The button that adds a program to the library.
fn add_button(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let button = Btn::secondary("Add a program").icon(icons::PLUS).small();
    let response = ui.add_enabled(ctx.state.apps.adding.is_none(), button);
    if response.on_hover_text("For VR programs that didn't come from Steam").clicked() {
        ctx.state.apps.adding = Some(platform::pick_file("Choose a VR program", &[("Programs", "*.exe")], None));
    }
}

/// Add the program that was chosen, once the dialog is closed.
fn add_chosen(ctx: &mut PageCtx<'_>) {
    let Some(adding) = &ctx.state.apps.adding else { return };
    match adding.try_recv() {
        Err(TryRecvError::Empty) => return,
        Ok(Some(program)) => ctx.send(Command::AddApplication(program)),
        Ok(None) | Err(TryRecvError::Disconnected) => {}
    }
    ctx.state.apps.adding = None;
}

// ---------------------------------------------------------------------------
// Running

fn running_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, config: &mut RuntimeConfig) {
    let p = palette();
    let model = ctx.model;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PLAY, "Running", Some("VR applications and overlays that use OpenVRX now"), |_| {});
        if let Some(waiting) = &model.live.waiting {
            waiting_row(ui, ctx, waiting);
        } else if model.live.sessions.is_empty() {
            ui.add_space(2.0);
            ui.label(RichText::new("None at the moment.").color(p.text_dim));
        }
        for (i, session) in model.live.sessions.iter().enumerate() {
            if i > 0 || model.live.waiting.is_some() {
                ui.separator();
            }
            session_row(ui, ctx, session);
        }
        ui.add_space(4.0);
        widgets::setting_row(ui, "Close the game that is running when another starts", CLOSE_RUNNING, |ui| {
            widgets::toggle(ui, &mut config.games.close_running)
        });
    });
}

/// What the switch about the running game does, for the user.
const CLOSE_RUNNING: &str = "It is asked to quit. If it doesn't, its window is closed after 5 seconds and it is ended 10 seconds later. \
                             It gets more time if it says that it needs some or asks something. A program that has left VR \
                             and isn't known to be a game may stay open. Off: it is only asked, and may stay open.";

/// A game that starts once the one before it is gone.
fn waiting_row(ui: &mut Ui, ctx: &mut PageCtx<'_>, waiting: &WaitingStart) {
    let p = palette();
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Btn::secondary("Cancel").icon(icons::X).small()).on_hover_text("Don't start it").clicked() {
                ctx.send(Command::CancelLaunch { key: waiting.key.clone(), name: waiting.name.clone() });
            }
            ui.add_space(6.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(RichText::new(&waiting.name).font(font::semibold(14.0)).color(p.text_strong)).truncate());
                ui.add(egui::Label::new(RichText::new(waiting.words()).font(font::regular(12.5)).color(p.text_dim)).wrap());
            });
        });
    });
}

/// A name for a program that has none.
fn session_name(session: &SessionSummary) -> &str {
    [session.name.as_str(), session.app_key.as_str()].into_iter().find(|name| !name.is_empty()).unwrap_or("(no name)")
}

fn session_row(ui: &mut Ui, ctx: &mut PageCtx<'_>, session: &SessionSummary) {
    let p = palette();
    let name = session_name(session);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Btn::secondary("Quit").icon(icons::STOP).small()).on_hover_text("Ask it to end").clicked() {
                ctx.send(Command::Quit { session: session.session, name: name.to_owned() });
            }
            if !session.app_key.is_empty() && widgets::icon_button(ui, icons::SLIDERS, "Its own settings").clicked() {
                ctx.state.apps.open = Some(session.app_key.clone());
            }
            ui.add_space(6.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(RichText::new(name).font(font::semibold(14.0)).color(p.text_strong)).truncate());
                ui.add(egui::Label::new(RichText::new(session_text(session)).font(font::regular(12.5)).color(p.text_dim)).wrap());
            });
        });
    });
}

/// What a session does, in a line.
fn session_text(session: &SessionSummary) -> String {
    let kind = match session.kind {
        AppKind::Scene => "Application",
        AppKind::Overlay => "Overlay",
        AppKind::Background => "In the background",
        AppKind::Utility => "Tool",
    };
    let mut parts = vec![kind.to_owned(), api_name(session.api).to_owned()];
    if session.kind == AppKind::Scene {
        parts.push(
            match session.state {
                SessionState::Idle => "waits for the headset",
                SessionState::Ready => "is starting",
                SessionState::Visible => "shown, without input",
                SessionState::Focused => "shown",
                SessionState::Stopping => "is ending",
            }
            .to_owned(),
        );
    }
    if session.render_size != [0, 0] {
        parts.push(format!("{:.0} fps", session.fps));
        parts.push(format!("{} × {} per eye", session.render_size[0], session.render_size[1]));
    }
    parts.join(" · ")
}

fn api_name(api: AppApi) -> &'static str {
    match api {
        AppApi::OpenVr => "OpenVR",
        AppApi::OpenXr => "OpenXR",
        AppApi::Native => "OpenVRX",
    }
}

// ---------------------------------------------------------------------------
// One application

/// Start it, or ask it to quit.
fn start_button(ui: &mut Ui, ctx: &mut PageCtx<'_>, key: &str) {
    let model = ctx.model;
    let name = model.live.name_of(key);
    if let Some(session) = model.live.sessions.iter().find(|s| s.app_key == key) {
        if ui.add(Btn::secondary("Quit").icon(icons::STOP)).clicked() {
            ctx.send(Command::Quit { session: session.session, name: name.to_owned() });
        }
        return;
    }
    let Some(entry) = model.live.library().iter().find(|a| a.key == key) else { return };
    let ready = entry.problem.is_none() && !entry.running;
    let response = ui.add_enabled(ready, Btn::primary("Start").icon(icons::PLAY));
    if response.clicked() {
        ctx.send(Command::Launch { key: key.to_owned(), name: name.to_owned() });
    }
    if !ready {
        response.on_disabled_hover_text(entry.problem.as_deref().unwrap_or("It is running already."));
    }
}

fn one_application(ui: &mut Ui, ctx: &mut PageCtx<'_>, config: &mut RuntimeConfig, key: &str) {
    let p = palette();
    let model = ctx.model;
    let entry = model.live.library().iter().find(|a| a.key == key);
    let name = model.live.name_of(key);
    if ui.add(Btn::ghost("All applications").icon(icons::CARET_LEFT).small()).clicked() {
        ctx.state.apps.open = None;
    }
    widgets::card(ui, |ui| {
        // The game's own art is the one rich thing on the page; everything
        // around it stays quiet.
        let width = ui.available_width();
        let height = library::banner_height(width, entry);
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        library::paint_banner(ui, rect, name, entry);
        ui.add_space(metrics::gap(12.0));
        ui.horizontal(|ui| {
            let button_room = 132.0;
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - button_room).max(120.0));
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.add(egui::Label::new(RichText::new(name).font(font::semibold(18.0)).color(p.text_strong)).wrap());
                if let Some(entry) = entry {
                    let source = match entry.source {
                        ApplicationSource::Steam => "From Steam",
                        ApplicationSource::Manifest => "Registered by a program",
                        ApplicationSource::User => "Added by you",
                    };
                    let apis: Vec<&str> = entry.apis.iter().map(|api| api_name(*api)).collect();
                    let text = if apis.is_empty() { source.to_owned() } else { format!("{source} · {}", apis.join(", ")) };
                    ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
                }
                if let Some(session) = model.live.sessions.iter().find(|s| s.app_key == key) {
                    library::live_rate(ui, session.fps);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| start_button(ui, ctx, key));
        });
        ui.add_space(metrics::gap(8.0));
        if let Some(problem) = entry.and_then(|e| e.problem.as_deref()) {
            widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
        }
        if let Some(entry) = entry {
            for note in &entry.notes {
                widgets::callout(ui, icons::INFO, Tone::Info, note);
            }
            ui.horizontal(|ui| {
                let mut enabled = entry.auto_launch;
                ui.add_enabled_ui(entry.problem.is_none() || enabled, |ui| {
                    if widgets::toggle(ui, &mut enabled).changed() {
                        ctx.send(Command::AutoLaunch { key: key.to_owned(), name: name.to_owned(), enabled });
                    }
                });
                ui.label(RichText::new("Start it together with OpenVRX").color(p.text));
                if entry.source == ApplicationSource::User {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let button = Btn::ghost("Remove from the library").icon(icons::TRASH).small();
                        if ui.add(button).on_hover_text("The program itself stays on the PC").clicked() {
                            ctx.send(Command::RemoveApplication { key: key.to_owned(), name: name.to_owned() });
                            ctx.state.apps.open = None;
                        }
                    });
                }
            });
        }
        if let Some(entry) = entry {
            picture::buttons(ui, &mut ctx.state.apps.picture, config, entry);
        }
        // What only matters when something goes wrong.
        if ctx.prefs.advanced {
            ui.add(egui::Label::new(RichText::new(key).font(font::mono(12.0)).color(p.text_faint)).truncate());
            if let Some(program) = entry.and_then(|e| e.executable.as_deref()) {
                ui.add(egui::Label::new(RichText::new(program).font(font::mono(12.0)).color(p.text_faint)).truncate()).on_hover_text(program);
            }
        }
    });
    widgets::card(ui, |ui| {
        let own = config.applications.get(key).is_some_and(ApplicationProfile::has_settings);
        widgets::card_header(
            ui,
            icons::SLIDERS,
            "Its own settings",
            Some("What is switched on here replaces the settings of the Video page"),
            |ui| {
                if own && ui.add(Btn::ghost("Remove all").icon(icons::TRASH).small()).clicked() {
                    config.remove_settings_of(key);
                }
            },
        );
        ui.add_space(6.0);
        let hz = display::refresh_hz(config, model);
        let mut profile = config.applications.get(key).cloned().unwrap_or_default();
        let before = profile.clone();
        limits::editor(ui, &mut profile, &config.compositor, hz);
        if profile != before {
            if profile == ApplicationProfile::default() {
                config.applications.remove(key);
            } else {
                config.applications.insert(key.to_owned(), profile);
            }
        }
    });
    let executable = entry.and_then(|e| e.executable.clone());
    bindings::card(ui, &mut ctx.state.apps.bindings, config, key, executable.as_deref());
}

// ---------------------------------------------------------------------------
// Applications with settings of their own

fn profiles_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, config: &mut RuntimeConfig) {
    let p = palette();
    let model = ctx.model;
    widgets::card(ui, |ui| {
        let detail = "Resolution, frame rate, field of view and world scale";
        widgets::card_header(ui, icons::SLIDERS, "Applications with their own settings", Some(detail), |_| {});
        ui.add_space(2.0);
        // One that only has a picture of the user's has no settings.
        let own: Vec<_> = config.applications.iter().filter(|(_, profile)| profile.has_settings()).collect();
        if own.is_empty() {
            ui.label(RichText::new("None yet. Choose an application above, or type its key here.").color(p.text_dim));
        }
        let mut remove = None;
        for (key, profile) in own {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button(ui, icons::TRASH, "Remove its settings").clicked() {
                        remove = Some(key.clone());
                    }
                    if ui.add(Btn::secondary("Change").small()).clicked() {
                        ctx.state.apps.open = Some(key.clone());
                    }
                    let n = limits::overrides(profile);
                    widgets::pill(ui, &format!("{n} setting{}", if n == 1 { "" } else { "s" }), Tone::Neutral);
                    ui.add_space(6.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let name = model.live.name_of(key);
                        ui.add(egui::Label::new(RichText::new(name).font(font::semibold(13.5)).color(p.text)).truncate());
                        if name != key {
                            ui.add(egui::Label::new(RichText::new(key).font(font::mono(11.5)).color(p.text_faint)).truncate());
                        }
                    });
                });
            });
        }
        if let Some(key) = remove {
            config.remove_settings_of(&key);
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let key = ctx.state.apps.new_key.trim().to_owned();
                if ui.add_enabled(!key.is_empty(), Btn::secondary("Add").icon(icons::PLUS).small()).clicked() {
                    ctx.state.apps.open = Some(key);
                    ctx.state.apps.new_key.clear();
                }
                let width = ui.available_width();
                ui.add(widgets::text_field(&mut ctx.state.apps.new_key, "Key, for example steam.app.620980").desired_width(width));
            });
        });
    });
}

// ---------------------------------------------------------------------------
// Import

fn steamvr_settings() -> Option<PathBuf> {
    platform::steam_dir().map(|steam| steam.join("config").join("steamvr.vrsettings")).filter(|path| path.is_file())
}

fn import_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, config: &mut RuntimeConfig) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::DOWNLOAD_SIMPLE, "Import from SteamVR", Some("The settings SteamVR has for single applications"), |_| {});
        ui.add_space(2.0);
        if ui.add(Btn::secondary("Import").icon(icons::DOWNLOAD_SIMPLE).small()).clicked() {
            let hz = display::refresh_hz(config, ctx.model);
            let result = import(hz, config);
            ctx.state.apps.import = Some(result);
        }
        ui.label(RichText::new("SteamVR's own file is only read.").font(font::regular(12.5)).color(p.text_dim));
        match &ctx.state.apps.import {
            None => {}
            Some(Err(why)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, why),
            Some(Ok(lines)) => {
                let (first, rest) = lines.split_first().map_or(("", [].as_slice()), |(first, rest)| (first.as_str(), rest));
                widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, first);
                if !rest.is_empty() {
                    let title = format!("{} not taken over as they are", rest.len());
                    egui::CollapsingHeader::new(RichText::new(title).color(p.text)).id_salt("import-notes").show(ui, |ui| {
                        for line in rest {
                            ui.add(egui::Label::new(RichText::new(line).font(font::regular(12.5)).color(p.text_dim)).wrap());
                        }
                    });
                }
            }
        }
    });
}

/// Import the settings of applications; the first line says what came of it,
/// the others what didn't come along.
fn import(hz: f32, config: &mut RuntimeConfig) -> Result<Vec<String>, String> {
    let path = steamvr_settings().ok_or("SteamVR has no settings file on this PC.")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{} can't be read: {e}", path.display()))?;
    let import = steamvr::read(&text, hz, config).map_err(|e| format!("{} can't be understood: {e}", path.display()))?;
    steamvr::apply(&import, config);
    let mut lines = vec![match import.profiles.len() {
        0 => "SteamVR has no settings for single applications that OpenVRX could use.".to_owned(),
        1 => "Took over the settings of one application.".to_owned(),
        n => format!("Took over the settings of {n} applications."),
    }];
    lines.extend(import.notes);
    Ok(lines)
}

// ---------------------------------------------------------------------------
// How games get here

/// What a game uses that is started from Steam or a shortcut, not in the
/// library, while OpenVRX is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elsewhere {
    OpenVrx,
    /// SteamVR can't start, and OpenVRX doesn't stand in for it.
    NoVr,
    SteamVr,
}

impl Elsewhere {
    pub fn of(compat: &CompatConfig) -> Elsewhere {
        match (compat.act_as_steamvr, compat.keep_steamvr_from_starting) {
            (true, _) => Elsewhere::OpenVrx,
            (false, true) => Elsewhere::NoVr,
            (false, false) => Elsewhere::SteamVr,
        }
    }

    /// The same for the user.
    pub fn text(self) -> &'static str {
        match self {
            Elsewhere::OpenVrx => "Games started from Steam or a shortcut use OpenVRX while it is open.",
            Elsewhere::NoVr => {
                "Games started from Steam or a shortcut have no VR at the moment: OpenVRX keeps SteamVR from starting and doesn't stand in for it."
            }
            Elsewhere::SteamVr => "Games started from Steam or a shortcut use SteamVR.",
        }
    }
}

/// What the switch that changes it does.
pub const ACT_AS_STEAMVR: &str =
    "OpenVRX can act as SteamVR while it is open. What was set before comes back when it closes.";

fn games_card(ui: &mut Ui, elsewhere: Elsewhere, config: &mut RuntimeConfig) {
    let p = palette();
    let dim = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).color(p.text_dim));
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::STACK, "Games started elsewhere", Some("From Steam or a shortcut, not in the library"), |_| {});
        ui.add_space(2.0);
        if elsewhere == Elsewhere::NoVr {
            widgets::callout(ui, icons::WARNING, Tone::Warn, elsewhere.text());
        } else {
            dim(ui, elsewhere.text());
        }
        if elsewhere != Elsewhere::OpenVrx {
            dim(ui, ACT_AS_STEAMVR);
            if ui.add(Btn::secondary("Act as SteamVR").icon(icons::VIRTUAL_REALITY).small()).clicked() {
                config.compat.act_as_steamvr = true;
            }
            ui.add_space(2.0);
        }
        dim(
            ui,
            "Games made for OpenXR use the PC's OpenXR runtime, which is set under Startup / Shutdown. \
             Compatibility is early: many games haven't been tried.",
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_games_from_steam_use_goes_by_the_settings() {
        let of = |act_as_steamvr, keep_steamvr_from_starting| {
            Elsewhere::of(&CompatConfig { act_as_steamvr, keep_steamvr_from_starting, ..CompatConfig::default() })
        };
        assert_eq!(Elsewhere::of(&CompatConfig::default()), Elsewhere::NoVr, "as installed");
        assert_eq!((of(true, true), of(true, false)), (Elsewhere::OpenVrx, Elsewhere::OpenVrx));
        assert_eq!((of(false, true), of(false, false)), (Elsewhere::NoVr, Elsewhere::SteamVr));
    }

    #[test]
    fn a_session_is_described_by_what_is_known_about_it() {
        let mut session = SessionSummary {
            session: 1,
            api: AppApi::OpenXr,
            kind: AppKind::Scene,
            name: String::new(),
            app_key: "test.game".into(),
            pid: 1,
            state: SessionState::Focused,
            fps: 89.7,
            render_size: [2016, 2240],
        };
        assert_eq!(session_text(&session), "Application · OpenXR · shown · 90 fps · 2016 × 2240 per eye");
        assert_eq!(session_name(&session), "test.game");
        // Before its first frame there is no frame rate either.
        session.render_size = [0, 0];
        session.state = SessionState::Ready;
        assert_eq!(session_text(&session), "Application · OpenXR · is starting");
    }
}
