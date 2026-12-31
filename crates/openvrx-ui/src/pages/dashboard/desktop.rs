//! The pointer, and the PC's desktop away from the dashboard.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::desktop::{
    DesktopConfig, CURVATURE_RANGE, DETACHED_WIDTH_RANGE, HAND_LEAN_RANGE, HAND_WIDTH_RANGE, SCREEN_OPACITY_RANGE, SCROLL_SPEED_RANGE,
    THEATER_DISTANCE_RANGE, THEATER_WIDTH_RANGE,
};
use openvrx_config::{DashboardConfig, Steadiness};

use super::{metres, percent};

/// What the width of a screen in the room means.
const WIDTH: &str = "For a wide picture. Upright ones are narrower.";

/// How the pointer behaves.
pub(super) fn pointer_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let desktop = &mut dashboard.desktop;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::CURSOR_CLICK, "Pointer", Some("The beam from your controller"), |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Pointer steadiness", desktop.steadiness.detail(), |ui| {
            widgets::segmented(ui, "dashboard-steadiness", &mut desktop.steadiness, &Steadiness::ALL.map(|s| (s, s.label())))
        });
        percent(ui, "Scrolling speed", "With the stick or trackpad", &mut desktop.scroll_speed, SCROLL_SPEED_RANGE);
        widgets::setting_row(ui, "Reverse scrolling", "Up scrolls down", |ui| widgets::toggle(ui, &mut desktop.scroll_reversed));
    });
}

/// The desktop as something in the room.
pub(super) fn detached_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let desktop = &mut dashboard.desktop;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::ARROW_SQUARE_OUT, "Detached desktop", Some("Hold its bar to move it"), |ui| {
            if desktop.detached.place.is_some() && ui.add(Btn::ghost("Reset place").small()).clicked() {
                desktop.detached.place = None;
            }
        });
        ui.add_space(4.0);
        metres(ui, "Detached width", WIDTH, &mut desktop.detached.width, DETACHED_WIDTH_RANGE);
        percent(ui, "Detached curvature", "", &mut desktop.detached.curvature, CURVATURE_RANGE);
        let detail = "Off: it stays where it is in the room";
        widgets::setting_row(ui, "Come along when I turn away", detail, |ui| widgets::toggle(ui, &mut desktop.detached.follow));
        percent(ui, "Desktop opacity", "On the theater screen and on a hand too", &mut desktop.opacity, SCREEN_OPACITY_RANGE);
        let detail = "While the dashboard is closed, over games too";
        widgets::setting_row(ui, "Keep in view", detail, |ui| widgets::toggle(ui, &mut desktop.stays));
        // Out of view there is nothing to point at.
        ui.add_enabled_ui(desktop.stays, |ui| {
            let detail = "Point at it and pull the trigger. A game doesn't get that hand's buttons meanwhile.";
            widgets::setting_row(ui, "Use it while the dashboard is closed", detail, |ui| widgets::toggle(ui, &mut desktop.usable_in_games));
        });
    });
}

/// The theater, and the desktop on a controller.
pub(super) fn theater_card(ui: &mut Ui, dashboard: &mut DashboardConfig) {
    let DesktopConfig { theater, hand, .. } = &mut dashboard.desktop;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PROJECTOR_SCREEN, "Theater and hand", Some("Where else the desktop can be"), |_| {});
        ui.add_space(4.0);
        metres(ui, "Theater distance", "", &mut theater.distance, THEATER_DISTANCE_RANGE);
        metres(ui, "Theater width", WIDTH, &mut theater.width, THEATER_WIDTH_RANGE);
        percent(ui, "Theater curvature", "", &mut theater.curvature, CURVATURE_RANGE);
        metres(ui, "Width on a hand", "", &mut hand.width, HAND_WIDTH_RANGE);
        widgets::setting_row(ui, "Lean on a hand", "Back, away from you", |ui| {
            ui.add(widgets::slider(&mut hand.lean, HAND_LEAN_RANGE).suffix("°").decimals(0))
        });
    });
}
