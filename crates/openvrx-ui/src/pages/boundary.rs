//! How the boundary of the play area looks in the headset and when it
//! appears: SteamVR's chaperone settings, and more.

use egui::{pos2, vec2, Color32, Rect, RichText, Sense, Stroke, Ui};
use openvrx_brand::color::Rgb;
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::headset::{
    BoundaryConfig, BoundaryStyle, FloorLine, BOUNDARY_HEIGHT_RANGE, FADE_DISTANCE_RANGE, FLOOR_LINE_WIDTH_RANGE, GRID_SIZE_RANGE,
    LINE_WIDTH_RANGE, POST_SPACING_RANGE, REACH_RANGE,
};
use openvrx_config::HexColor;

use super::personalize::editors;
use super::PageCtx;

/// SteamVR's three grids, as cell sizes in metres.
const GRIDS: [(&str, f32); 3] = [("Dense", 0.2), ("Medium", 0.34), ("Sparse", 0.6)];
/// Closest the full-visibility distance may come to the fade distance.
const GAP: f32 = 0.05;

/// The cards about the boundary.  Changes apply at once.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(mut config) = ctx.config() else { return };
    let before = config.boundary.clone();
    let boundary = &mut config.boundary;
    look_card(ui, boundary);
    if boundary.enabled {
        appear_card(ui, boundary);
        floor_card(ui, boundary);
        markers_card(ui, boundary);
        outside_card(ui, boundary);
    }
    keep_possible(boundary);
    if config.boundary != before {
        ctx.set_config(config);
    }
}

/// Fully there closer than where it starts to appear, as the runtime
/// requires.
fn keep_possible(boundary: &mut BoundaryConfig) {
    let most = (boundary.fade_distance - GAP).max(0.0);
    if boundary.full_distance > most {
        boundary.full_distance = most;
    }
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim));
}

fn metres(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, decimals: usize) {
    ui.add(widgets::slider(value, range).suffix(" m").decimals(decimals));
    // For those who think in feet.
    ui.label(RichText::new(format!("{:.1} ft", *value * 3.280_84)).font(font::regular(12.5)).color(palette().text_dim));
}

/// Centimetres for a value kept in metres.
fn centimetres(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    let mut cm = *value * 100.0;
    if ui.add(widgets::slider(&mut cm, range.start() * 100.0..=range.end() * 100.0).suffix(" cm").decimals(1)).changed() {
        *value = cm / 100.0;
    }
}

fn color_row(ui: &mut Ui, title: &str, help: &str, id: &str, color: &mut HexColor) {
    let mut shown = rgb(*color);
    widgets::setting_row(ui, title, help, |ui| editors::color_field(ui, id, &mut shown));
    *color = hex(shown);
}

/// A colour that follows another one unless it has its own.
fn own_color_row(ui: &mut Ui, title: &str, follows: &str, id: &str, color: &mut Option<HexColor>, fallback: HexColor) {
    let mut own = color.is_some();
    widgets::setting_row(ui, title, follows, |ui| widgets::toggle(ui, &mut own));
    match (own, color.is_some()) {
        (true, false) => *color = Some(fallback),
        (false, true) => *color = None,
        _ => {}
    }
    if let Some(color) = color {
        color_row(ui, "", "", id, color);
    }
}

