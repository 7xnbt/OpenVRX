//! The pointer, and the PC's desktop away from the dashboard.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::desktop::{
    DesktopConfig, CURVATURE_RANGE, DETACHED_WIDTH_RANGE, HAND_LEAN_RANGE, HAND_WIDTH_RANGE, SCREEN_OPACITY_RANGE, SCROLL_SPEED_RANGE,
    THEATER_DISTANCE_RANGE, THEATER_WIDTH_RANGE,
};
use openvrx_config::headset::LASER_LENGTH_RANGE;
use openvrx_config::{DashboardConfig, Steadiness};

use super::{metres, percent};

/// How the pointer behaves.
pub(super) fn pointer_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::CURSOR_CLICK, "Pointer", None, |_| {});
        let desktop = &mut dashboard.desktop;
        widgets::setting_row(ui, "Steadiness", desktop.steadiness.detail(), |ui| {
            widgets::segmented(ui, "dashboard-steadiness", &mut desktop.steadiness, &Steadiness::ALL.map(|s| (s, s.label())))
        });
        widgets::more(ui, "dashboard-pointer", |ui| {
            percent(ui, "Scrolling speed", "", &mut desktop.scroll_speed, SCROLL_SPEED_RANGE);
            widgets::setting_row(ui, "Reverse scrolling", "", |ui| widgets::toggle(ui, &mut desktop.scroll_reversed));
            metres(ui, "Length", "", &mut dashboard.laser_length, LASER_LENGTH_RANGE);
        });
    });
}

/// The desktop as something in the room, in the theater and on a controller.
pub(super) fn screens_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let desktop = &mut dashboard.desktop;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::ARROW_SQUARE_OUT, "Desktop outside the dashboard", None, |ui| {
            if desktop.detached.place.is_some() && ui.add(Btn::ghost("Reset place").small()).clicked() {
                desktop.detached.place = None;
            }
        });
        percent(ui, "Opacity", "", &mut desktop.opacity, SCREEN_OPACITY_RANGE);
        widgets::setting_row(ui, "Keep in view", "In games too, with the dashboard closed", |ui| widgets::toggle(ui, &mut desktop.stays));
        // Out of view there is nothing to point at.
        ui.add_enabled_ui(desktop.stays, |ui| {
            let hint = "The game doesn't get the buttons of that hand meanwhile";
            widgets::setting_row_hint(ui, "Use it in games", "Point at it and pull the trigger", hint, |ui| {
                widgets::toggle(ui, &mut desktop.usable_in_games)
            });
        });
        let DesktopConfig { detached, theater, hand, .. } = desktop;
        widgets::fold(ui, "dashboard-detached", ["Detached desktop"; 2], |ui| {
            metres(ui, "Width", "", &mut detached.width, DETACHED_WIDTH_RANGE);
            percent(ui, "Curvature", "", &mut detached.curvature, CURVATURE_RANGE);
            widgets::setting_row(ui, "Follow me", "When you turn away from it", |ui| widgets::toggle(ui, &mut detached.follow));
        });
        widgets::fold(ui, "dashboard-theater", ["Theater screen"; 2], |ui| {
            metres(ui, "Theater distance", "", &mut theater.distance, THEATER_DISTANCE_RANGE);
            metres(ui, "Theater width", "", &mut theater.width, THEATER_WIDTH_RANGE);
            percent(ui, "Theater curvature", "", &mut theater.curvature, CURVATURE_RANGE);
        });
        widgets::fold(ui, "dashboard-hand", ["Desktop on a hand"; 2], |ui| {
            metres(ui, "Width on a hand", "", &mut hand.width, HAND_WIDTH_RANGE);
            widgets::setting_row(ui, "Tilt on a hand", "", |ui| {
                ui.add(widgets::slider(&mut hand.lean, HAND_LEAN_RANGE).suffix("°").decimals(0))
            });
        });
    });
}
