//! SteamVR: taking over what the user set up there ([`boundary`],
//! [`bindings`], [`settings`]), and where the settings are that say how
//! OpenVRX stands in for it.  SteamVR's files are only read.

use std::path::PathBuf;

use egui::{vec2, RichText, Ui};
use openvrx_brand::theme::palette;
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_config::RuntimeConfig;
use openvrx_steamvr_import::Places;

use super::PageCtx;
use crate::app::{AppAction, Page, RuntimeView};
use crate::backend::Conn;
use crate::platform;

mod bindings;
pub mod boundary;
mod kept;
mod settings;
#[cfg(test)]
pub(crate) mod tests;

/// How often the runtime's file is read while no runtime runs, in seconds.
const READ_AGAIN: f64 = 1.0;

/// SteamVR page state.
#[derive(Default)]
pub struct State {
    pub boundary: boundary::State,
    bindings: bindings::State,
    settings: settings::State,
    files: Option<Files>,
    /// The settings in the runtime's file, and when they were read.
    stored: Option<(f64, Result<RuntimeConfig, String>)>,
}

/// Where files are read and kept.
#[derive(Debug, Clone)]
pub(crate) struct Files {
    /// SteamVR's; nothing without Steam.
    steamvr: Option<Places>,
    /// OpenVRX's own folder.
    own: PathBuf,
    /// The runtime's settings.
    config: PathBuf,
}

impl State {
    fn files(&mut self) -> Files {
        let of_this_pc = || Files {
            steamvr: platform::steam_dir().map(|steam| Places::new(&steam)),
            own: openvrx_core::logging::runtime_dir(),
            config: RuntimeConfig::default_path(),
        };
        self.files.get_or_insert_with(of_this_pc).clone()
    }

    /// Read SteamVR's files, and keep OpenVRX's, somewhere else: for tests
    /// and pictures.
    #[cfg(test)]
    pub(crate) fn in_folder(folder: &std::path::Path) -> Self {
        let steamvr = Some(Places::with_documents(&folder.join("steam"), Some(folder.join("documents"))));
        let own = folder.join("openvrx");
        let config = own.join("openvrx.toml");
        Self { files: Some(Files { steamvr, own, config }), ..Self::default() }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn is_in(&self, folder: &std::path::Path) -> bool {
        self.files.as_ref().is_some_and(|files| files.own.starts_with(folder))
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, metrics::gap(14.0));
        boundary::card(ui, ctx);
        bindings::card(ui, ctx);
        settings::card(ui, ctx);
        links_card(ui, ctx);
    });
}

/// The other settings that have to do with SteamVR.
fn links_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::LINK, "OpenVRX and SteamVR", Some("Other settings that have to do with it"), |_| {});
        ui.add_space(6.0);
        let links = [
            (Page::Startup, "Act as SteamVR", "Games made for SteamVR use OpenVRX; keep SteamVR from starting"),
            (Page::Drivers, "SteamVR's drivers", "What makes the headset work inside OpenVRX"),
        ];
        for (page, title, text) in links {
            let open = widgets::setting_row(ui, title, text, |ui| ui.add(Btn::secondary("Open").small()).clicked());
            if open {
                ctx.actions.push(AppAction::Navigate(page));
            }
        }
    });
}

/// The runtime's settings.  While no runtime runs, those in its file.
fn config(ctx: &mut PageCtx<'_>) -> Result<RuntimeConfig, String> {
    if ctx.model.connected() {
        ctx.state.steamvr.stored = None;
        return ctx.config().ok_or_else(|| "The runtime hasn't sent its settings yet.".to_owned());
    }
    if !is_stopped(ctx) {
        return Err("The runtime is starting or stopping. This is back in a moment.".to_owned());
    }
    let now = ctx.now;
    let state = &mut ctx.state.steamvr;
    let file = state.files().config;
    let read = || openvrx_config::load(&file).map_err(|e| format!("The settings can't be read: {e}"));
    match &state.stored {
        Some((when, stored)) if (0.0..READ_AGAIN).contains(&(now - when)) => stored.clone(),
        _ => state.stored.insert((now, read())).1.clone(),
    }
}

/// Use other settings: through the runtime, or in its file while it doesn't
/// run.
fn store(ctx: &mut PageCtx<'_>, config: RuntimeConfig) -> Result<(), String> {
    config.validate().map_err(|e| format!("The settings from SteamVR can't be used: {e}"))?;
    if ctx.model.connected() {
        ctx.set_config(config);
        return Ok(());
    }
    if !is_stopped(ctx) {
        return Err("The runtime is starting or stopping. Try again in a moment.".to_owned());
    }
    let file = ctx.state.steamvr.files().config;
    openvrx_config::save(&config, &file).map_err(|e| format!("The settings can't be saved: {e}"))?;
    tracing::info!(file = %file.display(), "took over settings of SteamVR without a runtime");
    ctx.state.steamvr.stored = None;
    Ok(())
}

/// No runtime runs that has the settings.
fn is_stopped(ctx: &PageCtx<'_>) -> bool {
    matches!(ctx.model.conn, Conn::Down(_)) && ctx.view == RuntimeView::Stopped
}

/// Something in a dim color, in as many lines as it needs.
fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(palette().text_dim)).wrap());
}

const NO_STEAM: &str = "Steam isn't installed on this PC, so there is nothing of SteamVR to take over.";
