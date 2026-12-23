//! Pictures of the boundary on its page, drawn with the headset's formulas
//! ([`openvrx_config::boundary::view`]).

use egui::epaint::StrokeKind;
use egui::{
    pos2, vec2, Align2, Color32, ColorImage, Id, Rect, Response, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, WidgetType,
};
use openvrx_brand::metrics;
use openvrx_brand::theme::{font, palette};
use openvrx_config::boundary::view::{self, Scene};
use openvrx_config::headset::{BoundaryConfig, BoundaryStyle};
use openvrx_config::HexColor;

/// Height of the picture of the room, in points.
const HEIGHT: f32 = 230.0;
/// Size of a style's picture, and the room for its name.
const TILE: Vec2 = Vec2::new(92.0, 58.0);
const NAME: f32 = 20.0;

/// Pixels as a texture.
fn texture(ui: &Ui, name: &str, size: [usize; 2], pixels: &[[u8; 3]]) -> TextureHandle {
    ui.ctx().load_texture(name, ColorImage::from_rgb(size, pixels.as_flattened()), TextureOptions::LINEAR)
}

/// How many pixels a place on the screen has.
fn pixels(ui: &Ui, size: Vec2) -> [usize; 2] {
    let size = (size * ui.ctx().pixels_per_point()).round().max(Vec2::splat(1.0));
    [size.x as usize, size.y as usize]
}

fn show(ui: &Ui, texture: &TextureHandle, rect: Rect, corner: u8) {
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let shape = egui::epaint::RectShape::filled(rect, metrics::corner(corner), Color32::WHITE).with_texture(texture.id(), whole);
    ui.painter().add(shape);
}

/// The size in which the picture of the room has to be drawn now, or `None`
/// while the last one will do.  `last` is the size of that one and whether it
/// shows the boundary as it is.  Drawing takes a while, so there are fewer
/// pixels as long as a slider is dragged.
fn size_to_draw(last: Option<([usize; 2], bool)>, full: [usize; 2], dragging: bool) -> Option<[usize; 2]> {
    let coarse = full.map(|side| side.div_ceil(2));
    match last {
        Some((size, true)) if size == full || (dragging && size == coarse) => None,
        _ if dragging => Some(coarse),
        _ => Some(full),
    }
}

/// The boundary as it is seen by somebody who touches it.
pub fn room(ui: &mut Ui, boundary: &BoundaryConfig) {
    #[derive(Clone)]
    struct Drawn {
        of: BoundaryConfig,
        size: [usize; 2],
        texture: TextureHandle,
    }
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, "The boundary as it looks in the headset"));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let id = Id::new("boundary-room-picture");
    let last = ui.data(|d| d.get_temp::<Drawn>(id));
    let dragging = ui.input(|i| i.pointer.any_down());
    let known = last.as_ref().map(|last| (last.size, last.of == *boundary));
    let drawn = size_to_draw(known, pixels(ui, rect.size()), dragging).map(|size| {
        let picture = Scene::room(boundary, rect.aspect_ratio()).draw(boundary, size);
        let drawn = Drawn { of: boundary.clone(), size, texture: texture(ui, "boundary-room", size, &picture) };
        ui.data_mut(|d| d.insert_temp(id, drawn.clone()));
        drawn
    });
    if let Some(drawn) = drawn.or(last) {
        show(ui, &drawn.texture, rect, 6);
    }
    let words = if boundary.warning_distance > 0.0 { "As in the headset, with a hand at the edge" } else { "As in the headset, right at the edge" };
    ui.label(egui::RichText::new(words).font(font::regular(12.5)).color(palette().text_dim));
}

/// Every style as a small picture to click.
pub fn styles(ui: &mut Ui, boundary: &mut BoundaryConfig) {
    #[derive(Clone)]
    struct Drawn {
        color: HexColor,
        size: [usize; 2],
        textures: Vec<TextureHandle>,
    }
    let (id, size) = (Id::new("boundary-style-pictures"), pixels(ui, TILE));
    let color = boundary.color;
    let last = ui.data(|d| d.get_temp::<Drawn>(id)).filter(|last| last.color == color && last.size == size);
    let drawn = last.unwrap_or_else(|| {
        let textures = BoundaryStyle::ALL.map(|style| texture(ui, "boundary-style", size, &view::tile(style, color, size))).to_vec();
        let drawn = Drawn { color, size, textures };
        ui.data_mut(|d| d.insert_temp(id, drawn.clone()));
        drawn
    });
    let p = palette();
    ui.add_space(6.0);
    ui.label(egui::RichText::new("Style").font(font::regular(14.0)).color(p.text_strong));
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for (style, texture) in BoundaryStyle::ALL.into_iter().zip(&drawn.textures) {
            if tile(ui, texture, style.label(), style == boundary.style).clicked() {
                boundary.style = style;
            }
        }
    });
    ui.add_space(6.0);
}

fn tile(ui: &mut Ui, texture: &TextureHandle, name: &str, selected: bool) -> Response {
    let p = palette();
    let (whole, response) = ui.allocate_exact_size(TILE + vec2(0.0, NAME), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, name));
    let rect = Rect::from_min_size(whole.min, TILE);
    show(ui, texture, rect, 4);
    let stroke = if selected {
        Stroke::new(2.0, p.accent)
    } else if response.hovered() || response.has_focus() {
        Stroke::new(1.5, p.stroke_hi)
    } else {
        Stroke::new(1.0, p.stroke)
    };
    ui.painter().rect_stroke(rect, metrics::corner(4), stroke, StrokeKind::Outside);
    let ink = if selected { p.text_strong } else { p.text };
    ui.painter().text(whole.left_bottom(), Align2::LEFT_BOTTOM, name, font::regular(12.5), ink);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_slider_draws_fewer_pixels_and_all_of_them_afterwards() {
        let (full, coarse) = ([1301, 460], [651, 230]);
        assert_eq!(size_to_draw(None, full, false), Some(full));
        assert_eq!(size_to_draw(Some((full, true)), full, false), None);
        assert_eq!(size_to_draw(Some((full, true)), full, true), None, "a click changes nothing");
        assert_eq!(size_to_draw(Some((full, false)), full, true), Some(coarse), "the first step");
        assert_eq!(size_to_draw(Some((coarse, false)), full, true), Some(coarse));
        assert_eq!(size_to_draw(Some((coarse, true)), full, true), None, "held still");
        assert_eq!(size_to_draw(Some((coarse, true)), full, false), Some(full), "let go");
        assert_eq!(size_to_draw(Some(([900, 460], true)), full, false), Some(full), "another window size");
    }
}
