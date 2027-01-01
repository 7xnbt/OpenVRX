//! The play area, seen from above, and what can be changed about it without
//! taking the headset off.  While there is none, or when it is set up again,
//! it goes step by step ([`steps`]).

use egui::{pos2, vec2, Align2, Color32, Rect, Ui};
use glam::{Vec2, Vec3};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_config::RuntimeConfig;
use openvrx_room_setup::picture::Map;
use openvrx_room_setup::{length_text, set_up_there, Lying, RoomSetup, SetupPlace};

use super::rows;
use super::widgets::{self, Weight, BODY, BUTTON, SMALL};
use super::{HEADER, MARGIN};
use crate::placement::PANEL;
use crate::state::{Action, Edit, Floor, Page, Section, SetupStep, State};

mod steps;

/// Where somebody finds the play area they have already.
const IMPORT: &str = "SteamVR's boundary is imported on the PC, in Settings, Import from SteamVR.";

/// Show it.
pub fn room(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let page = Rect::from_min_max(pos2(MARGIN, HEADER + 20.0), pos2(PANEL.x - MARGIN, PANEL.y - 20.0));
    let Some(setup) = &state.room.setup else {
        widgets::spinner(ui, page.center(), 20.0);
        return;
    };
    if let Some(place) = state.room.elsewhere {
        elsewhere(ui, page, place, act);
        return;
    }
    if let Some(wizard) = &state.room.wizard {
        steps::steps(ui, state, wizard, act);
        return;
    }
    let side = page.height();
    let map = Rect::from_min_size(page.min, vec2(side, side));
    let shown = Map { user: user(state), hands: state.room.hands.clone(), ..Map::of(setup) };
    shown.paint(ui.painter(), map, SMALL);
    if let Floor::Measuring(part) = state.room.floor {
        meter(ui, map, part);
    }

    let right = Rect::from_min_max(pos2(map.right() + 24.0, HEADER), pos2(page.right(), PANEL.y - 2.0));
    rows::scrolled(ui, right, "room-rows", |ui| {
        ui.add_space(20.0);
        match &state.room.floor {
            Floor::Measuring(_) => measuring(ui, act),
            Floor::Unsure(lying) => unsure(ui, lying, act),
            // With the headset itself it is only measured in the setup.
            _ => changes(ui, state, setup, act),
        }
    });
}

/// The room is set up by the other app at the moment.
fn elsewhere(ui: &Ui, page: Rect, place: SetupPlace, act: &mut Vec<Action>) {
    let p = palette();
    let (title, text) = set_up_there(place);
    let middle = page.center() - vec2(0.0, 30.0);
    widgets::icon(ui, middle - vec2(0.0, 74.0), icons::DESKTOP, 56.0, p.accent);
    widgets::line(ui, middle, Align2::CENTER_CENTER, title, font::semibold(26.0), p.text_strong, page.width());
    widgets::line(ui, middle + vec2(0.0, 36.0), Align2::CENTER_CENTER, text, font::regular(BODY + 1.0), p.text, page.width());
    let label = "Set it up here instead";
    let size = vec2(widgets::button_width(ui, false, label), BUTTON);
    if widgets::button(ui, Rect::from_center_size(middle + vec2(0.0, 98.0), size), "setup-here", Weight::Plain, "", label, true) {
        act.push(Action::SetUpRoom(SetupStep::TakeOver));
    }
}

/// Where the user is on the map, and the heading.
fn user(state: &State) -> Option<(Vec2, f32)> {
    state.room.seen.head.map(|(place, yaw)| (Vec2::new(place.x, place.z), yaw))
}

/// How far measuring the floor is, across the top of a picture.
fn meter(ui: &Ui, rect: Rect, part: f32) {
    let bar = Rect::from_min_size(rect.left_top() + vec2(14.0, 14.0), vec2(rect.width() - 28.0, 10.0));
    openvrx_brand::widgets::paint_meter(ui.painter(), bar, part, palette().accent);
}

/// Something to read, in as many lines as it needs.
fn note(ui: &mut Ui, text: &str, color: Color32) {
    let galley = widgets::lay_out(ui, text, font::regular(SMALL + 1.0), color, ui.available_width() - 8.0, 5);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), galley.size().y + 14.0));
    ui.painter().galley(rect.min + vec2(4.0, 4.0), galley, color);
}

