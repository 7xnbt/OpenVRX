//! The pointer, and the desktop away from the dashboard.  The rows for where
//! the desktop is now are on its own page too.

use egui::Ui;
use openvrx_config::desktop::{
    CURVATURE_RANGE, DETACHED_WIDTH_RANGE, HAND_LEAN_RANGE, HAND_WIDTH_RANGE, SCREEN_OPACITY_RANGE, SCROLL_SPEED_RANGE, THEATER_DISTANCE_RANGE,
    THEATER_WIDTH_RANGE,
};
use openvrx_config::Steadiness;

use super::super::playing::percent;
use super::super::room::configure;
use super::super::rows::{group, Rows};
use super::super::widgets::Weight;
use super::{metres, span};
use crate::state::{Action, DesktopView, State};

/// What the width of a screen in the room means.
const WIDTH: &str = "For a wide picture. Upright ones are narrower.";

fn degrees(value: f32) -> String {
    // No "-0".
    format!("{}°", value.round() as i32)
}

/// How the pointer behaves, everywhere on the dashboard.
pub(super) fn pointer(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    group(ui, "Pointer", |ui, rows| {
        let shown = state.config.dashboard.desktop.steadiness;
        let selected = Steadiness::ALL.iter().position(|s| *s == shown);
        if let Some(index) = rows.choice(ui, "steadiness", "Pointer steadiness", shown.detail(), &Steadiness::ALL.map(Steadiness::label), selected) {
            act.push(configure("steadiness", Steadiness::ALL[index], |c, v| c.dashboard.desktop.steadiness = v));
        }
        let speed = span(SCROLL_SPEED_RANGE, 0.25);
        number!(ui, rows, state, act, "scroll-speed", "Scrolling speed", "With the stick or trackpad", dashboard.desktop.scroll_speed, speed, percent);
        switch!(ui, rows, state, act, "scroll-reversed", "Reverse scrolling", "Up scrolls down", dashboard.desktop.scroll_reversed);
    });
}

/// The desktop away from the dashboard, wherever that may be.
pub(super) fn screens(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    group(ui, "Desktop away from the dashboard", |ui, rows| everywhere(ui, rows, state, act));
    group(ui, "Detached desktop", |ui, rows| detached(ui, rows, state, act));
    group(ui, "Theater screen", |ui, rows| theater(ui, rows, state, act));
    group(ui, "Desktop on a hand", |ui, rows| hand(ui, rows, state, act));
}

/// The rows for where the desktop is now.
pub fn screen_rows(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    group(ui, "", |ui, rows| {
        match state.desktop.view {
            DesktopView::Theater => theater(ui, rows, state, act),
            DesktopView::Detached => detached(ui, rows, state, act),
            DesktopView::LeftHand | DesktopView::RightHand => hand(ui, rows, state, act),
            DesktopView::Panel => return,
        }
        everywhere(ui, rows, state, act);
    });
}

fn everywhere(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    number!(ui, rows, state, act, "screen-opacity", "Opacity", "", dashboard.desktop.opacity, span(SCREEN_OPACITY_RANGE, 0.05), percent);
    let detail = "While the dashboard is closed, over games too";
    switch!(ui, rows, state, act, "screen-stays", "Keep in view", detail, dashboard.desktop.stays);
    if state.config.dashboard.desktop.stays {
        let detail = "Point at it and pull the trigger. A game doesn't get that hand's buttons meanwhile.";
        switch!(ui, rows, state, act, "screen-usable", "Use it while the dashboard is closed", detail, dashboard.desktop.usable_in_games);
    }
}

fn theater(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let distance = span(THEATER_DISTANCE_RANGE, 0.1);
    number!(ui, rows, state, act, "theater-distance", "Distance", "", dashboard.desktop.theater.distance, distance, metres);
    number!(ui, rows, state, act, "theater-width", "Width", WIDTH, dashboard.desktop.theater.width, span(THEATER_WIDTH_RANGE, 0.1), metres);
    number!(ui, rows, state, act, "theater-curvature", "Curvature", "", dashboard.desktop.theater.curvature, span(CURVATURE_RANGE, 0.05), percent);
}

fn detached(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    number!(ui, rows, state, act, "detached-width", "Width", WIDTH, dashboard.desktop.detached.width, span(DETACHED_WIDTH_RANGE, 0.05), metres);
    let bend = span(CURVATURE_RANGE, 0.05);
    number!(ui, rows, state, act, "detached-curvature", "Curvature", "", dashboard.desktop.detached.curvature, bend, percent);
    let detail = "Off: it stays where it is in the room";
    switch!(ui, rows, state, act, "detached-follow", "Come along when I turn away", detail, dashboard.desktop.detached.follow);
    // Also here, for somebody who can't find it or its buttons any more.
    let detail = "Beside the dashboard, where it was at first";
    if state.desktop.view == DesktopView::Detached && rows.button(ui, "detached-bring", "Bring it back", detail, Weight::Plain, "Bring back", true) {
        act.push(Action::BringDesktop);
    }
}

fn hand(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    number!(ui, rows, state, act, "hand-width", "Width", "", dashboard.desktop.hand.width, span(HAND_WIDTH_RANGE, 0.05), metres);
    number!(ui, rows, state, act, "hand-lean", "Lean back", "", dashboard.desktop.hand.lean, span(HAND_LEAN_RANGE, 5.0), degrees);
}
