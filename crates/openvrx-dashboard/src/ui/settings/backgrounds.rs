//! The choice between the backgrounds, as pictures big enough to hit: what is
//! all around while no application runs, and which size that has.

use std::path::Path;

use egui::epaint::{RectShape, StrokeKind};
use egui::{pos2, vec2, Align2, Color32, ColorImage, Context, Id, Rect, Stroke, TextureHandle, TextureOptions, Ui};
use openvrx_assets::backgrounds::{Background, BACKGROUNDS};
use openvrx_assets::Rgba;
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_brand::{icons, metrics};
use openvrx_config::dome::{DOME_CAMERA_RANGE, DOME_SIZE_RANGE};

use super::{configure, metres, span, Rows};
use crate::state::{Action, State};
use crate::ui::widgets::{line, touch, Span, Weight, BODY, SMALL};

/// Space around what fills a row.
const PAD: f32 = 18.0;
/// Space between two pictures.
const GAP: f32 = 12.0;
/// Pictures next to each other.
const BESIDE: usize = 4;
/// A picture's height in parts of its width.
const SHAPE: f32 = 9.0 / 16.0;
/// Room for a name below its picture, and for the title of the row.
const NAME: f32 = 26.0;
const TITLE: f32 = 44.0;
/// How large the place in the picture can be, and how high its camera was.
const SIZE: Span = Span { min: *DOME_SIZE_RANGE.start(), max: *DOME_SIZE_RANGE.end(), step: 1.0, logarithmic: true };
const CAMERA_HEIGHT: Span = span(DOME_CAMERA_RANGE, 0.05);

/// The small picture of a background, once it was decoded.  That is done for
/// one picture in a frame, so none takes noticeably longer.
fn small_picture(ctx: &Context, background: &Background) -> Option<TextureHandle> {
    let id = Id::new(("background", background.name));
    if let Some(known) = ctx.data(|d| d.get_temp::<Option<TextureHandle>>(id)) {
        return known;
    }
    let (last, frame) = (Id::new("background decoded"), ctx.cumulative_pass_nr());
    if ctx.data(|d| d.get_temp::<u64>(last)) == Some(frame) {
        ctx.request_repaint();
        return None;
    }
    let made = match Rgba::decode(background.thumbnail, Path::new(background.name)) {
        Ok(image) => {
            let image = ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.pixels);
            Some(ctx.load_texture(background.name, image, TextureOptions::LINEAR))
        }
        Err(why) => {
            tracing::warn!(background = background.name, error = %why, "a small picture can't be shown");
            None
        }
    };
    ctx.data_mut(|d| {
        d.insert_temp(last, frame);
        d.insert_temp(id, made.clone());
    });
    made
}

/// Every background, and none of them, which leaves the plain colours.
/// `now`: the name of the one that is shown, if one is.  Returns the name of
/// the one that was clicked, empty for none.
pub(super) fn choice(ui: &mut Ui, rows: &mut Rows, now: Option<&str>) -> Option<&'static str> {
    let p = palette();
    let count = BACKGROUNDS.len() + 1;
    let width = (ui.available_width() - 2.0 * PAD - GAP * (BESIDE - 1) as f32) / BESIDE as f32;
    let size = vec2(width, width * SHAPE);
    let lines = count.div_ceil(BESIDE) as f32;
    let row = rows.next(ui, TITLE + lines * (size.y + NAME) + (lines - 1.0) * GAP + 14.0).shrink2(vec2(PAD, 0.0));
    line(ui, pos2(row.left(), row.top() + TITLE / 2.0), Align2::LEFT_CENTER, "Background", font::regular(BODY), p.text_strong, row.width());
    let mut clicked = None;
    for (index, background) in BACKGROUNDS.iter().map(Some).chain([None]).enumerate() {
        let (name, title) = background.map_or(("", "Plain colors"), |b| (b.name, b.title));
        let (column, down) = ((index % BESIDE) as f32, (index / BESIDE) as f32);
        let min = pos2(row.left() + column * (width + GAP), row.top() + TITLE + down * (size.y + NAME + GAP));
        let place = Rect::from_min_size(min, size + vec2(0.0, NAME));
        let on = now == Some(name);
        let touch = touch(ui, place, &format!("background:{index}"), true);
        let picture = Rect::from_min_size(touch.rect.min, size * (touch.rect.width() / place.width()));
        let corner = metrics::corner(4);
        ui.painter().rect_filled(picture, corner, p.well);
        match background.map(|b| small_picture(ui.ctx(), b)) {
            Some(Some(texture)) => {
                // The small pictures are 4:3: the middle of each is shown.
                let cut = (1.0 - SHAPE * 4.0 / 3.0) / 2.0;
                let part = Rect::from_min_max(pos2(0.0, cut), pos2(1.0, 1.0 - cut));
                ui.painter().add(RectShape::filled(picture, corner, Color32::WHITE).with_texture(texture.id(), part));
            }
            Some(None) => {}
            None => {
                ui.painter().text(picture.center(), Align2::CENTER_CENTER, icons::PALETTE, font::icon(26.0), p.text_dim);
            }
        }
        let ring = if on { Stroke::new(2.5, p.accent) } else { Stroke::new(1.5, with_alpha(p.text_strong, 0.15 + 0.4 * touch.hover)) };
        ui.painter().rect_stroke(picture, corner, ring, StrokeKind::Outside);
        let ink = if on { p.text_strong } else { p.text };
        line(ui, pos2(place.center().x, place.bottom()), Align2::CENTER_BOTTOM, title, font::regular(SMALL), ink, width);
        if touch.clicked && !on {
            clicked = Some(name);
        }
    }
    clicked
}

/// Whether the picture has a size, and once it has one, which.
pub(super) fn size(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let dome = state.config.environment.dome;
    let detail = if dome.enabled { "Its ground lies on your floor and stays there as you walk" } else { "Off: it is endlessly far away" };
    switch!(ui, rows, state, act, "scaled", "Scale the place around you", detail, environment.dome.enabled);
    if !dome.enabled {
        return;
    }
    if state.room.setup.as_ref().is_some_and(|room| room.floor_height.is_none()) {
        rows.read(ui, "", "This can't be shown yet: OpenVRX has to know where your floor is. Set up your play area first.", None);
    }
    let detail = "From the middle to the edge of the place";
    number!(ui, rows, state, act, "scaled-size", "Size", detail, environment.dome.size, SIZE, |value| format!("{value:.0} m"));
    let detail = "How high up the picture was taken";
    number!(ui, rows, state, act, "scaled-camera", "Camera height", detail, environment.dome.camera_height, CAMERA_HEIGHT, metres);
    if rows.button(ui, "scaled-reset", "Back to defaults", "Size and camera height", Weight::Plain, "Reset", dome.is_changed()) {
        act.push(configure("scaled-reset", (), |c, ()| c.environment.dome.reset()));
    }
}
