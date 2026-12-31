//! Taking over SteamVR's settings: those for everything, and those that
//! single applications have.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::RuntimeConfig;

use super::NO_STEAM;
use crate::pages::apps::steamvr as applications;
use crate::pages::{display, PageCtx};

/// What came of an import: a line for the user, and what didn't come along.
type Done = (String, Vec<String>);

/// What the card remembers.
#[derive(Default)]
pub struct State {
    done: Option<Result<Done, String>>,
}

pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::SLIDERS, "Import settings", Some("Those that OpenVRX has too; SteamVR's own file is only read"), |_| {});
        ui.add_space(6.0);
        let has_file = ctx.state.steamvr.files().steamvr.is_some_and(|places| places.settings_file().is_file());
        if !has_file {
            super::note(ui, if ctx.state.steamvr.files().steamvr.is_some() { "SteamVR has no settings file on this PC." } else { NO_STEAM });
        }
        let button = |ui: &mut Ui| ui.add_enabled(has_file, Btn::secondary("Import").icon(icons::DOWNLOAD_SIMPLE).small()).clicked();
        if widgets::setting_row(ui, "For everything", "Render resolution and motion smoothing", button) {
            import(ctx, |text, _, config| everything(text, config));
        }
        let text = "Resolution, world scale, field of view, frame rate limit and motion smoothing of each game";
        if widgets::setting_row(ui, "For single applications", text, button) {
            import(ctx, single_applications);
        }
        match &ctx.state.steamvr.settings.done {
            None => {}
            Some(Err(why)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, why),
            Some(Ok((text, rest))) => {
                widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, text);
                if !rest.is_empty() {
                    let p = palette();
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

/// Read SteamVR's file, change the settings by it and use them.  `change`
/// gets the headset's refresh rate too.
fn import(ctx: &mut PageCtx<'_>, change: impl FnOnce(&str, f32, &mut RuntimeConfig) -> Result<Done, String>) {
    let run = || {
        let file = ctx.state.steamvr.files().steamvr.ok_or(NO_STEAM)?.settings_file();
        let text = std::fs::read_to_string(&file).map_err(|e| format!("{} can't be read: {e}", file.display()))?;
        let before = super::config(ctx)?;
        let mut config = before.clone();
        let hz = display::refresh_hz(&config, ctx.model);
        let done = change(&text, hz, &mut config).map_err(|e| format!("{} can't be understood: {e}", file.display()))?;
        if config != before {
            super::store(ctx, config)?;
        }
        Ok(done)
    };
    let done = run();
    ctx.state.steamvr.settings.done = Some(done);
}

fn everything(text: &str, config: &mut RuntimeConfig) -> Result<Done, String> {
    let imported = openvrx_config::import_steamvr_settings(text).map_err(|e| e.to_string())?;
    for setting in &imported.mapped {
        setting.apply(&imported.config, config);
    }
    let names: Vec<&str> = imported.mapped.iter().map(|s| s.label()).collect();
    let line = match names.as_slice() {
        [] => "SteamVR has no settings that OpenVRX could use.".to_owned(),
        [one] => format!("Took over {one}."),
        [first @ .., last] => format!("Took over {} and {last}.", first.join(", ")),
    };
    Ok((line, imported.unsupported.iter().map(|key| format!("{key}: OpenVRX has no such setting")).collect()))
}

fn single_applications(text: &str, hz: f32, config: &mut RuntimeConfig) -> Result<Done, String> {
    let import = applications::read(text, hz, config)?;
    applications::apply(&import, config);
    let line = match import.profiles.len() {
        0 => "SteamVR has no settings for single applications that OpenVRX could use.".to_owned(),
        1 => "Took over the settings of one application.".to_owned(),
        n => format!("Took over the settings of {n} applications."),
    };
    Ok((line, import.notes))
}
