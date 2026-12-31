//! How the boundary of the play area looks in the headset and when it
//! appears: SteamVR's chaperone settings, and more.

use egui::{RichText, Ui};
use openvrx_brand::color::Rgb;
use openvrx_brand::icons;
use openvrx_brand::motion;
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::headset::{
    BoundaryConfig, BoundaryPreset, BoundaryStyle, FloorLine, BOUNDARY_HEIGHT_RANGE, FADE_DISTANCE_RANGE, FILL_RANGE, FLOOR_LINE_WIDTH_RANGE,
    GRID_SIZE_RANGE, OPACITY_RANGE, PATTERN_SPEED_RANGE, POST_SPACING_RANGE, REACH_RANGE, TOP_FADE_RANGE,
};
use openvrx_config::HexColor;

use super::personalize::editors;
use super::PageCtx;

mod preview;

/// SteamVR's three grids, as cell sizes in metres.
const GRIDS: [(&str, f32); 3] = [("Dense", 0.2), ("Medium", 0.34), ("Sparse", 0.6)];
/// Closest the full-visibility distance may come to the fade distance.
const GAP: f32 = 0.05;

/// The cards about the boundary.  Changes apply at once.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(mut config) = ctx.config() else { return };
    let before = config.boundary.clone();
    let boundary = &mut config.boundary;
    let advanced = ctx.prefs.advanced;
    look_card(ui, boundary, advanced);
    if boundary.enabled {
        appear_card(ui, boundary, advanced);
        floor_card(ui, boundary);
        warning_card(ui, boundary);
        markers_card(ui, boundary);
        if !advanced {
            more(ui, ctx, boundary.style);
        }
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

/// Says that there is more than what is shown.
fn more(ui: &mut Ui, ctx: &mut PageCtx<'_>, style: BoundaryStyle) {
    ui.horizontal_wrapped(|ui| {
        note(
            ui,
            if style.has_walls() {
                "The fill, the ends of the walls and a moving pattern are among the advanced settings."
            } else {
                "How softly the line ends is among the advanced settings."
            },
        );
        if ui.add(Btn::ghost("Show them").small()).on_hover_text("Turns on “Advanced settings” at the bottom of the sidebar").clicked() {
            ctx.prefs.advanced = true;
        }
    });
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

fn percent_row(ui: &mut Ui, title: &str, help: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    widgets::setting_row(ui, title, help, |ui| {
        ui.add(widgets::slider(value, range).percent());
    });
}

/// An opacity as it is drawn, which changes only when the user moves it.
fn opacity_row(ui: &mut Ui, title: &str, help: &str, drawn: f32) -> Option<f32> {
    let mut value = drawn;
    percent_row(ui, title, help, &mut value, OPACITY_RANGE);
    (value != drawn).then_some(value)
}

fn color_row(ui: &mut Ui, title: &str, help: &str, id: &str, color: &mut HexColor) {
    let mut shown = rgb(*color);
    widgets::setting_row(ui, title, help, |ui| ui.horizontal(|ui| editors::color_field(ui, id, &mut shown)));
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

fn look_card(ui: &mut Ui, boundary: &mut BoundaryConfig, advanced: bool) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::POLYGON, "Boundary in the headset", Some("Shown when you come close to the edge"), |ui| {
            if *boundary != BoundaryConfig::default() && ui.add(Btn::ghost("Back to defaults").small()).clicked() {
                *boundary = BoundaryConfig::default();
            }
        });
        ui.add_space(4.0);
        let help = boundary.stays_away().unwrap_or("Off: nothing warns you before you hit a wall");
        widgets::setting_row(ui, "Show the boundary", help, |ui| widgets::toggle(ui, &mut boundary.enabled));
        if !boundary.enabled {
            return;
        }
        preview::room(ui, boundary);
        ui.add_space(4.0);
        let looks: Vec<(Option<BoundaryPreset>, &str)> = BoundaryPreset::ALL.iter().map(|p| (Some(*p), p.label())).collect();
        let before = BoundaryPreset::of(boundary);
        let mut look = before;
        let help = "Each sets everything about how it looks. Distances and markers stay yours";
        widgets::setting_row(ui, "Ready-made looks", help, |ui| widgets::segmented(ui, "boundary-look", &mut look, &looks));
        if let Some(look) = look.filter(|_| look != before) {
            *boundary = look.applied_to(boundary);
        }
        preview::styles(ui, boundary);
        // Without walls these are the line's.
        let mut color = boundary.main_color();
        color_row(ui, "Color", if boundary.style.has_walls() { "Of the walls" } else { "" }, "boundary-color", &mut color);
        if color != boundary.main_color() {
            boundary.set_main_color(color);
        }
        if let Some(opacity) = opacity_row(ui, "Opacity", "At its strongest", boundary.main_opacity()) {
            boundary.set_main_opacity(opacity);
        }
        if !boundary.style.has_walls() {
            return;
        }
        widgets::setting_row(ui, "Up to the ceiling", "Walls as high as you can look", |ui| widgets::toggle(ui, &mut boundary.to_ceiling));
        if !boundary.to_ceiling {
            widgets::setting_row(ui, "Height", "", |ui| metres(ui, &mut boundary.height, BOUNDARY_HEIGHT_RANGE, 2));
        }
        if !boundary.to_ceiling {
            let help = "How much of the walls fades away towards the top. 0 % cuts them off";
            percent_row(ui, "Fade at the top", help, &mut boundary.top_fade, TOP_FADE_RANGE);
        }
        if boundary.style.has_cells() {
            let mut preset = GRIDS.iter().position(|(_, size)| (boundary.grid_size - size).abs() < 0.005);
            let options: Vec<(Option<usize>, &str)> = GRIDS.iter().enumerate().map(|(i, (name, _))| (Some(i), *name)).collect();
            widgets::setting_row(ui, "Pattern", "As dense as SteamVR's grids", |ui| {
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
        if let Some((title, help)) = part_words(boundary) {
            let drawn = boundary.part_size();
            let mut size = drawn;
            widgets::setting_row(ui, title, help, |ui| centimetres(ui, &mut size, boundary.part_range()));
            if size != drawn {
                boundary.set_part_size(size);
            }
        }
        if !advanced {
            return;
        }
        if boundary.style.has_pattern() {
            percent_row(ui, "Fill", "How much of the wall is filled between the lines", &mut boundary.fill, FILL_RANGE);
        }
        if !boundary.to_ceiling {
            widgets::setting_row(ui, "Line along the top", "", |ui| widgets::toggle(ui, &mut boundary.top_line));
        }
        if boundary.style.has_pattern() {
            // The headset stops it by itself then.
            let help = movement_words(boundary.style, motion::reduce_motion());
            widgets::setting_row(ui, "Moving pattern", help, |ui| centimetres(ui, &mut boundary.pattern_speed, PATTERN_SPEED_RANGE));
        }
    });
}

/// Where a moving pattern goes.
fn movement_words(style: BoundaryStyle, reduced: bool) -> &'static str {
    if reduced {
        "It stands still while “Reduce motion” is on"
    } else if style.moves_up() {
        "Slowly upwards, in centimetres a second. 0 stands still"
    } else {
        "Slowly along the walls, in centimetres a second. 0 stands still"
    }
}

/// What [`BoundaryConfig::part_size`] is about, for the styles it changes.
fn part_words(boundary: &BoundaryConfig) -> Option<(&'static str, &'static str)> {
    match boundary.style {
        BoundaryStyle::Floor => None,
        BoundaryStyle::Dots => Some(("Size of the dots", "")),
        BoundaryStyle::Squares => Some(("Space between the squares", "")),
        BoundaryStyle::Wall if !boundary.top_line || boundary.to_ceiling => None,
        BoundaryStyle::Wall => Some(("Line width", "Of the line along the top")),
        _ => Some(("Line width", "Of the lines on the walls")),
    }
}

fn appear_card(ui: &mut Ui, boundary: &mut BoundaryConfig, advanced: bool) {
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
        if let Some(why) = boundary.stays_away() {
            note(ui, why);
        }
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
        widgets::setting_row(ui, "Reach along the edge", "How much of it shows beyond your own distance", |ui| {
            metres(ui, &mut boundary.reach, REACH_RANGE, 1);
        });
        if advanced {
            let help = "How gently it fades away along the edge, beyond your own distance. 0 % ends at once";
            percent_row(ui, "Soft ends", help, &mut boundary.softness, 0.0..=1.0);
        }
        widgets::setting_row(ui, "With the dashboard", "Show all of it while the dashboard is open", |ui| {
            widgets::toggle(ui, &mut boundary.in_dashboard);
        });
    });
}

