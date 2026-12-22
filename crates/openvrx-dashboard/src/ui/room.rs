//! The play area, seen from above, and what can be changed about it without
//! taking the headset off.

use egui::{pos2, vec2, Align2, Color32, Pos2, Rect, Stroke, Ui};
use glam::Vec2;
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_brand::{icons, metrics};
use openvrx_config::RuntimeConfig;
use openvrx_room_setup::{length_text, Drawing, Flaw, Lying, RoomSetup};

use super::rows;
use super::widgets::{self, Weight, SMALL};
use super::{HEADER, MARGIN};
use crate::placement::PANEL;
use crate::state::{Action, AfterFloor, DrawStep, Edit, Floor, Page, Role, Section, State};

/// Show it.
pub fn room(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let page = Rect::from_min_max(pos2(MARGIN, HEADER + 20.0), pos2(PANEL.x - MARGIN, PANEL.y - 20.0));
    let Some(setup) = &state.room.setup else {
        widgets::spinner(ui, page.center(), 20.0);
        return;
    };
    let side = page.height();
    let map = Rect::from_min_size(page.min, vec2(side, side));
    draw_map(ui, map, state, setup);

    let right = Rect::from_min_max(pos2(map.right() + 24.0, HEADER), pos2(page.right(), PANEL.y - 2.0));
    rows::scrolled(ui, right, "room-rows", |ui| {
        ui.add_space(20.0);
        if let Some(drawing) = &state.room.drawing {
            drawing_steps(ui, state, drawing, act);
        } else if matches!(state.room.floor, Floor::Measuring(_)) {
            measuring_steps(ui, state, act);
        } else if let Floor::Unsure(lying) = &state.room.floor {
            unsure_steps(ui, state, lying, act);
        } else if openvrx_room_setup::needs_setup(Some(setup)) {
            first_setup(ui, state, act);
        } else {
            changes(ui, state, setup, act);
        }
    });
}

/// Something to read, in as many lines as it needs.
fn note(ui: &mut Ui, text: &str, color: Color32) {
    let galley = widgets::lay_out(ui, text, font::regular(SMALL + 1.0), color, ui.available_width() - 8.0, 5);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), galley.size().y + 14.0));
    ui.painter().galley(rect.min + vec2(4.0, 4.0), galley, color);
}

/// Some controller is there to draw with, or to lay on the floor.
fn has_controller(state: &State) -> bool {
    state.devices.iter().any(|d| d.tracked && matches!(d.role, Role::Left | Role::Right | Role::Controller))
}

/// What is missing before anything can be set up.
fn missing(state: &State) -> Option<&'static str> {
    if state.room.user.is_none() {
        Some("The headset isn't tracked yet. Look around until it is.")
    } else if !has_controller(state) {
        Some("Turn a controller on to set up your play area.")
    } else {
        None
    }
}

