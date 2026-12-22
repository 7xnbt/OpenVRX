//! How the edge of the play area looks and when it appears: SteamVR's
//! chaperone settings, and more, as on the app's Room page.

use egui::Ui;
use openvrx_config::headset::{
    BoundaryStyle, FloorLine, BOUNDARY_HEIGHT_RANGE, FADE_DISTANCE_RANGE, FLOOR_LINE_WIDTH_RANGE, GRID_SIZE_RANGE, LINE_WIDTH_RANGE,
    POST_SPACING_RANGE, REACH_RANGE,
};
use openvrx_config::{HexColor, RuntimeConfig};

use super::{configure, group, metres, percent, span, wall_colors, Rows, Span, WALLS};
use crate::state::{Action, State};

/// SteamVR's dense, medium and sparse grids, as cell sizes in metres.
const GRIDS: [(&str, f32); 3] = [("Dense", 0.2), ("Medium", 0.34), ("Sparse", 0.6)];
/// Closest the full-visibility distance may come to the fade distance.
const GAP: f32 = 0.05;

/// A length kept in metres, written in centimetres.
fn centimetres(value: f32) -> String {
    format!("{:.1} cm", value * 100.0)
}

/// The same length for those who think in feet, and what it is about.
fn feet(value: f32, what: &str) -> String {
    format!("{:.1} ft {what}", value * 3.280_84)
}

/// From where something is measured.
const FROM: &str = "from the edge";

/// The names of the styles, short enough for all of them to fit in a row.
fn short_label(style: BoundaryStyle) -> &'static str {
    match style {
        BoundaryStyle::Wall => "Plain",
        BoundaryStyle::Floor => "Floor",
        style => style.label(),
    }
}

/// A colour that follows another one unless it has its own: a switch, and
/// the colours to choose from while it has.
#[allow(clippy::too_many_arguments)]
fn own_color(
    ui: &mut Ui,
    rows: &mut Rows,
    name: &str,
    (title, detail): (&str, &str),
    color: Option<HexColor>,
    follows: HexColor,
    set: fn(&mut RuntimeConfig, Option<HexColor>),
    act: &mut Vec<Action>,
) {
    if let Some(on) = rows.toggle(ui, &format!("{name}-own"), title, detail, color.is_some()) {
        act.push(configure(name, on.then_some(follows), set));
    }
    if let Some(color) = color {
        let (colors, selected) = wall_colors(color);
        if let Some(index) = rows.colors(ui, name, "Its color", "", &colors, selected) {
            act.push(configure(name, Some(HexColor(WALLS[index])), set));
        }
    }
}

