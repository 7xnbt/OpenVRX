//! The choice between SteamVR's backgrounds: what is all around the user
//! unless they chose a picture of their own.

use egui::{pos2, vec2, Align2, Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_assets::backgrounds::{self, Background};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};

use crate::skin::pictures::{self, State};

/// Size of a small picture; SteamVR's are 4:3.
const TILE: egui::Vec2 = vec2(112.0, 84.0);
/// Longest side the small pictures are loaded with.
const DETAIL: u32 = 400;

/// SteamVR's backgrounds as pictures to click.  `now`: the setting, unless
/// something else is shown.  Returns the file name of the one that was
/// clicked.
pub fn tiles(ui: &mut Ui, now: Option<&str>) -> Option<String> {
    let found = backgrounds::steamvr_backgrounds();
    if found.is_empty() {
        let text = "SteamVR isn't installed, or has no backgrounds. Without a picture of yours there are plain colors.";
        ui.label(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim));
        return None;
    }
    let shown = now.and_then(|name| backgrounds::shown(&found, name));
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for (index, background) in found.iter().enumerate() {
            if tile(ui, background, shown == Some(index)) {
                chosen = Some(background.name.clone());
            }
        }
    });
    chosen
}

/// One picture with its name below.  Returns whether it was clicked.
fn tile(ui: &mut Ui, background: &Background, selected: bool) -> bool {
    let p = palette();
    let clicked = ui
        .vertical(|ui| {
            ui.set_width(TILE.x);
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
            let painter = ui.painter_at(rect.expand(3.0));
            painter.rect_filled(rect, 6.0, p.well);
            let shown = background.thumbnail.as_deref().unwrap_or(&background.picture);
            match pictures::get(ui.ctx(), shown, false, DETAIL) {
                State::Ready(picture) => {
                    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    painter.image(picture.texture.id(), rect, whole, Color32::WHITE);
                }
                State::Loading => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                State::Failed(why) => {
                    painter.text(rect.center(), Align2::CENTER_CENTER, icons::WARNING_CIRCLE, font::icon(20.0), p.text_dim);
                    response.clone().on_hover_text(format!("It can't be shown: {why}"));
                }
            }
            let stroke = if selected {
                Stroke::new(3.0, p.accent)
            } else if response.hovered() {
                Stroke::new(1.5, p.stroke_hi)
            } else {
                Stroke::new(1.0, p.stroke)
            };
            painter.rect_stroke(rect, 6.0, stroke, StrokeKind::Outside);
            let color = if selected { p.text_strong } else { p.text };
            ui.label(RichText::new(&background.title).font(font::regular(12.5)).color(color));
            response.clicked()
        })
        .inner;
    clicked
}
