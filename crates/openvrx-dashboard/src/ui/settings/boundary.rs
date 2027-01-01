//! How the edge of the play area looks and when it appears: SteamVR's
//! chaperone settings, and more, as on the app's Room page.

use egui::epaint::{RectShape, StrokeKind};
use egui::{pos2, vec2, Align2, Color32, ColorImage, Id, Rect, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_brand::{metrics, motion};
use openvrx_config::boundary::view;
use openvrx_config::headset::{
    BoundaryPreset, BoundaryStyle, FloorLine, BOUNDARY_HEIGHT_RANGE, FADE_DISTANCE_RANGE, FILL_RANGE, FLOOR_LINE_WIDTH_RANGE, GRID_SIZE_RANGE,
    OPACITY_RANGE, PATTERN_SPEED_RANGE, POST_SPACING_RANGE, REACH_RANGE, TOP_FADE_RANGE,
};
use openvrx_config::{BoundaryConfig, HexColor, RuntimeConfig};

use super::{configure, group, metres, percent, ready_made, span, wall_colors, Rows, Span, WALLS};
use crate::state::{Action, State};
use crate::ui::rows::{HELP, PAD};
use crate::ui::widgets::{line, touch, Weight};

/// SteamVR's dense, medium and sparse grids, as cell sizes in metres.
const GRIDS: [(&str, f32); 3] = [("Dense", 0.2), ("Medium", 0.34), ("Sparse", 0.6)];
/// Closest the full-visibility distance may come to the fade distance.
const GAP: f32 = 0.05;

/// A length kept in metres, written in centimetres.
fn centimetres(value: f32) -> String {
    format!("{:.1} cm", value * 100.0)
}

/// The same length for those who think in feet.
fn feet(value: f32) -> String {
    format!("{:.1} ft", value * 3.280_84)
}

/// The names of the styles, short enough for their pictures.
fn short_label(style: BoundaryStyle) -> &'static str {
    match style {
        BoundaryStyle::Wall => "Plain",
        BoundaryStyle::Floor => "Floor",
        style => style.label(),
    }
}

/// The opacities to choose from, not quite none: an invisible boundary warns
/// nobody.
const OPACITY: Span = span(OPACITY_RANGE, 0.05);

/// Where a moving pattern goes.
pub(super) fn movement_words(style: BoundaryStyle, reduced: bool) -> &'static str {
    if reduced {
        "Still while motion is reduced"
    } else if style.moves_up() {
        "Moves upwards"
    } else {
        "Moves along the walls"
    }
}

/// Space between two pictures.
const GAP_X: f32 = 8.0;
/// Pixels of a style's picture, more than its points: the panel is close.
const PICTURE: [usize; 2] = [132, 92];

/// Every style in this colour as a texture, drawn again when it changes.
fn pictures(ui: &Ui, color: HexColor) -> Vec<TextureHandle> {
    let id = Id::new("boundary style pictures");
    if let Some((_, textures)) = ui.data(|d| d.get_temp::<(HexColor, Vec<TextureHandle>)>(id)).filter(|(of, _)| *of == color) {
        return textures;
    }
    let draw = |style| {
        let image = ColorImage::from_rgb(PICTURE, view::tile(style, color, PICTURE).as_flattened());
        ui.ctx().load_texture("boundary style", image, TextureOptions::LINEAR)
    };
    let textures = BoundaryStyle::ALL.map(draw).to_vec();
    ui.data_mut(|d| d.insert_temp(id, (color, textures.clone())));
    textures
}

/// The styles as pictures next to each other.  Returns the one that was
/// clicked.
fn styles(ui: &mut Ui, rows: &mut Rows, boundary: &BoundaryConfig) -> Option<BoundaryStyle> {
    let p = palette();
    let count = BoundaryStyle::ALL.len() as f32;
    let row = rows.next(ui, 100.0).shrink2(vec2(PAD, 0.0));
    let width = (row.width() - GAP_X * (count - 1.0)) / count;
    let size = Vec2::new(width, width * PICTURE[1] as f32 / PICTURE[0] as f32);
    let mut clicked = None;
    for (index, (style, texture)) in BoundaryStyle::ALL.into_iter().zip(pictures(ui, boundary.color)).enumerate() {
        let min = pos2(row.left() + index as f32 * (width + GAP_X), row.top() + 8.0);
        let place = Rect::from_min_size(min, size + vec2(0.0, 28.0));
        let on = style == boundary.style;
        let touch = touch(ui, place, &format!("style:{index}"), true);
        let picture = Rect::from_min_size(touch.rect.min, size * (touch.rect.width() / place.width()));
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().add(RectShape::filled(picture, metrics::corner(4), Color32::WHITE).with_texture(texture.id(), whole));
        let ring = if on { Stroke::new(2.5, p.accent) } else { Stroke::new(1.5, with_alpha(p.text_strong, 0.15 + 0.4 * touch.hover)) };
        ui.painter().rect_stroke(picture, metrics::corner(4), ring, StrokeKind::Outside);
        let ink = if on { p.text_strong } else { p.text };
        line(ui, pos2(place.center().x, place.bottom()), Align2::CENTER_BOTTOM, short_label(style), font::regular(HELP), ink, width + GAP_X);
        if touch.clicked && !on {
            clicked = Some(style);
        }
    }
    clicked
}

