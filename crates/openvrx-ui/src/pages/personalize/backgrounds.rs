//! The choice between the backgrounds: what is all around the user unless they
//! chose a picture of their own.

use std::path::Path;

use egui::{vec2, Align2, ColorImage, Context, Id, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui};
use openvrx_assets::backgrounds::{Background, BACKGROUNDS};
use openvrx_assets::Rgba;
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};

/// Size of a small picture; they are 4:3.
const TILE: egui::Vec2 = vec2(112.0, 84.0);
/// Between two of them.
const GAP: f32 = 10.0;

/// The backgrounds as pictures to click, and none of them, which leaves the
/// plain colors.  `now`: the setting, unless something else is shown.  Returns
/// the name of the one that was clicked, empty for none.
pub fn tiles(ui: &mut Ui, now: Option<&str>) -> Option<String> {
    let mut chosen = None;
    let all: Vec<Option<&Background>> = BACKGROUNDS.iter().map(Some).chain([None]).collect();
    let beside = (((ui.available_width() + GAP) / (TILE.x + GAP)) as usize).max(1);
    for row in all.chunks(beside) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for &background in row {
                let (name, title) = background.map_or(("", "Plain colors"), |b| (b.name, b.title));
                if tile(ui, title, background, now == Some(name)) {
                    chosen = Some(name.to_owned());
                }
            }
        });
    }
    chosen
}

/// The small picture of a background.  It is decoded when it is shown for the
/// first time, which takes about a millisecond.
fn small_picture(ctx: &Context, background: &Background) -> Result<TextureHandle, String> {
    let id = Id::new(("openvrx-background", background.name));
    if let Some(known) = ctx.data(|data| data.get_temp::<Result<TextureHandle, String>>(id)) {
        return known;
    }
    let made = Rgba::decode(background.thumbnail, Path::new(background.name)).map_err(|e| e.to_string()).map(|image| {
        let image = ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.pixels);
        ctx.load_texture(background.name, image, TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)))
    });
    if let Err(why) = &made {
        tracing::warn!(background = background.name, error = %why, "a small picture can't be shown");
    }
    ctx.data_mut(|data| data.insert_temp(id, made.clone()));
    made
}

/// One picture with its name below, or the plain colors.  Returns whether it
/// was clicked.
fn tile(ui: &mut Ui, title: &str, background: Option<&Background>, selected: bool) -> bool {
    let p = palette();
    let clicked = ui
        .vertical(|ui| {
            ui.set_width(TILE.x);
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
            let painter = ui.painter_at(rect.expand(3.0));
            painter.rect_filled(rect, 6.0, p.well);
            let icon = |icon: &str| painter.text(rect.center(), Align2::CENTER_CENTER, icon, font::icon(20.0), p.text_dim);
            match background.map(|background| small_picture(ui.ctx(), background)) {
                Some(Ok(picture)) => {
                    egui::Image::new(&picture).corner_radius(6).paint_at(ui, rect);
                }
                Some(Err(why)) => {
                    icon(icons::WARNING_CIRCLE);
                    response.clone().on_hover_text(format!("It can't be shown: {why}"));
                }
                None => {
                    icon(icons::PALETTE);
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
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, title));
            response.clicked()
        })
        .inner;
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_stay_inside_a_narrow_page() {
        let ctx = Context::default();
        openvrx_brand::theme::install_look(&ctx, &Default::default());
        for width in [60.0, 400.0, 900.0] {
            let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 900.0))), ..Default::default() };
            for _ in 0..2 {
                let _ = ctx.run(input(), |ctx| {
                    egui::CentralPanel::default().frame(egui::Frame::new()).show(ctx, |ui| {
                        tiles(ui, Some("aurora"));
                        assert!(ui.min_rect().width() <= width.max(TILE.x), "{} on {width}", ui.min_rect().width());
                    });
                });
            }
        }
    }

    #[test]
    fn every_background_can_be_chosen_by_its_picture() {
        let ctx = Context::default();
        for background in &BACKGROUNDS {
            let picture = small_picture(&ctx, background).unwrap();
            assert_eq!(picture.size(), [448, 336], "{}", background.name);
            assert_eq!(small_picture(&ctx, background).unwrap().id(), picture.id(), "it is decoded once");
        }
    }
}