fn look_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::POLYGON, "Boundary in the headset", Some("Shown when you come close to the edge"), |ui| {
            if *boundary != BoundaryConfig::default() && ui.add(Btn::ghost("Reset all").small()).clicked() {
                *boundary = BoundaryConfig::default();
            }
        });
        ui.add_space(4.0);
        let help = "Off: nothing warns you before you hit a wall";
        widgets::setting_row(ui, "Show the boundary", help, |ui| widgets::toggle(ui, &mut boundary.enabled));
        if !boundary.enabled {
            return;
        }
        preview(ui, boundary);
        let styles: Vec<(BoundaryStyle, &str)> = BoundaryStyle::ALL.iter().map(|s| (*s, s.label())).collect();
        widgets::setting_row(ui, "Style", "", |ui| widgets::segmented(ui, "boundary-style", &mut boundary.style, &styles));
        color_row(ui, "Color", "Of the walls", "boundary-color", &mut boundary.color);
        widgets::setting_row(ui, "Opacity", "Of the walls, at their strongest", |ui| {
            ui.add(widgets::slider(&mut boundary.opacity, 0.0..=1.0).percent());
        });
        if !boundary.style.has_walls() {
            return;
        }
        widgets::setting_row(ui, "Up to the ceiling", "Walls as high as you can look", |ui| widgets::toggle(ui, &mut boundary.to_ceiling));
        if !boundary.to_ceiling {
            widgets::setting_row(ui, "Height", "", |ui| metres(ui, &mut boundary.height, BOUNDARY_HEIGHT_RANGE, 2));
        }
        if matches!(boundary.style, BoundaryStyle::Grid | BoundaryStyle::Squares) {
            let mut preset = GRIDS.iter().position(|(_, size)| (boundary.grid_size - size).abs() < 0.005);
            let options: Vec<(Option<usize>, &str)> = GRIDS.iter().enumerate().map(|(i, (name, _))| (Some(i), *name)).collect();
            widgets::setting_row(ui, "Grid", "SteamVR's dense, medium and sparse grids", |ui| {
                widgets::segmented(ui, "boundary-grid", &mut preset, &options);
            });
            if let Some(index) = preset {
                boundary.grid_size = GRIDS[index].1;
            }
            widgets::setting_row(ui, "Cell size", "", |ui| centimetres(ui, &mut boundary.grid_size, GRID_SIZE_RANGE));
        }
        if boundary.style == BoundaryStyle::Posts {
            widgets::setting_row(ui, "Distance between posts", "", |ui| metres(ui, &mut boundary.post_spacing, POST_SPACING_RANGE, 2));
            let walls = boundary.color;
            own_color_row(ui, "Posts in their own color", "Otherwise the walls' color", "boundary-post-color", &mut boundary.post_color, walls);
        }
        if boundary.style != BoundaryStyle::Squares {
            widgets::setting_row(ui, "Line width", "Of the lines on the walls", |ui| centimetres(ui, &mut boundary.line_width, LINE_WIDTH_RANGE));
        }
    });
}

fn appear_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::EYE, "When it appears", Some("SteamVR's activation distance, for each kind of device"), |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Your head", "Coming close with the headset shows it", |ui| widgets::toggle(ui, &mut boundary.headset));
        widgets::setting_row(ui, "Starts to appear at", "Distance from the edge", |ui| {
            metres(ui, &mut boundary.fade_distance, FADE_DISTANCE_RANGE, 2);
        });
        let most = (boundary.fade_distance - GAP).max(0.0);
        widgets::setting_row(ui, "Fully there at", "0 m: only right at the edge", |ui| metres(ui, &mut boundary.full_distance, 0.0..=most, 2));
        widgets::setting_row(ui, "Your hands", "Controllers coming close show it", |ui| widgets::toggle(ui, &mut boundary.controllers));
        if boundary.controllers {
            let mut own = boundary.controller_fade_distance.is_some();
            widgets::setting_row(ui, "Own distance for the hands", "Otherwise the head's", |ui| widgets::toggle(ui, &mut own));
            match (own, boundary.controller_fade_distance) {
                (true, None) => boundary.controller_fade_distance = Some(boundary.fade_distance),
                (false, Some(_)) => boundary.controller_fade_distance = None,
                _ => {}
            }
            if let Some(distance) = &mut boundary.controller_fade_distance {
                widgets::setting_row(ui, "Hands: starts to appear at", "", |ui| metres(ui, distance, FADE_DISTANCE_RANGE, 2));
            }
        }
        widgets::setting_row(ui, "Reach along the edge", "How much of the wall shows beyond your own distance", |ui| {
            metres(ui, &mut boundary.reach, REACH_RANGE, 1);
        });
        widgets::setting_row(ui, "With the dashboard", "Show all of it while the dashboard is open", |ui| {
            widgets::toggle(ui, &mut boundary.in_dashboard);
        });
    });
}

