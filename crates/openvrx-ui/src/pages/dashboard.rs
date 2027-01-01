//! Dashboard: the panel in the headset that the system button opens.

use std::ops::RangeInclusive;

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::look::DashboardColors;
use openvrx_brand::theme::{palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::headset::{DASHBOARD_DISTANCE_RANGE, DASHBOARD_HEIGHT_RANGE, DASHBOARD_SCALE_RANGE};
use openvrx_config::{Covers, DashboardConfig, OpensOn, RailSide, TileSize};

use super::{runtime_required, two_columns, PageCtx};
use crate::backend::Command;

mod desktop;
mod preview;

/// The buttons in the page header.
pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let ready = ctx.model.connected();
    if ui.add_enabled(ready, Btn::secondary("Open in headset").icon(icons::SQUARES_FOUR)).clicked() {
        ctx.send(Command::ShowDashboard(true));
    }
    if ui.add_enabled(ready, Btn::ghost("Close")).clicked() {
        ctx.send(Command::ShowDashboard(false));
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if runtime_required(ui, ctx, "the dashboard's settings") {
        return;
    }
    let Some(mut config) = ctx.config() else { return };
    let before = config.dashboard.clone();
    let dashboard = &mut config.dashboard;
    two_columns(ui, 0.5, dashboard, place_card, look_card);
    two_columns(ui, 0.5, dashboard, desktop::pointer_card, library_card);
    two_columns(ui, 0.5, dashboard, desktop::screens_card, |ui, dashboard| layout_card(ui, ctx, dashboard));
    if config.dashboard != before {
        ctx.set_config(config);
    }
}

/// What the dashboard consists of, with a picture of it.
fn layout_card(ui: &mut Ui, ctx: &PageCtx<'_>, dashboard: &mut DashboardConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::LAYOUT, "Layout", None, |ui| {
            if dashboard.is_customized() && ui.add(Btn::ghost("Reset layout").small()).clicked() {
                dashboard.reset_layout();
            }
        });
        preview::show(ui, &ctx.prefs.look, dashboard);
        widgets::setting_row(ui, "Side buttons", "", |ui| {
            let sides = [(RailSide::Left, "Left"), (RailSide::Right, "Right")];
            widgets::segmented(ui, "dashboard-rail-side", &mut dashboard.layout.rail_side, &sides)
        });
        widgets::fold(ui, "dashboard-rail", ["Choose side buttons"; 2], |ui| rail(ui, dashboard));
        widgets::fold(ui, "dashboard-bar", ["Choose what is on the bar"; 2], |ui| bar(ui, dashboard));
    });
}

fn metres(ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range: RangeInclusive<f32>) {
    widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).suffix(" m").decimals(2)));
}

fn percent(ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range: RangeInclusive<f32>) {
    widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).percent()));
}

/// Which buttons are beside the panel, and in which order.
fn rail(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let p = palette();
    let layout = &mut dashboard.layout;
    for button in layout.listed() {
        let shown = layout.has(button);
        ui.horizontal(|ui| {
            if button.can_hide() {
                let (eye, hint) = if shown { (icons::EYE, "Hide") } else { (icons::EYE_SLASH, "Show") };
                if widgets::icon_button(ui, eye, hint).clicked() {
                    layout.show(button, !shown);
                }
            } else {
                ui.add_enabled(false, Btn::ghost("").icon(icons::LOCK_SIMPLE).small()).on_disabled_hover_text("Always there");
            }
            ui.label(RichText::new(button.label()).color(if shown { p.text } else { p.text_faint }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (down, icon, hint) in [(true, icons::ARROW_DOWN, "Further down"), (false, icons::ARROW_UP, "Further up")] {
                    let arrow = Btn::ghost("").icon(icon).small();
                    if ui.add_enabled(layout.can_shift(button, down), arrow).on_hover_text(hint).clicked() {
                        layout.shift(button, down);
                    }
                }
            });
        });
    }
}

/// What is on the bar below the panel.
fn bar(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let DashboardConfig { layout, clock, batteries, .. } = dashboard;
    for (title, detail, on) in [
        ("Monitors", "", &mut layout.monitors),
        ("Running game", "", &mut layout.game),
        ("Other programs", "", &mut layout.programs),
        ("Recenter", "", &mut layout.recenter),
        ("Camera", "If the headset has one", &mut layout.camera),
        ("Time", "", clock),
        ("Batteries", "", batteries),
        ("Sound", "", &mut layout.sound),
    ] {
        widgets::setting_row(ui, title, detail, |ui| widgets::toggle(ui, on));
    }
}

fn library_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let layout = &mut dashboard.layout;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::HOUSE, "Library", None, |_| {});
        widgets::setting_row(ui, "Tiles", "", |ui| {
            let sizes = [(TileSize::Small, "Small"), (TileSize::Normal, "Normal"), (TileSize::Large, "Large")];
            widgets::segmented(ui, "dashboard-tiles", &mut layout.tiles, &sizes)
        });
        widgets::setting_row(ui, "Pictures", "", |ui| {
            widgets::segmented(ui, "dashboard-covers", &mut layout.covers, &[(Covers::Wide, "Wide"), (Covers::Upright, "Upright")])
        });
        widgets::setting_row(ui, "Recent games on top", "", |ui| widgets::toggle(ui, &mut layout.shelf));
    });
}

fn look_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PAINT_BRUSH, "Look", None, |_| {});
        let hint = dashboard.colors.detail(&palette().swatches);
        widgets::setting_row_hint(ui, "Colors", "", hint, |ui| {
            widgets::segmented(ui, "dashboard-colors", &mut dashboard.colors, &DashboardColors::ALL.map(|c| (c, c.label())))
        });
        percent(ui, "Opacity", "", &mut dashboard.opacity, 0.0..=1.0);
        percent(ui, "Dim the game", "While the dashboard is open", &mut dashboard.dim, 0.0..=1.0);
    });
}

fn place_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    /// The same, with what this card changes as in a new installation.
    fn reset(now: &DashboardConfig) -> DashboardConfig {
        let DashboardConfig { enabled, distance, scale, height_offset, curvature, .. } = DashboardConfig::default();
        DashboardConfig { enabled, distance, scale, height_offset, curvature, ..now.clone() }
    }
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::SQUARES_FOUR, "Position", None, |ui| {
            let stock = reset(dashboard);
            if *dashboard != stock && ui.add(Btn::ghost("Reset").small()).clicked() {
                *dashboard = stock;
            }
        });
        widgets::setting_row(ui, "Open with the system button", "", |ui| widgets::toggle(ui, &mut dashboard.enabled));
        if !dashboard.enabled {
            widgets::callout(ui, icons::INFO, Tone::Info, "You can still open it from here and from the ≡ menu");
        }
        widgets::setting_row(ui, "Opens on", "", |ui| {
            let pages = [(OpensOn::Last, "Last page"), (OpensOn::Library, "Library"), (OpensOn::Desktop, "Desktop")];
            widgets::segmented(ui, "dashboard-opens-on", &mut dashboard.layout.opens_on, &pages)
        });
        metres(ui, "Distance", "", &mut dashboard.distance, DASHBOARD_DISTANCE_RANGE);
        percent(ui, "Size", "", &mut dashboard.scale, DASHBOARD_SCALE_RANGE);
        widgets::more(ui, "dashboard-position", |ui| {
            metres(ui, "Height", "", &mut dashboard.height_offset, DASHBOARD_HEIGHT_RANGE);
            percent(ui, "Curvature", "0% is flat", &mut dashboard.curvature, 0.0..=1.0);
        });
    });
}
