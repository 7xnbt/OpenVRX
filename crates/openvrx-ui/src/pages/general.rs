//! General: the hardware, the surroundings, notifications and importing
//! SteamVR settings.  The environment's and the notifications' look is in
//! Personalize.

use std::path::{Path, PathBuf};

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};

use super::personalize::Section;
use super::{two_columns, PageCtx};
use crate::app::{AppAction, Page, WindowKind};
use crate::platform;
use crate::prefs::NoticeLevel;

/// General page state.
#[derive(Default)]
pub struct State {
    import: Option<Result<String, String>>,
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let before = ctx.prefs.clone();
    two_columns(
        ui,
        0.55,
        ctx,
        |ui, ctx| {
            hardware_card(ui, ctx);
            environment_card(ui, ctx);
        },
        |ui, ctx| {
            notifications_card(ui, ctx);
            import_card(ui, ctx);
        },
    );
    if *ctx.prefs != before {
        ctx.actions.push(AppAction::SavePrefs);
    }
}

fn hardware_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::VIRTUAL_REALITY, "Hardware", Some("What the runtime drives when it starts"), |_| {});
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "OpenVRX uses the headsets, controllers, trackers and base stations that are plugged in, through SteamVR's \
                    drivers, which run inside OpenVRX.",
            )
            .color(p.text_dim),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add(Btn::secondary("Devices").icon(icons::VIRTUAL_REALITY).small()).clicked() {
                ctx.actions.push(AppAction::Navigate(Page::Devices));
            }
            if ui.add(Btn::secondary("Drivers").icon(icons::PUZZLE_PIECE).small()).clicked() {
                ctx.actions.push(AppAction::Navigate(Page::Drivers));
            }
        });
    });
}

fn environment_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::MOUNTAINS, "Surroundings", Some("What is around you when no application runs"), |_| {});
        ui.add_space(8.0);
        let env = &mut ctx.prefs.environment;
        widgets::setting_row(ui, "Show them", "Off: a plain backdrop in the theme's colors", |ui| widgets::toggle(ui, &mut env.enabled));
        ui.horizontal_wrapped(|ui| {
            if ui.add(Btn::secondary("Change its look").icon(icons::SLIDERS).small()).clicked() {
                ctx.actions.push(AppAction::Personalize(Section::Surroundings));
            }
            if ui.add(Btn::secondary("Display VR View").icon(icons::EYE).small()).clicked() {
                ctx.actions.push(AppAction::Open(WindowKind::VrView));
            }
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new("Shown in the VR View and, unless you choose others for it, in the headset.").font(font::regular(12.0)).color(p.text_faint),
        );
    });
}

fn notifications_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::BELL, "Notifications", Some("Problems and low batteries; with \u{201C}Everything\u{201D}, devices that come and go too"), |_| {});
        ui.add_space(8.0);
        let levels: Vec<(NoticeLevel, &str)> = NoticeLevel::ALL.iter().map(|level| (*level, level.label())).collect();
        widgets::segmented(ui, "notice-level-general", &mut ctx.prefs.notices.level, &levels);
        ui.add_space(6.0);
        if ui.add(Btn::secondary("Place, time and sound").icon(icons::SLIDERS).small()).clicked() {
            ctx.actions.push(AppAction::Personalize(Section::Notifications));
        }
    });
}

fn steamvr_settings_path() -> Option<PathBuf> {
    platform::steam_dir().map(|s| s.join("config").join("steamvr.vrsettings")).filter(|p| p.is_file())
}

fn import_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::DOWNLOAD_SIMPLE, "Import from SteamVR", Some("Bring over settings OpenVRX understands"), |_| {});
        ui.add_space(8.0);
        let path = steamvr_settings_path();
        match &path {
            Some(path) => {
                ui.add(egui::Label::new(RichText::new(path.display().to_string()).font(font::mono(12.0)).color(p.text_dim)).truncate());
            }
            None => {
                ui.label(RichText::new("No steamvr.vrsettings found in your Steam folder.").color(p.text_dim));
            }
        }
        ui.add_space(6.0);
        let enabled = path.is_some() && ctx.model.connected();
        let r = ui.add_enabled(enabled, Btn::secondary("Import settings").icon(icons::DOWNLOAD_SIMPLE).small());
        if !ctx.model.connected() {
            r.on_disabled_hover_text("Start the runtime first; it stores the imported settings.");
        } else if r.clicked() {
            if let Some(path) = path {
                ctx.state.general.import = Some(import(ctx, &path));
            }
        }
        match &ctx.state.general.import {
            Some(Ok(msg)) => widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, msg),
            Some(Err(msg)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, msg),
            None => {}
        }
    });
}

fn import(ctx: &mut PageCtx<'_>, path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let imported = openvrx_config::import_steamvr_settings(&text).map_err(|e| format!("Couldn't parse the SteamVR settings: {e}"))?;
    let Some(mut config) = ctx.config() else {
        return Err("The runtime's configuration isn't loaded yet.".into());
    };
    if imported.mapped.is_empty() {
        return Ok(format!("Nothing to import: none of the {} SteamVR settings have an OpenVRX equivalent yet.", imported.unsupported.len()));
    }
    for setting in &imported.mapped {
        setting.apply(&imported.config, &mut config);
    }
    config.validate().map_err(|e| format!("The imported values aren't valid: {e}"))?;
    ctx.set_config(config);
    let names: Vec<&str> = imported.mapped.iter().map(|s| s.label()).collect();
    Ok(format!(
        "Imported {}. {} other SteamVR setting{} have no OpenVRX equivalent yet.",
        names.join(" and "),
        imported.unsupported.len(),
        if imported.unsupported.len() == 1 { "" } else { "s" }
    ))
}
