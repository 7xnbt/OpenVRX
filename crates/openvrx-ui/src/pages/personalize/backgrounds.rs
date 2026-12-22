//! The choice of what is all around the user: one of SteamVR's backgrounds
//! (SteamVR's own default unless another is chosen), the place OpenVRX
//! draws, or a picture of the user's.

use std::path::Path;

use egui::{pos2, vec2, Align2, Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_assets::backgrounds::{self, Background};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};

use crate::skin::pictures::{self, State};

/// Size of a small picture; SteamVR's are 4:3.
const TILE: egui::Vec2 = vec2(112.0, 84.0);
/// Longest side the small pictures are loaded with.
const DETAIL: u32 = 400;

/// What the user picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    /// One of SteamVR's backgrounds, by its file name.
    SteamVr(String),
    /// The place OpenVRX draws.
    Drawn,
}

/// What is shown now.
pub struct Now<'a> {
    pub own: Option<&'a Path>,
    pub drawn: bool,
    pub steamvr: &'a str,
}

/// SteamVR's backgrounds and the drawn place as pictures to click.
pub fn tiles(ui: &mut Ui, now: Now<'_>) -> Option<Chosen> {
    let p = palette();
    let found = backgrounds::steamvr_backgrounds();
    if found.is_empty() {
        let text = "SteamVR isn't installed, or has no backgrounds: the place is drawn.";
        ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
    }
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for background in &found {
            let selected = now.own.is_none() && !now.drawn && background.name.eq_ignore_ascii_case(now.steamvr);
            if tile(ui, Some(background), &background.title, selected) {
                chosen = Some(Chosen::SteamVr(background.name.clone()));
            }
        }
        let missing = !now.drawn && now.own.is_none() && !found.iter().any(|b| b.name.eq_ignore_ascii_case(now.steamvr));
        if tile(ui, None, "OpenVRX's sky", now.own.is_none() && (now.drawn || missing)) {
            chosen = Some(Chosen::Drawn);
        }
    });
    chosen
}

/// One picture with its name below.  Returns whether it was clicked.
fn tile(ui: &mut Ui, background: Option<&Background>, title: &str, selected: bool) -> bool {
    let p = palette();
    let clicked = ui
        .vertical(|ui| {
            ui.set_width(TILE.x);
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
            let painter = ui.painter_at(rect.expand(3.0));
            painter.rect_filled(rect, 6.0, p.well);
            let shown = background.and_then(|b| b.thumbnail.as_deref().or(Some(b.picture.as_path())));
            match shown.map(|path| pictures::get(ui.ctx(), path, false, DETAIL)) {
                Some(State::Ready(picture)) => {
                    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    painter.image(picture.texture.id(), rect, whole, Color32::WHITE);
                }
                Some(State::Loading) => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                Some(State::Failed(why)) => {
                    painter.text(rect.center(), Align2::CENTER_CENTER, icons::WARNING_CIRCLE, font::icon(20.0), p.text_dim);
                    response.clone().on_hover_text(format!("It can't be shown: {why}"));
                }
                None => {
                    painter.text(rect.center(), Align2::CENTER_CENTER, icons::PANORAMA, font::icon(26.0), p.text_dim);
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
            ui.label(RichText::new(title).font(font::regular(12.5)).color(color));
            response.clicked()
        })
        .inner;
    clicked
}