fn floor_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::RULER, "Floor", Some("The line along the edge, and what is beside it"), |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Always show it", "SteamVR's \"Always show floor bounds\"", |ui| widgets::toggle(ui, &mut boundary.floor_outline));
        let kinds: Vec<(FloorLine, &str)> = FloorLine::ALL.iter().map(|k| (*k, k.label())).collect();
        widgets::setting_row(ui, "Line", "", |ui| widgets::segmented(ui, "boundary-floor-line", &mut boundary.floor_line, &kinds));
        widgets::setting_row(ui, "Width", "", |ui| centimetres(ui, &mut boundary.floor_line_width, FLOOR_LINE_WIDTH_RANGE));
        // Where the line is all there is, its color and opacity are the ones
        // at the top.
        if boundary.style.has_walls() {
            own_line(ui, boundary);
        }
        percent_row(ui, "Glow", "Soft light on the floor inside the line. A fainter line has a fainter glow", &mut boundary.floor_glow, 0.0..=1.0);
        percent_row(
            ui,
            "Fill the floor outside",
            "Shows where you shouldn't step, as opaque as the line at most",
            &mut boundary.outside_fill,
            0.0..=1.0,
        );
    });
}

/// The color and opacity of the line on the floor, which are the walls'
/// unless it has its own.
fn own_line(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    let walls = boundary.color;
    own_color_row(ui, "Own color", "Otherwise the walls' color", "boundary-floor-color", &mut boundary.floor_color, walls);
    let mut own = boundary.floor_opacity.is_some();
    widgets::setting_row(ui, "Own opacity", "Otherwise the walls' opacity", |ui| widgets::toggle(ui, &mut own));
    match (own, boundary.floor_opacity) {
        (true, None) => boundary.floor_opacity = Some(boundary.wall_opacity()),
        (false, Some(_)) => boundary.floor_opacity = None,
        _ => {}
    }
    if boundary.floor_opacity.is_some() {
        let help = "Also of the glow and of the filled floor";
        if let Some(opacity) = opacity_row(ui, "Opacity of the line", help, boundary.floor_line_opacity()) {
            boundary.floor_opacity = Some(opacity);
        }
    }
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

fn warning_card(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::WARNING, "Warning", Some("When you touch the edge or step over it"), |_| {});
        ui.add_space(4.0);
        let help = "Closer than this, the boundary changes its color around your hand or head. No farther than it appears. 0 cm: never";
        let range = boundary.warning_range();
        let shown = boundary.warning_distance.min(*range.end());
        let mut near = shown;
        widgets::setting_row(ui, "Warn from", help, |ui| centimetres(ui, &mut near, range));
        if near != shown {
            boundary.warning_distance = near;
        }
        let outside = &mut boundary.outside;
        let help = "All of it changes its color while your head is outside";
        widgets::setting_row(ui, "Whole boundary outside", help, |ui| widgets::toggle(ui, &mut outside.recolor));
        if outside.recolor || boundary.warning_distance > 0.0 {
            color_row(ui, "Warning color", "", "boundary-warning-color", &mut outside.color);
        }
        let sound = if cfg!(windows) { "Windows' warning sound as you leave" } else { "The desktop's warning sound as you leave" };
        widgets::setting_row(ui, "Sound", sound, |ui| widgets::toggle(ui, &mut outside.sound));
        if outside.sound {
            let speakers = if cfg!(windows) { "Windows' default speakers" } else { "the default speakers" };
            note(ui, &format!("The sound plays on {speakers}; with Audio > Follow the headset that is the headset."));
        }
    });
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
    fn the_words_fit_the_style() {
        let of = |style| BoundaryConfig { style, ..Default::default() };
        assert_eq!(part_words(&of(BoundaryStyle::Squares)), Some(("Space between the squares", "")));
        assert_eq!(part_words(&of(BoundaryStyle::Dots)), Some(("Size of the dots", "")));
        assert_eq!(part_words(&of(BoundaryStyle::Floor)), None);
        assert!(movement_words(BoundaryStyle::Lines, false).starts_with("Slowly upwards"));
        assert!(movement_words(BoundaryStyle::Grid, false).starts_with("Slowly along the walls"));
        assert!(movement_words(BoundaryStyle::Lines, true).contains("stands still"));
    }

    /// Everything the cards write about this boundary, which they must not
    /// change by themselves.
    fn texts(boundary: &BoundaryConfig) -> Vec<String> {
        fn write_down(shape: &egui::Shape, texts: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| write_down(shape, texts)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 4000.0)));
        let mut texts = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect, ..Default::default() };
            let mut shown = boundary.clone();
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    look_card(ui, &mut shown, true);
                    appear_card(ui, &mut shown, true);
                    floor_card(ui, &mut shown);
                });
            });
            assert_eq!(shown, *boundary, "nobody clicked anything");
            texts.clear();
            output.shapes.iter().for_each(|clipped| write_down(&clipped.shape, &mut texts));
        }
        texts
    }

    #[test]
    fn a_boundary_that_nothing_brings_up_is_explained() {
        let nobody = BoundaryConfig { headset: false, controllers: false, ..Default::default() };
        let why = nobody.stays_away().expect("a reason");
        let said = |boundary: &BoundaryConfig| texts(boundary).iter().filter(|text| *text == why).count();
        assert_eq!(said(&nobody), 2, "at the switch, and where it can be changed: {:?}", texts(&nobody));
        assert_eq!(said(&BoundaryConfig::default()), 0);
    }

    #[test]
    fn without_walls_nothing_is_said_about_them() {
        let own = BoundaryConfig { floor_color: Some(HexColor([1, 2, 3])), floor_opacity: Some(0.4), ..Default::default() };
        let has = |style, text: &str| texts(&BoundaryConfig { style, ..own.clone() }).iter().any(|t| t == text);
        for row in ["Own color", "Own opacity", "Opacity of the line"] {
            assert!(has(BoundaryStyle::Grid, row) && !has(BoundaryStyle::Floor, row), "{row}");
        }
        let line = BoundaryConfig { style: BoundaryStyle::Floor, ..own };
        let texts = texts(&line);
        let about = texts.iter().filter(|text| text.contains("wall") && !text.starts_with("Off:") && *text != "Plain wall");
        assert_eq!(about.collect::<Vec<_>>(), Vec::<&String>::new());
        assert!(texts.iter().any(|text| text.contains("40")), "the line's opacity at the top: {texts:?}");
    }

    #[test]
    fn steamvrs_grids_fit_the_settings() {
        for (_, size) in GRIDS {
            assert!(GRID_SIZE_RANGE.contains(&size));
        }
        assert!(GRIDS.iter().any(|(_, size)| *size == BoundaryConfig::default().grid_size), "the stock grid is one of them");
    }
}