pub(super) fn boundary(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    group(ui, "Edge of the play area", |ui, rows| {
        switch!(ui, rows, state, act, "boundary.enabled", "Show it", "When you come close to it", boundary.enabled);
        if !boundary.enabled {
            return;
        }
        let names = BoundaryStyle::ALL.map(short_label);
        let selected = BoundaryStyle::ALL.iter().position(|s| *s == boundary.style);
        if let Some(index) = rows.choice(ui, "style", "Style", "Walls, or only a line on the floor", &names, selected) {
            act.push(configure("style", BoundaryStyle::ALL[index], |c, v| c.boundary.style = v));
        }
        let (colors, selected) = wall_colors(boundary.color);
        if let Some(index) = rows.colors(ui, "wall-color", "Color", "Of the walls", &colors, selected) {
            act.push(configure("wall-color", WALLS[index], |c, v| c.boundary.color = HexColor(v)));
        }
        // Not quite none: an invisible boundary warns nobody.
        let strength = Span::new(0.1, 1.0, 0.05);
        number!(ui, rows, state, act, "wall-opacity", "Opacity", "Right in front of it", boundary.opacity, strength, percent);
        if !boundary.style.has_walls() {
            return;
        }
        switch!(ui, rows, state, act, "ceiling", "Up to the ceiling", "Walls as high as you can look", boundary.to_ceiling);
        if !boundary.to_ceiling {
            number!(ui, rows, state, act, "wall-height", "Height", &feet(boundary.height, "above the floor"), boundary.height, span(BOUNDARY_HEIGHT_RANGE, 0.1), metres);
        }
        if matches!(boundary.style, BoundaryStyle::Grid | BoundaryStyle::Squares) {
            let selected = GRIDS.iter().position(|(_, size)| (boundary.grid_size - size).abs() < 0.005);
            let detail = "SteamVR's dense, medium and sparse grids";
            if let Some(index) = rows.choice(ui, "boundary-grid", "Grid", detail, &GRIDS.map(|(name, _)| name), selected) {
                act.push(configure("grid-size", GRIDS[index].1, |c, v| c.boundary.grid_size = v));
            }
            if let Some(value) = rows.slider(ui, "grid-size", "Cell size", "", boundary.grid_size, span(GRID_SIZE_RANGE, 0.01), &centimetres(boundary.grid_size)) {
                act.push(configure("grid-size", value, |c, v| c.boundary.grid_size = v));
            }
        }
        if boundary.style == BoundaryStyle::Posts {
            let spacing = span(POST_SPACING_RANGE, 0.05);
            number!(ui, rows, state, act, "post-spacing", "Distance between posts", "", boundary.post_spacing, spacing, metres);
            let title = ("Posts in their own color", "Otherwise the walls' color");
            own_color(ui, rows, "post-color", title, boundary.post_color, boundary.color, |c, v| c.boundary.post_color = v, act);
        }
        if boundary.style != BoundaryStyle::Squares {
            let width = span(LINE_WIDTH_RANGE, 0.001);
            number!(ui, rows, state, act, "line-width", "Line width", "Of the lines on the walls", boundary.line_width, width, centimetres);
        }
    });
    if !boundary.enabled {
        return;
    }
    group(ui, "When it appears", |ui, rows| {
        switch!(ui, rows, state, act, "boundary-head", "Your head", "Coming close with the headset shows it", boundary.headset);
        let fade = boundary.fade_distance;
        if let Some(value) = rows.slider(ui, "fade", "Appears from", &feet(fade, FROM), fade, span(FADE_DISTANCE_RANGE, 0.1), &metres(fade)) {
            act.push(configure("fade", value, |c, v| {
                c.boundary.fade_distance = v;
                c.boundary.full_distance = c.boundary.full_distance.min(v - GAP).max(0.0);
            }));
        }
        let full = boundary.full_distance;
        let most = (fade - GAP).max(0.05);
        if let Some(value) = rows.slider(ui, "full", "Fully there at", &feet(full, FROM), full, Span::new(0.0, most, 0.05), &metres(full)) {
            act.push(configure("full", value, |c, v| c.boundary.full_distance = v.min(c.boundary.fade_distance - GAP).max(0.0)));
        }
        switch!(ui, rows, state, act, "hands", "Your hands show it too", "", boundary.controllers);
        if boundary.controllers {
            let own = boundary.controller_fade_distance;
            if let Some(on) = rows.toggle(ui, "hands-own", "Own distance for the hands", "Otherwise the head's", own.is_some()) {
                act.push(configure("hands-fade", on.then_some(fade), |c, v| c.boundary.controller_fade_distance = v));
            }
            if let Some(distance) = own {
                let range = span(FADE_DISTANCE_RANGE, 0.1);
                if let Some(value) = rows.slider(ui, "hands-fade", "Hands: appears from", &feet(distance, FROM), distance, range, &metres(distance)) {
                    act.push(configure("hands-fade", Some(value), |c, v| c.boundary.controller_fade_distance = v));
                }
            }
        }
        let detail = feet(boundary.reach, "more than your own distance");
        let reach = span(REACH_RANGE, 0.1);
        number!(ui, rows, state, act, "reach", "Reach along the edge", &detail, boundary.reach, reach, |v| format!("{v:.1} m"));
        switch!(ui, rows, state, act, "with-dashboard", "Show all of it with the dashboard", "", boundary.in_dashboard);
    });
    group(ui, "Floor", |ui, rows| {
        switch!(ui, rows, state, act, "outline", "Always show the line on the floor", "", boundary.floor_outline);
        let names = FloorLine::ALL.map(FloorLine::label);
        let selected = FloorLine::ALL.iter().position(|k| *k == boundary.floor_line);
        if let Some(index) = rows.choice(ui, "floor-line", "Line", "", &names, selected) {
            act.push(configure("floor-line", FloorLine::ALL[index], |c, v| c.boundary.floor_line = v));
        }
        let width = span(FLOOR_LINE_WIDTH_RANGE, 0.0025);
        number!(ui, rows, state, act, "floor-width", "Width of the line", "", boundary.floor_line_width, width, centimetres);
        let title = ("Line in its own color", "Otherwise the walls' color");
        own_color(ui, rows, "floor-color", title, boundary.floor_color, boundary.color, |c, v| c.boundary.floor_color = v, act);
        let opacity = boundary.floor_opacity;
        if let Some(on) = rows.toggle(ui, "floor-opacity-own", "Line with its own opacity", "Otherwise the walls'", opacity.is_some()) {
            act.push(configure("floor-opacity", on.then_some(boundary.opacity), |c, v| c.boundary.floor_opacity = v));
        }
        if let Some(value) = opacity {
            if let Some(value) = rows.slider(ui, "floor-opacity", "Its opacity", "", value, Span::new(0.0, 1.0, 0.05), &percent(value)) {
                act.push(configure("floor-opacity", Some(value), |c, v| c.boundary.floor_opacity = v));
            }
        }
    });
    group(ui, "Markers on the floor", |ui, rows| {
        switch!(ui, rows, state, act, "center-marker", "Cross in the middle", "", boundary.center_marker);
        switch!(ui, rows, state, act, "forward-marker", "Arrow to the front", "", boundary.forward_marker);
        switch!(ui, rows, state, act, "play-area", "Play area", "Its rectangle, dashed", boundary.play_area);
        if boundary.center_marker || boundary.forward_marker || boundary.play_area {
            let title = ("Markers in their own color", "Otherwise the line's");
            let line = boundary.floor_line_color();
            own_color(ui, rows, "marker-color", title, boundary.marker_color, line, |c, v| c.boundary.marker_color = v, act);
        }
    });
    group(ui, "Leaving the play area", |ui, rows| {
        switch!(ui, rows, state, act, "warn-color", "Warning color", "While your head is outside", boundary.outside.recolor);
        if boundary.outside.recolor {
            let (colors, selected) = wall_colors(boundary.outside.color);
            if let Some(index) = rows.colors(ui, "warning-color", "Its color", "", &colors, selected) {
                act.push(configure("warning-color", WALLS[index], |c, v| c.boundary.outside.color = HexColor(v)));
            }
        }
        switch!(ui, rows, state, act, "warn-sound", "Play a sound", "As your head leaves", boundary.outside.sound);
    });
}