/// Everything about a play area that is there.
fn changes(ui: &mut Ui, state: &State, setup: &RoomSetup, act: &mut Vec<Action>) {
    let ready = missing(state).is_none();
    let seen = state.room.user.is_some();
    let drawn = setup.chaperone.len() >= 3;
    if let Floor::Failed(reason) = &state.room.floor {
        note(ui, reason, palette().warn);
    }
    rows::group(ui, "", |ui, rows| {
        go_on(ui, rows, state, act);
        let size = openvrx_room_setup::size_text(setup.play_area_size);
        let size = if drawn { format!("Games get {size}") } else { format!("Nothing drawn, {size}") };
        if rows.button(ui, "draw-room", "Boundary", &size, Weight::Plain, if drawn { "Draw again" } else { "Draw" }, ready) {
            act.push(Action::DrawRoom(DrawStep::Start));
        }
        let floor = match (setup.floor_height, state.room.eyes) {
            (Some(floor), Some(eyes)) => format!("{} below your eyes", length_text(eyes - floor)),
            (Some(_), None) => "It has been measured".to_owned(),
            (None, _) => "It was never measured".to_owned(),
        };
        if rows.button(ui, "floor", "Height of the floor", &floor, Weight::Plain, "Measure", has_controller(state)) {
            act.push(Action::MeasureFloor(true));
        }
        let center = if drawn { "Where you stand, facing where you look" } else { "The area comes to where you stand and look" };
        if rows.button(ui, "center", "Center", center, Weight::Plain, "Center", seen) {
            act.push(Action::CenterRoom);
        }
        if rows.button(ui, "front", "Front", "Only turn it to where you look", Weight::Plain, "Turn", seen) {
            act.push(Action::TurnFront);
        }
        if drawn {
            let detail = if setup.play_area_fits() { "The largest rectangle in your boundary" } else { "It reaches past your boundary" };
            if rows.button(ui, "fit-room", "Play area", detail, Weight::Plain, "Fit", true) {
                act.push(Action::FitRoom);
            }
        }
        if rows.button(ui, "standing-only", "Standing only", "A small area around you instead", Weight::Plain, "Start", ready) {
            act.push(Action::StandingOnly(true));
        }
        if rows.button(ui, "undo-room", "Undo", "Back to the room before the last change", Weight::Plain, "Undo", state.room.undo.is_some()) {
            act.push(Action::RestoreRoom);
        }
    });
    ui.add_space(14.0);
    rows::group(ui, "", |ui, rows| {
        if let Some(on) = rows.toggle(ui, "boundary", "Show the boundary", "When you come close to it", state.config.boundary.enabled) {
            act.push(configure("boundary.enabled", on, |c, v| c.boundary.enabled = v));
        }
        if rows.button(ui, "boundary-look", "Look of the boundary", "Style, color and distance", Weight::Plain, "Change", true) {
            act.push(Action::Show(Page::Settings(Section::Boundary)));
        }
    });
}

/// No play area was ever set up here: draw one, make a standing-only one, or
/// leave it for later.
fn first_setup(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let ready = missing(state).is_none();
    rows::group(ui, "Set up your play area", |ui, rows| {
        go_on(ui, rows, state, act);
        if rows.button(ui, "draw-room", "Walk around", "Draw the edge of your space on the floor", Weight::Main, "Draw", ready) {
            act.push(Action::DrawRoom(DrawStep::Start));
        }
        if rows.button(ui, "standing-only", "Standing only", "A small area around where you are now", Weight::Plain, "Start", ready) {
            act.push(Action::StandingOnly(true));
        }
        if rows.button(ui, "room-later", "Later", "You are asked again next time", Weight::Plain, "Not now", true) {
            act.push(Action::Show(Page::Library));
        }
        if state.room.undo.is_some() && rows.button(ui, "undo-room", "Undo", "Back to the room before", Weight::Plain, "Undo", true) {
            act.push(Action::RestoreRoom);
        }
    });
    if let Floor::Failed(reason) = &state.room.floor {
        note(ui, reason, palette().warn);
    } else if let Some(missing) = missing(state) {
        note(ui, missing, palette().warn);
    }
    note(ui, "Games need to know where the floor is and how much room you have. The boundary warns you before you walk into something.", palette().text_dim);
}

/// The floor is being measured.
fn measuring_steps(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let (title, then) = match state.room.after_floor {
        Some(AfterFloor::Draw) => ("First the floor", "Then you draw the edge of your space."),
        Some(AfterFloor::StandingOnly) => ("First the floor", "Stay in the middle of your spot and look to the front: the play area is made where you are when this is done."),
        None => ("Measuring the floor", "Everything else about your play area stays as it is."),
    };
    rows::group(ui, title, |ui, rows| {
        if rows.button(ui, "stop-floor", "Lay a controller on the floor", "Leave it there until this is done", Weight::Plain, "Stop", true) {
            act.push(Action::MeasureFloor(false));
        }
    });
    note(ui, then, palette().text_dim);
}