/// The ready-made looks.
fn looks(ui: &mut Ui, rows: &mut Rows, boundary: &BoundaryConfig) -> Option<BoundaryPreset> {
    let now = BoundaryPreset::of(boundary);
    let selected = BoundaryPreset::ALL.iter().position(|preset| Some(*preset) == now);
    let clicked = ready_made(ui, rows, "look", &BoundaryPreset::ALL.map(BoundaryPreset::label), selected)?;
    Some(BoundaryPreset::ALL[clicked])
}

/// A length that is switched off at 0.
fn centimetres_or_off(value: f32) -> String {
    if value > 0.0 {
        format!("{:.0} cm", value * 100.0)
    } else {
        "Off".to_owned()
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

/// The color and opacity of the line on the floor, which are the walls'
/// unless it has its own.
fn own_line(ui: &mut Ui, rows: &mut Rows, boundary: &BoundaryConfig, act: &mut Vec<Action>) {
    let title = ("Own color for the line", "");
    own_color(ui, rows, "floor-color", title, boundary.floor_color, boundary.color, |c, v| c.boundary.floor_color = v, act);
    let opacity = boundary.floor_opacity;
    if let Some(on) = rows.toggle(ui, "floor-opacity-own", "Own opacity for the line", "", opacity.is_some()) {
        act.push(configure("floor-opacity", on.then_some(boundary.wall_opacity()), |c, v| c.boundary.floor_opacity = v));
    }
    if opacity.is_some() {
        let drawn = boundary.floor_line_opacity();
        if let Some(value) = rows.slider(ui, "floor-opacity", "Its opacity", "", drawn, OPACITY, &percent(drawn)) {
            act.push(configure("floor-opacity", Some(value), |c, v| c.boundary.floor_opacity = v));
        }
    }
}

pub(super) fn boundary(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    group(ui, "", |ui, rows| {
        let detail = boundary.stays_away().unwrap_or("When you come close to the edge");
        switch!(ui, rows, state, act, "boundary.enabled", "Show the boundary", detail, boundary.enabled);
        if boundary.enabled {
            look(ui, rows, state, act);
        }
    });
    if !boundary.enabled {
        return;
    }
    group(ui, "When it appears", |ui, rows| appears(ui, rows, state, act));
    group(ui, "Floor", |ui, rows| floor(ui, rows, state, act));
    group(ui, "Warning", |ui, rows| warning(ui, rows, state, act));
    group(ui, "", |ui, rows| {
        let changed = *boundary != BoundaryConfig::default();
        if rows.button(ui, "boundary-reset", "Reset boundary", "Everything on this page", Weight::Plain, "Reset", changed) {
            act.push(configure("boundary-reset", (), |c, ()| c.boundary = BoundaryConfig::default()));
        }
    });
}

/// What it looks like.
fn look(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    if let Some(look) = looks(ui, rows, boundary) {
        act.push(configure("look", look, |c, v| c.boundary = v.applied_to(&c.boundary)));
    }
    if let Some(style) = styles(ui, rows, boundary) {
        act.push(configure("style", style, |c, v| c.boundary.style = v));
    }
    // Without walls these are the line's.
    let (colors, selected) = wall_colors(boundary.main_color());
    if let Some(index) = rows.colors(ui, "wall-color", "Color", "", &colors, selected) {
        act.push(configure("wall-color", WALLS[index], |c, v| c.boundary.set_main_color(HexColor(v))));
    }
    let opacity = boundary.main_opacity();
    if let Some(value) = rows.slider(ui, "wall-opacity", "Opacity", "", opacity, OPACITY, &percent(opacity)) {
        act.push(configure("wall-opacity", value, |c, v| c.boundary.set_main_opacity(v)));
    }
    if boundary.style.has_walls() {
        rows.fold(ui, "walls", "Walls", "", false, |ui, rows| walls(ui, rows, state, act));
    }
}

/// How high the walls are, and what their pattern is made of.
fn walls(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    switch!(ui, rows, state, act, "ceiling", "Up to the ceiling", "", boundary.to_ceiling);
    if !boundary.to_ceiling {
        let height = span(BOUNDARY_HEIGHT_RANGE, 0.1);
        number!(ui, rows, state, act, "wall-height", "Height", &feet(boundary.height), boundary.height, height, metres);
        number!(ui, rows, state, act, "top-fade", "Fade at the top", "", boundary.top_fade, span(TOP_FADE_RANGE, 0.05), percent);
    }
    if boundary.style.has_cells() {
        let selected = GRIDS.iter().position(|(_, size)| (boundary.grid_size - size).abs() < 0.005);
        if let Some(index) = rows.choice(ui, "boundary-grid", "Pattern", "", &GRIDS.map(|(name, _)| name), selected) {
            act.push(configure("grid-size", GRIDS[index].1, |c, v| c.boundary.grid_size = v));
        }
        let cells = span(GRID_SIZE_RANGE, 0.01);
        if let Some(value) = rows.slider(ui, "grid-size", "Cell size", "", boundary.grid_size, cells, &centimetres(boundary.grid_size)) {
            act.push(configure("grid-size", value, |c, v| c.boundary.grid_size = v));
        }
    }
    if boundary.style == BoundaryStyle::Posts {
        let spacing = span(POST_SPACING_RANGE, 0.05);
        number!(ui, rows, state, act, "post-spacing", "Distance between posts", "", boundary.post_spacing, spacing, metres);
        let title = ("Own color for the posts", "");
        own_color(ui, rows, "post-color", title, boundary.post_color, boundary.color, |c, v| c.boundary.post_color = v, act);
    }
    let has_top_line = boundary.top_line && !boundary.to_ceiling;
    let title = match boundary.style {
        BoundaryStyle::Dots => Some("Size of the dots"),
        BoundaryStyle::Squares => Some("Space between the squares"),
        BoundaryStyle::Wall => has_top_line.then_some("Width of the top line"),
        _ => Some("Line width"),
    };
    if let Some(title) = title {
        let size = boundary.part_size();
        let sizes = span(boundary.part_range(), if boundary.style == BoundaryStyle::Squares { 0.005 } else { 0.001 });
        if let Some(value) = rows.slider(ui, "line-width", title, "", size, sizes, &centimetres(size)) {
            act.push(configure("line-width", value, |c, v| c.boundary.set_part_size(v)));
        }
    }
    if state.advanced {
        fine_points(ui, rows, state, act);
    }
}

/// What brings it into view, and from how far away.
fn appears(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    let fade = boundary.fade_distance;
    if let Some(value) = rows.slider(ui, "fade", "Appears at", &feet(fade), fade, span(FADE_DISTANCE_RANGE, 0.1), &metres(fade)) {
        act.push(configure("fade", value, |c, v| {
            c.boundary.fade_distance = v;
            c.boundary.full_distance = c.boundary.full_distance.min(v - GAP).max(0.0);
        }));
    }
    switch!(ui, rows, state, act, "boundary-head", "Headset", "When your head comes close", boundary.headset);
    // Said here too, where it can be changed.
    let detail = boundary.stays_away().unwrap_or("When your hands come close");
    switch!(ui, rows, state, act, "hands", "Controllers", detail, boundary.controllers);
    rows.fold(ui, "boundary-appears", "More", "", false, |ui, rows| {
        let full = boundary.full_distance;
        let most = (fade - GAP).max(0.05);
        if let Some(value) = rows.slider(ui, "full", "Fully visible at", &feet(full), full, Span::new(0.0, most, 0.05), &metres(full)) {
            act.push(configure("full", value, |c, v| c.boundary.full_distance = v.min(c.boundary.fade_distance - GAP).max(0.0)));
        }
        if boundary.controllers {
            let own = boundary.controller_fade_distance;
            if let Some(on) = rows.toggle(ui, "hands-own", "Own distance for controllers", "", own.is_some()) {
                act.push(configure("hands-fade", on.then_some(fade), |c, v| c.boundary.controller_fade_distance = v));
            }
            if let Some(distance) = own {
                let range = span(FADE_DISTANCE_RANGE, 0.1);
                if let Some(value) = rows.slider(ui, "hands-fade", "Controllers appear at", &feet(distance), distance, range, &metres(distance)) {
                    act.push(configure("hands-fade", Some(value), |c, v| c.boundary.controller_fade_distance = v));
                }
            }
        }
        let detail = "How much of the edge you see";
        let reach = span(REACH_RANGE, 0.1);
        number!(ui, rows, state, act, "reach", "Visible width", detail, boundary.reach, reach, |v| format!("{v:.1} m"));
        if state.advanced {
            let soft = Span::new(0.0, 1.0, 0.05);
            number!(ui, rows, state, act, "softness", "Soft ends", "", boundary.softness, soft, percent);
        }
        switch!(ui, rows, state, act, "with-dashboard", "Show with the dashboard", "", boundary.in_dashboard);
    });
}

/// The line on the floor, and what else is drawn there.
fn floor(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    switch!(ui, rows, state, act, "outline", "Always show the line", "", boundary.floor_outline);
    rows.fold(ui, "boundary-floor", "Line", "", false, |ui, rows| {
        let names = FloorLine::ALL.map(FloorLine::label);
        let selected = FloorLine::ALL.iter().position(|k| *k == boundary.floor_line);
        if let Some(index) = rows.choice(ui, "floor-line", "Style", "", &names, selected) {
            act.push(configure("floor-line", FloorLine::ALL[index], |c, v| c.boundary.floor_line = v));
        }
        let width = span(FLOOR_LINE_WIDTH_RANGE, 0.0025);
        number!(ui, rows, state, act, "floor-width", "Width", "", boundary.floor_line_width, width, centimetres);
        // Where the line is all there is, its color and opacity are the ones
        // at the top.
        if boundary.style.has_walls() {
            own_line(ui, rows, boundary, act);
        }
        let part = Span::new(0.0, 1.0, 0.05);
        number!(ui, rows, state, act, "floor-glow", "Glow", "", boundary.floor_glow, part, percent);
        number!(ui, rows, state, act, "outside-fill", "Fill the floor outside", "", boundary.outside_fill, part, percent);
    });
    rows.fold(ui, "boundary-markers", "Markers", "", false, |ui, rows| {
        switch!(ui, rows, state, act, "center-marker", "Cross in the middle", "", boundary.center_marker);
        switch!(ui, rows, state, act, "forward-marker", "Arrow to the front", "", boundary.forward_marker);
        switch!(ui, rows, state, act, "play-area", "Outline of the play area", "", boundary.play_area);
        if boundary.center_marker || boundary.forward_marker || boundary.play_area {
            let title = ("Own color for markers", "");
            let line = boundary.floor_line_color();
            own_color(ui, rows, "marker-color", title, boundary.marker_color, line, |c, v| c.boundary.marker_color = v, act);
        }
    });
}

/// What happens where the user is about to leave, or has left.
fn warning(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    let near = span(boundary.warning_range(), 0.05);
    // No farther than where it appears.
    let from = boundary.warning_distance.min(near.max);
    let detail = "Colors the spot you come close to";
    if let Some(value) = rows.slider(ui, "warn-near", "Warn from", detail, from, near, &centimetres_or_off(from)) {
        act.push(configure("warn-near", value, |c, v| c.boundary.warning_distance = v));
    }
    switch!(ui, rows, state, act, "warn-color", "Color everything when outside", "", boundary.outside.recolor);
    if boundary.outside.recolor || boundary.warning_distance > 0.0 {
        let (colors, selected) = wall_colors(boundary.outside.color);
        if let Some(index) = rows.colors(ui, "warning-color", "Warning color", "", &colors, selected) {
            act.push(configure("warning-color", WALLS[index], |c, v| c.boundary.outside.color = HexColor(v)));
        }
    }
    switch!(ui, rows, state, act, "warn-sound", "Play a sound when outside", "", boundary.outside.sound);
}

/// What few people change about the walls.
fn fine_points(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let boundary = &state.config.boundary;
    if boundary.style.has_pattern() {
        number!(ui, rows, state, act, "fill", "Fill", "", boundary.fill, span(FILL_RANGE, 0.01), percent);
    }
    if !boundary.to_ceiling {
        switch!(ui, rows, state, act, "top-line", "Line along the top", "", boundary.top_line);
    }
    if boundary.style.has_pattern() {
        let detail = movement_words(boundary.style, motion::reduce_motion());
        let speed = span(PATTERN_SPEED_RANGE, 0.005);
        number!(ui, rows, state, act, "pattern-speed", "Moving pattern", detail, boundary.pattern_speed, speed, |v| if v > 0.0 {
            centimetres(v)
        } else {
            "Off".into()
        });
    }
}