fn floor_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::RULER, "Line on the floor", None, |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Always show it", "SteamVR's \"Always show floor bounds\"", |ui| widgets::toggle(ui, &mut boundary.floor_outline));
        let kinds: Vec<(FloorLine, &str)> = FloorLine::ALL.iter().map(|k| (*k, k.label())).collect();
        widgets::setting_row(ui, "Line", "", |ui| widgets::segmented(ui, "boundary-floor-line", &mut boundary.floor_line, &kinds));
        widgets::setting_row(ui, "Width", "", |ui| centimetres(ui, &mut boundary.floor_line_width, FLOOR_LINE_WIDTH_RANGE));
        let walls = boundary.color;
        own_color_row(ui, "Own color", "Otherwise the walls' color", "boundary-floor-color", &mut boundary.floor_color, walls);
        let mut own = boundary.floor_opacity.is_some();
        widgets::setting_row(ui, "Own opacity", "Otherwise the walls' opacity", |ui| widgets::toggle(ui, &mut own));
        match (own, boundary.floor_opacity) {
            (true, None) => boundary.floor_opacity = Some(boundary.opacity),
            (false, Some(_)) => boundary.floor_opacity = None,
            _ => {}
        }
        if let Some(opacity) = &mut boundary.floor_opacity {
            widgets::setting_row(ui, "Opacity", "", |ui| {
                ui.add(widgets::slider(opacity, 0.0..=1.0).percent());
            });
        }
    });
}

fn markers_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::CROSSHAIR, "Markers", Some("On the floor, always there"), |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Middle", "A cross in the middle of the play area", |ui| widgets::toggle(ui, &mut boundary.center_marker));
        widgets::setting_row(ui, "Front", "An arrow that points to the play area's front", |ui| widgets::toggle(ui, &mut boundary.forward_marker));
        widgets::setting_row(ui, "Play area", "Its rectangle, dashed", |ui| widgets::toggle(ui, &mut boundary.play_area));
        if boundary.center_marker || boundary.forward_marker || boundary.play_area {
            let line = boundary.floor_line_color();
            own_color_row(ui, "Own color", "Otherwise the line on the floor's", "boundary-marker-color", &mut boundary.marker_color, line);
        }
    });
}

fn outside_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    let outside = &mut boundary.outside;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::WARNING, "Leaving the play area", Some("While the headset is outside the boundary"), |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Change color", "Draw the whole boundary in a warning color", |ui| widgets::toggle(ui, &mut outside.recolor));
        if outside.recolor {
            color_row(ui, "Warning color", "", "boundary-warning-color", &mut outside.color);
        }
        widgets::setting_row(ui, "Sound", "Windows' warning sound as you leave", |ui| widgets::toggle(ui, &mut outside.sound));
        if outside.sound {
            note(ui, "The sound plays on Windows' default speakers; with Audio > Follow the headset that is the headset.");
        }
    });
}