/// A controller lies still, but nobody can tell whether it is on the floor.
fn unsure_steps(ui: &mut Ui, state: &State, lying: &Lying, act: &mut Vec<Action>) {
    rows::group(ui, "Is this the floor?", |ui, rows| {
        if rows.button(ui, "use-floor", "The controller is on the floor", "Use this height", Weight::Plain, "Yes", true) {
            act.push(Action::ConfirmFloor);
        }
        if rows.button(ui, "again-floor", "It is on something else", "Lay it on the floor first", Weight::Main, "Measure again", true) {
            act.push(match state.room.after_floor {
                Some(AfterFloor::Draw) => Action::DrawRoom(DrawStep::Start),
                Some(AfterFloor::StandingOnly) => Action::StandingOnly(true),
                None => Action::MeasureFloor(true),
            });
        }
        if rows.button(ui, "stop-floor", "Stop", "Nothing changes", Weight::Plain, "Stop", true) {
            act.push(Action::MeasureFloor(false));
        }
    });
    note(ui, &lying.question(), palette().text_strong);
}

/// A line that was interrupted can be finished.
fn go_on(ui: &mut Ui, rows: &mut rows::Rows, state: &State, act: &mut Vec<Action>) {
    if state.room.parked.is_none() {
        return;
    }
    if rows.button(ui, "resume-line", "Unfinished boundary", "From the end of the line you drew", Weight::Main, "Go on", true) {
        act.push(Action::DrawRoom(DrawStep::Resume));
    }
}

/// The boundary is being drawn.
fn drawing_steps(ui: &mut Ui, state: &State, drawing: &Drawing, act: &mut Vec<Action>) {
    let begun = !drawing.line().is_empty();
    let too_small = matches!(state.room.flaw, Some(Flaw::TooSmall(_)));
    let boundary = &state.config.boundary;
    let warned = boundary.enabled && boundary.headset && state.room.setup.as_ref().is_some_and(|s| !s.shown_boundary().is_empty());
    let care = if warned {
        "Walk slowly. Until you are done, only your old boundary warns you, in grey."
    } else {
        "Walk slowly. Nothing warns you of walls and furniture until you are done."
    };
    // What to do is above the buttons, where it is seen without scrolling.
    let p = palette();
    if let Some(flaw) = state.room.flaw {
        note(ui, &drawing.advice(flaw), p.bad);
    } else if drawing.crosses_itself() {
        note(ui, &Flaw::CrossesItself.advice(), p.bad);
    } else if !begun {
        note(ui, "Point past the dashboard at the floor, where your space ends. Hold the trigger and go once around, away from walls and furniture.", p.text_strong);
        note(ui, care, p.warn);
    } else if drawing.is_growing() {
        note(ui, "Go on until you are back where you began. Let go of the trigger to pause.", p.text_strong);
    } else {
        note(ui, "Hold the trigger again to go on from the end of the line.", p.text_strong);
    }
    rows::group(ui, "Draw the edge of your space", |ui, rows| {
        let detail = if drawing.is_closed() { "The line is closed" } else { "A straight line closes it" };
        if rows.button(ui, "finish-room", "Finish", detail, Weight::Main, "Finish", drawing.can_finish() && !drawing.crosses_itself() && !too_small) {
            act.push(Action::DrawRoom(DrawStep::Finish));
        }
        let undo = if drawing.crosses_itself() { "Back to before the crossing" } else { "The part you drew last" };
        if rows.button(ui, "undo-line", "Undo", undo, Weight::Plain, "Undo", begun) {
            act.push(Action::DrawRoom(DrawStep::Undo));
        }
        if rows.button(ui, "clear-line", "Start again", "Without any line", Weight::Plain, "Clear", begun) {
            act.push(Action::DrawRoom(DrawStep::Again));
        }
        if too_small && rows.button(ui, "stand-instead", "Standing only", "A small area around you instead", Weight::Plain, "Use", true) {
            act.push(Action::DrawRoom(DrawStep::StandInstead));
        }
        if rows.button(ui, "cancel-line", "Cancel", "Nothing changes", Weight::Plain, "Cancel", true) {
            act.push(Action::DrawRoom(DrawStep::Cancel));
        }
        if let Some(camera) = state.camera.as_ref().filter(|c| c.present && c.allowed) {
            if let Some(on) = rows.toggle(ui, "line-camera", "See the room", "Through the headset's camera", camera.shown) {
                act.push(Action::ShowCamera(on));
            }
        }
    });
    if begun {
        note(ui, care, palette().warn);
    } else {
        note(ui, "Either controller works. Walk to the far corners if you can't point at them.", palette().text_dim);
    }
}