/// Everything about a play area that is there.
fn changes(ui: &mut Ui, state: &State, setup: &RoomSetup, act: &mut Vec<Action>) {
    let seen = state.room.seen;
    let stationary = setup.stationary_radius().is_some();
    let drawn = setup.chaperone.len() >= 3 && !stationary;
    if let Floor::Failed(reason) = &state.room.floor {
        note(ui, reason, palette().warn);
    }
    rows::group(ui, "", |ui, rows| {
        let kind = format!("{}, {}", setup.kind_name(), setup.shape_text());
        if rows.button(ui, "set-up", "Your play area", &kind, Weight::Main, "Set up again", true) {
            act.push(Action::SetUpRoom(SetupStep::Start { only_edge: false }));
        }
        if setup.floor_height.is_some() && rows.button(ui, "new-edge", "Boundary", "The floor stays as it is", Weight::Plain, "Change", true) {
            act.push(Action::SetUpRoom(SetupStep::Start { only_edge: true }));
        }
    });
    rows::group(ui, "Adjust", |ui, rows| {
        let center = if drawn { "Where you stand, facing where you look" } else { "The area comes to where you stand and look" };
        if rows.button(ui, "center", "Center", center, Weight::Plain, "Center", seen.head.is_some()) {
            act.push(Action::CenterRoom);
        }
        if rows.button(ui, "front", "Front", "Only turn it to where you look", Weight::Plain, "Turn", seen.head.is_some()) {
            act.push(Action::TurnFront);
        }
        let floor = match (setup.floor_height, seen.head) {
            // To 5 cm: the numbers would never stand still.
            (Some(floor), Some((Vec3 { y, .. }, _))) => format!("{} below the headset", length_text(((y - floor) * 20.0).round() / 20.0)),
            (Some(_), None) => "It has been measured".to_owned(),
            (None, _) => "It was never measured".to_owned(),
        };
        if rows.button(ui, "floor", "Height of the floor", &floor, Weight::Plain, "Measure", seen.controllers > 0) {
            act.push(Action::MeasureFloor(true));
        }
        if drawn {
            let detail = if setup.play_area_fits() { "The largest rectangle in your boundary" } else { "It reaches past your boundary" };
            if rows.button(ui, "fit-room", "Area for games", detail, Weight::Plain, "Fit", true) {
                act.push(Action::FitRoom);
            }
        }
        if rows.button(ui, "undo-room", "Undo", "Back to the room before the last change", Weight::Plain, "Undo", state.room.undo.is_some()) {
            act.push(Action::RestoreRoom);
        }
    });
    rows::group(ui, "", |ui, rows| {
        let boundary = &state.config.boundary;
        let detail = boundary.stays_away().unwrap_or("When you come close to it");
        if let Some(on) = rows.toggle(ui, "boundary", "Show the boundary", detail, boundary.enabled) {
            act.push(configure("boundary.enabled", on, |c, v| c.boundary.show(v)));
        }
        if rows.button(ui, "boundary-look", "Look of the boundary", "Style, color and distance", Weight::Plain, "Change", true) {
            act.push(Action::Show(Page::Settings(Section::Boundary)));
        }
    });
    note(ui, IMPORT, palette().text_dim);
}

/// Only the floor is being measured.
fn measuring(ui: &mut Ui, act: &mut Vec<Action>) {
    rows::group(ui, "Measuring the floor", |ui, rows| {
        if rows.button(ui, "stop-floor", "Lay a controller on the floor", "Leave it there until this is done", Weight::Plain, "Stop", true) {
            act.push(Action::MeasureFloor(false));
        }
    });
    note(ui, "Everything else about your play area stays as it is.", palette().text_dim);
}

/// A controller lies still, but nobody can tell whether it is on the floor.
fn unsure(ui: &mut Ui, lying: &Lying, act: &mut Vec<Action>) {
    rows::group(ui, "Is this the floor?", |ui, rows| {
        if rows.button(ui, "use-floor", "The controller is on the floor", "Use this height", Weight::Plain, "Yes", true) {
            act.push(Action::ConfirmFloor);
        }
        if rows.button(ui, "again-floor", "It is on something else", "Lay it on the floor first", Weight::Main, "Measure again", true) {
            act.push(Action::MeasureFloor(true));
        }
        if rows.button(ui, "stop-floor", "Stop", "Nothing changes", Weight::Plain, "Stop", true) {
            act.push(Action::MeasureFloor(false));
        }
    });
    note(ui, &lying.question(), palette().text_strong);
}

/// Set a value of the configuration.
pub(super) fn configure<T: Clone + Send + Sync + 'static>(name: &str, value: T, set: fn(&mut RuntimeConfig, T)) -> Action {
    Action::Configure(Edit::new(name, move |config| set(config, value.clone())))
}