/// A piece of wall as the headset draws it, at its strongest.  Drawn here
/// with the desktop's means; the headset's own picture is in the VR View.
fn preview(ui: &mut Ui, boundary: &BoundaryConfig) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    // The headset draws it over a game's picture, mostly dark.
    painter.rect_filled(rect, 10.0, Color32::from_gray(18));
    let shown = boundary.wall_height().min(3.0);
    let floor_y = rect.bottom() - 26.0;
    let per_metre = (floor_y - rect.top() - 12.0) / shown;
    let top = floor_y - boundary.wall_height().min(shown) * per_metre;
    let wall = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), floor_y));
    let tint = |color: HexColor, alpha: f32| {
        let [r, g, b] = color.0;
        Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0) as u8)
    };
    let alpha = boundary.opacity;
    let line = (boundary.line_width * per_metre).max(1.0);
    let cell = (boundary.grid_size * per_metre).max(4.0);
    let columns = |step: f32| (0..).map(move |i| wall.left() + i as f32 * step).take_while(move |x| *x <= wall.right());
    let rows = |step: f32| (0..).map(move |i| floor_y - i as f32 * step).take_while(move |y| *y >= top - 0.5);
    match boundary.style {
        BoundaryStyle::Grid => {
            painter.rect_filled(wall, 0.0, tint(boundary.color, alpha * 0.10));
            for x in columns(cell) {
                painter.vline(x, wall.y_range(), Stroke::new(line, tint(boundary.color, alpha)));
            }
            for y in rows(cell) {
                painter.hline(wall.x_range(), y, Stroke::new(line, tint(boundary.color, alpha)));
            }
        }
        BoundaryStyle::Squares => {
            let gap = (boundary.line_width * 2.0).max(boundary.grid_size * 0.15) * per_metre;
            for x in columns(cell) {
                for y in rows(cell).skip(1) {
                    let square = Rect::from_min_max(pos2(x + gap / 2.0, y + gap / 2.0), pos2(x + cell - gap / 2.0, y + cell - gap / 2.0));
                    painter.rect_filled(square.intersect(wall), 0.0, tint(boundary.color, alpha * 0.45));
                }
            }
        }
        BoundaryStyle::Posts => {
            for x in columns((boundary.post_spacing * per_metre).max(4.0)) {
                painter.vline(x, wall.y_range(), Stroke::new(line * 1.8, tint(boundary.posts_color(), alpha)));
            }
            painter.hline(wall.x_range(), top, Stroke::new(line * 2.4, tint(boundary.color, alpha)));
        }
        BoundaryStyle::Wall => {
            painter.rect_filled(wall, 0.0, tint(boundary.color, alpha * 0.30));
            painter.hline(wall.x_range(), top, Stroke::new(line * 2.4, tint(boundary.color, alpha)));
        }
        BoundaryStyle::Floor => {}
    }
    let width = (boundary.floor_line_width * per_metre).max(1.5);
    let color = tint(boundary.floor_line_color(), boundary.floor_line_opacity());
    match boundary.floor_line {
        FloorLine::Solid => {
            painter.hline(wall.x_range(), floor_y, Stroke::new(width, color));
        }
        FloorLine::Dashed => {
            for x in columns(width * 6.0) {
                painter.hline(x..=x + width * 4.0, floor_y, Stroke::new(width, color));
            }
        }
        FloorLine::Dotted => {
            for x in columns(width * 2.5) {
                painter.circle_filled(pos2(x, floor_y), width / 2.0, color);
            }
        }
    }
    let height = if boundary.to_ceiling { "to the ceiling".to_owned() } else { format!("{:.2} m high", boundary.height) };
    let label = format!("Preview · {height} · strongest look");
    painter.text(pos2(rect.left() + 10.0, rect.bottom() - 8.0), egui::Align2::LEFT_BOTTOM, label, font::regular(11.5), Color32::from_gray(170));
}

/// A color of the runtime's settings, for the desktop's widgets.
pub fn rgb(color: HexColor) -> Rgb {
    let [r, g, b] = color.0;
    Rgb(r, g, b)
}

/// The other way round.
pub fn hex(color: Rgb) -> HexColor {
    HexColor([color.0, color.1, color.2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_never_sends_a_boundary_the_runtime_refuses() {
        let mut boundary = BoundaryConfig { fade_distance: 0.3, full_distance: 0.9, ..Default::default() };
        keep_possible(&mut boundary);
        assert!(boundary.validate().is_ok(), "{boundary:?}");
        let mut boundary = BoundaryConfig { fade_distance: 0.1, full_distance: 0.2, ..Default::default() };
        keep_possible(&mut boundary);
        assert!(boundary.validate().is_ok(), "{boundary:?}");
    }

    #[test]
    fn steamvrs_grids_fit_the_settings() {
        for (_, size) in GRIDS {
            assert!(GRID_SIZE_RANGE.contains(&size));
        }
        assert!(GRIDS.iter().any(|(_, size)| *size == BoundaryConfig::default().grid_size), "the stock grid is one of them");
    }
}