/// Set a value of the configuration.
pub(super) fn configure<T: Clone + Send + Sync + 'static>(name: &str, value: T, set: fn(&mut RuntimeConfig, T)) -> Action {
    Action::Configure(Edit::new(name, move |config| set(config, value.clone())))
}

/// The corners of the boundary, or of the rectangle when none was drawn.
fn corners(setup: &RoomSetup) -> Vec<Vec2> {
    if setup.chaperone.len() >= 3 {
        setup.chaperone.clone()
    } else {
        setup.play_area_corners().to_vec()
    }
}

fn draw_map(ui: &Ui, rect: Rect, state: &State, setup: &RoomSetup) {
    let p = palette();
    ui.painter().rect_filled(rect, metrics::corner(6), p.well);
    let painter = ui.painter().with_clip_rect(rect.shrink(2.0));
    let line: Option<&[Vec2]> = state.room.drawing.as_ref().map(Drawing::line);
    let corners = if line.is_some() || !setup.has_play_area() { Vec::new() } else { corners(setup) };
    let mut points = corners.clone();
    points.extend(line.unwrap_or_default());
    points.extend(state.room.user.map(|(at, _)| at));
    let min = points.iter().copied().reduce(Vec2::min).unwrap_or_default();
    let max = points.iter().copied().reduce(Vec2::max).unwrap_or_default();
    let middle = (min + max) / 2.0;
    let scale = (rect.width() - 70.0) / (max - min).max_element().max(1.5);
    let place = |at: Vec2| rect.center() + vec2(at.x - middle.x, at.y - middle.y) * scale;

    // A line every metre.
    let around = ((rect.width() / scale / 2.0).ceil() as i32 + 1).min(60);
    let line_color = Stroke::new(1.0, with_alpha(p.stroke, 0.7));
    for i in -around..=around {
        let x = place(Vec2::new(middle.x.round() + i as f32, 0.0)).x;
        let y = place(Vec2::new(0.0, middle.y.round() + i as f32)).y;
        painter.vline(x, rect.y_range(), line_color);
        painter.hline(rect.x_range(), y, line_color);
    }
    let outline: Vec<Pos2> = corners.iter().map(|c| place(*c)).collect();
    if !outline.is_empty() {
        fill(&painter, &outline, with_alpha(p.accent, 0.12));
        painter.add(egui::Shape::closed_line(outline, Stroke::new(3.0, p.accent)));
    }
    if !corners.is_empty() {
        // An arrow in the middle of the front.
        let [a, b, c, _] = setup.play_area_corners().map(place);
        let (edge, ahead) = (a + (b - a) / 2.0, (b - c).normalized());
        let side = vec2(-ahead.y, ahead.x);
        let tip = edge - ahead * 6.0;
        let arrow = vec![tip, tip - ahead * 14.0 + side * 9.0, tip - ahead * 14.0 - side * 9.0];
        painter.add(egui::Shape::convex_polygon(arrow, p.accent, Stroke::NONE));
    }
    // The rectangle games get, and an arrow at its front.
    if !corners.is_empty() && setup.chaperone.len() >= 3 {
        let [a, b, c, d] = setup.play_area_corners().map(place);
        let color = if setup.play_area_fits() { with_alpha(p.text_strong, 0.55) } else { p.warn };
        painter.extend(egui::Shape::dashed_line(&[a, b, c, d, a], Stroke::new(2.0, color), 9.0, 7.0));
    }
    let wrong = state.room.flaw.is_some() || state.room.drawing.as_ref().is_some_and(Drawing::crosses_itself);
    if let Some(line) = line {
        let color = if wrong { p.bad } else { p.accent };
        painter.add(egui::Shape::line(line.iter().map(|at| place(*at)).collect(), Stroke::new(4.0, color)));
        if let Some(start) = line.first() {
            painter.circle(place(*start), 8.0, p.well, Stroke::new(3.0, color));
        }
    }

    for hand in &state.room.hands {
        painter.circle(place(*hand), 7.0, p.text_dim, Stroke::new(2.0, p.well));
    }
    if let Some((at, heading)) = state.room.user {
        let at = place(at);
        // Heading 0 looks along negative z, which is up on the map.
        let forward = vec2(-heading.sin(), -heading.cos());
        let side = vec2(-forward.y, forward.x);
        let tip = at + forward * 30.0;
        let arrow = vec![tip, at + side * 13.0 + forward * 10.0, at - side * 13.0 + forward * 10.0];
        painter.add(egui::Shape::convex_polygon(arrow, p.text_strong, Stroke::NONE));
        painter.circle(at, 14.0, p.text_strong, Stroke::new(3.0, p.well));
        widgets::icon(ui, at, icons::USER, 17.0, p.well);
    }
    let legend = pos2(rect.left() + 14.0, rect.bottom() - 14.0);
    // On a ground of its own, or lines of the grid run through it.
    let galley = widgets::lay_out(ui, "One square is 1 m (3.3 ft)", font::regular(SMALL), p.text_dim, rect.width() - 28.0, 1);
    let place = Align2::LEFT_BOTTOM.anchor_size(legend, galley.size());
    ui.painter().rect_filled(place.expand2(vec2(6.0, 3.0)), metrics::corner(4), p.well);
    ui.painter().galley(place.min, galley, p.text_dim);
    if let Floor::Measuring(part) = state.room.floor {
        let bar = Rect::from_min_size(rect.left_top() + vec2(14.0, 14.0), vec2(rect.width() - 28.0, 10.0));
        openvrx_brand::widgets::paint_meter(&painter, bar, part, p.accent);
    }
}

