//! What is plugged into the PC, and why a headset among it can't be used.

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind};

use super::PageCtx;
use crate::app::AppAction;
use crate::backend::Command;
use crate::live::{headset_troubles, is_unused, panel_text, Fix, Trouble};

fn icon(kind: HardwareKind) -> &'static str {
    match kind {
        HardwareKind::Headset => icons::VIRTUAL_REALITY,
        HardwareKind::Controller => icons::GAME_CONTROLLER,
        HardwareKind::Tracker => icons::TARGET,
        HardwareKind::Receiver => icons::BROADCAST,
        HardwareKind::Other => icons::CUBE,
    }
}

/// The card with everything that is plugged in.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let model = ctx.model;
    let config = ctx.config();
    let troubles = headset_troubles(model, config.as_ref());
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PLUGS_CONNECTED, "Plugged in", None, |_| {});
        let items = match &model.live.hardware {
            None => {
                ui.label(RichText::new("Looking…").color(p.text_dim));
                return;
            }
            Some(Err(why)) => {
                ui.add(egui::Label::new(RichText::new(format!("It can't be told: {why}")).color(p.text_dim)).wrap());
                return;
            }
            Some(Ok(report)) => &report.items,
        };
        if items.is_empty() {
            ui.label(RichText::new("No VR device found on USB or Bluetooth").color(p.text_dim));
        }
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            let unused = is_unused(item, model, config.as_ref());
            row(ui, ctx, item, troubles.iter().find(|t| t.key == item.key), unused);
        }
    });
}

fn row(ui: &mut Ui, ctx: &mut PageCtx<'_>, item: &HardwareItem, trouble: Option<&Trouble>, unused: bool) {
    let p = palette();
    ui.horizontal(|ui| {
        widgets::icon_badge(ui, icon(item.kind), p.accent);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if item.kind == HardwareKind::Headset {
                let (text, tone) = match trouble.map(|t| t.tone) {
                    None if unused => ("Not in use", Tone::Neutral),
                    None => ("Usable", Tone::Ok),
                    Some(Tone::Neutral) => ("Starting", Tone::Neutral),
                    Some(Tone::Info) => ("Not in use", Tone::Info),
                    Some(_) => ("Can't be used yet", Tone::Warn),
                };
                widgets::pill(ui, text, tone);
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(RichText::new(&item.name).font(font::semibold(14.0)).color(p.text_strong)).truncate());
                let driver = match &item.driver {
                    DriverMatch::Installed { name, .. } => format!("driver {name}"),
                    DriverMatch::Missing { name, .. } => format!("driver {name} isn't installed"),
                    DriverMatch::Unknown => "no driver known".to_owned(),
                };
                let mut parts = vec![item.vendor.clone(), driver];
                parts.retain(|part| !part.is_empty());
                ui.add(egui::Label::new(RichText::new(parts.join(" · ")).font(font::regular(12.5)).color(p.text_dim)).wrap());
                if let Some(panel) = panel_text(&item.panel) {
                    ui.add(egui::Label::new(RichText::new(format!("Display: {panel}")).font(font::regular(12.5)).color(p.text_dim)).wrap());
                }
            });
        });
    });
    let Some(trouble) = trouble.filter(|t| t.tone != Tone::Neutral) else { return };
    widgets::callout(ui, icons::INFO, trouble.tone, &trouble.text);
    let label = trouble.fix.as_ref().map(|fix| match fix {
        Fix::AllowDrivers => "Use SteamVR's drivers",
        Fix::TurnOn(_) => "Turn the driver on",
        Fix::TryAgain(_) => "Try again",
    });
    if label.is_none() && !unused {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if label.is_some_and(|label| ui.add(Btn::secondary(label).small()).clicked()) {
            fix(ctx, trouble);
        }
        // Drivers has the switch that brings it back.
        let hint = "Settings, Drivers can turn it on again";
        if unused && ui.add(Btn::ghost("Don't tell me again").small()).on_hover_text(hint).clicked() {
            if let Some(mut config) = ctx.config() {
                config.drivers.tell_when_off = false;
                ctx.set_config(config);
            }
        }
    });
}

fn fix(ctx: &mut PageCtx<'_>, trouble: &Trouble) {
    let Some(change) = &trouble.fix else { return };
    if let Fix::TryAgain(name) = change {
        return ctx.actions.push(AppAction::Send(Command::TryDriver(name.clone())));
    }
    let Some(mut config) = ctx.config() else { return };
    match change {
        Fix::TurnOn(name) => config.drivers.disabled.retain(|n| n != name),
        Fix::AllowDrivers => config.drivers.allow_native_drivers = true,
        // It isn't a setting.
        Fix::TryAgain(_) => return,
    }
    ctx.set_config(config);
}