/// Fill a room that may have inner corners, which egui's polygons can't.
fn fill(painter: &egui::Painter, outline: &[Pos2], color: Color32) {
    let mut mesh = egui::Mesh::default();
    for point in outline {
        mesh.colored_vertex(*point, color);
    }
    for [a, b, c] in triangles(outline) {
        mesh.add_triangle(a as u32, b as u32, c as u32);
    }
    painter.add(mesh);
}

/// Cut a polygon into triangles, ear by ear.
fn triangles(outline: &[Pos2]) -> Vec<[usize; 3]> {
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let area: f32 = (0..outline.len()).map(|i| (outline[i], outline[(i + 1) % outline.len()])).map(|(a, b)| a.x * b.y - b.x * a.y).sum();
    let turn = area.signum();
    let mut left: Vec<usize> = (0..outline.len()).collect();
    let mut triangles = Vec::new();
    while left.len() > 2 {
        let count = left.len();
        let ear = (0..count).find(|&i| {
            let [a, b, c] = [left[(i + count - 1) % count], left[i], left[(i + 1) % count]];
            let inside = |q: usize| [(a, b), (b, c), (c, a)].iter().all(|(m, n)| cross(outline[*m], outline[*n], outline[q]) * turn >= 0.0);
            cross(outline[a], outline[b], outline[c]) * turn > 0.0 && !left.iter().any(|&q| q != a && q != b && q != c && inside(q))
        });
        // Walls that cross each other have no ears left at some point.
        let Some(i) = ear else { break };
        triangles.push([left[(i + count - 1) % count], left[i], left[(i + 1) % count]]);
        left.remove(i);
    }
    triangles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_with_a_corner_is_filled() {
        let room: Vec<Pos2> = [(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (2.0, 2.0), (2.0, 4.0), (0.0, 4.0)].map(Pos2::from).to_vec();
        let area = |room: &[Pos2]| -> f32 {
            let of = |[a, b, c]: [usize; 3]| {
                let (u, v) = (room[b] - room[a], room[c] - room[a]);
                (u.x * v.y - u.y * v.x).abs() / 2.0
            };
            triangles(room).into_iter().map(of).sum()
        };
        assert!((area(&room) - 12.0).abs() < 1e-4);
        let reversed: Vec<Pos2> = room.iter().rev().copied().collect();
        assert!((area(&reversed) - 12.0).abs() < 1e-4, "also the other way around");
        assert!(triangles(&room[..2]).is_empty());
    }
}
