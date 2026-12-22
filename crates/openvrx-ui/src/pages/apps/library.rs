//! The VR applications on this PC, as pictures.

use std::path::Path;

use egui::{pos2, vec2, Align2, Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType};
use openvrx_brand::theme::{font, palette, with_alpha};
use openvrx_brand::widgets;
use openvrx_brand::{icons, metrics, motion};
use openvrx_ipc::status::ApplicationEntry;

use super::PageCtx;
use crate::skin::pictures;

/// Width over height of a picture: that of Steam's wide ones.
pub const ASPECT: f32 = 460.0 / 215.0;
/// Narrowest tile.
const TILE: f32 = 150.0;
const GAP: f32 = 12.0;
/// Pictures are loaded no larger than this.
const DETAIL: u32 = 512;

/// The applications to show for a search: those that run first, then by name.
fn found<'a>(library: &'a [ApplicationEntry], search: &str) -> Vec<&'a ApplicationEntry> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    let fits = |entry: &&ApplicationEntry| {
        let text = format!("{} {}", entry.name, entry.key).to_lowercase();
        words.iter().all(|word| text.contains(word))
    };
    let mut entries: Vec<_> = library.iter().filter(fits).collect();
    entries.sort_by_cached_key(|entry| (!entry.running, entry.name.to_lowercase(), entry.key.clone()));
    entries
}

/// The library, with its search field.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let model = ctx.model;
    widgets::card(ui, |ui| {
        let count = model.live.library().len();
        let subtitle = match count {
            0 => "The VR applications on this PC".to_owned(),
            1 => "One VR application on this PC".to_owned(),
            n => format!("{n} VR applications on this PC"),
        };
        widgets::card_header(ui, icons::SQUARES_FOUR, "Library", Some(&subtitle), |ui| super::add_button(ui, ctx));
        ui.add_space(2.0);
        let library = match &model.live.applications {
            None => {
                ui.horizontal(|ui| {
                    widgets::spinner(ui, 18.0);
                    ui.label(RichText::new("Looking for VR applications…").color(p.text_dim));
                });
                return;
            }
            Some(Err(why)) => {
                widgets::empty_state(ui, icons::SQUARES_FOUR, "The library isn't available", &sentence(why));
                return;
            }
            Some(Ok(library)) if library.is_empty() => {
                let text = "Install one, or start a VR program: while it runs it is listed above.";
                widgets::empty_state(ui, icons::SQUARES_FOUR, "No VR applications found", text);
                return;
            }
            Some(Ok(library)) => library,
        };
        if count > 4 {
            let width = ui.available_width();
            ui.add(widgets::text_field(&mut ctx.state.apps.search, "Search").desired_width(width));
            ui.add_space(2.0);
        }
        let entries = found(library, if count > 4 { &ctx.state.apps.search } else { "" });
        if entries.is_empty() {
            ui.label(RichText::new(format!("Nothing is called “{}”.", ctx.state.apps.search.trim())).color(p.text_dim));
            return;
        }
        let width = ui.available_width();
        let columns = (((width + GAP) / (font::grown(TILE) + GAP)) as usize).max(1);
        let tile = (width - GAP * (columns - 1) as f32) / columns as f32;
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        for row in entries.chunks(columns) {
            ui.horizontal(|ui| {
                for entry in row {
                    tile_of(ui, ctx, entry, tile);
                }
            });
        }
    });
}

/// A message of the runtime as a sentence.
fn sentence(text: &str) -> String {
    let mut letters = text.trim().chars();
    let mut sentence: String = letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default();
    if !sentence.is_empty() && !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    sentence
}

fn tile_of(ui: &mut Ui, ctx: &mut PageCtx<'_>, entry: &ApplicationEntry, width: f32) {
    let p = palette();
    let picture = vec2(width, (width / ASPECT).round());
    let text = font::grown(38.0);
    let (rect, response) = ui.allocate_exact_size(picture + vec2(0.0, text), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &entry.name));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let lift = motion::bool(ui.ctx(), response.id, response.hovered() || response.has_focus(), motion::FAST);
    let image = Rect::from_min_size(rect.min, picture);
    paint_picture(ui, image, &entry.name, entry.image.as_deref());
    if lift > 0.0 {
        ui.painter().rect_stroke(image, metrics::corner(8), Stroke::new(2.0, with_alpha(p.accent, lift)), StrokeKind::Outside);
    }
    let name = widgets::elided(ui, &entry.name, font::semibold(13.0), p.text, width);
    let elided = name.elided;
    let line = name.size().y;
    ui.painter().galley(pos2(rect.left(), image.bottom() + 4.0), name, p.text);
    let (note, color) = if entry.running {
        ("Running", p.ok)
    } else if entry.problem.is_some() {
        ("Can't be started here", p.warn)
    } else {
        ("", p.text_dim)
    };
    let note = widgets::elided(ui, note, font::regular(11.5), color, width);
    ui.painter().galley(pos2(rect.left(), image.bottom() + 4.0 + line), note, color);
    if response.clicked() {
        ctx.state.apps.open = Some(entry.key.clone());
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    match &entry.problem {
        Some(problem) => response.on_hover_text(format!("{}\n{problem}", entry.name)),
        None if elided => response.on_hover_text(&entry.name),
        None => response,
    };
}

/// How wide Steam's large picture at the top of a game's page is, compared
/// with its height (3840 × 1240).
const HERO_ASPECT: f32 = 3840.0 / 1240.0;

/// How high the top of an application's page is when it is this wide.  One
/// without any picture gets a low strip instead of a large empty box.
pub fn banner_height(width: f32, entry: Option<&ApplicationEntry>) -> f32 {
    if entry.is_some_and(|e| e.hero.is_some() || e.image.is_some()) {
        (width / HERO_ASPECT).clamp(120.0, 260.0).round()
    } else {
        88.0
    }
}

/// The top of an application's page: Steam's wide picture with the game's
/// logo laid over it; without one, the picture of the list.
pub fn paint_banner(ui: &Ui, rect: Rect, name: &str, entry: Option<&ApplicationEntry>) {
    let get = |path: &str, detail: u32| pictures::get(ui.ctx(), Path::new(path), false, detail);
    // Both are asked for at once, so that they load together.
    let hero = entry.and_then(|e| e.hero.as_deref()).map(|path| get(path, 1600));
    let logo = entry.and_then(|e| e.logo.as_deref()).filter(|_| hero.is_some()).map(|path| get(path, 800));
    let corner = metrics::corner(8);
    let picture = match hero {
        Some(pictures::State::Ready(picture)) => picture,
        Some(pictures::State::Loading) => {
            let p = palette();
            ui.painter().rect_filled(rect, corner, p.tint(p.text, 0.05));
            return;
        }
        Some(pictures::State::Failed(_)) | None => {
            paint_picture(ui, rect, name, entry.and_then(|e| e.image.as_deref()));
            return;
        }
    };
    let uv = cover(picture.texture.size_vec2(), rect.size());
    ui.painter().add(egui::epaint::RectShape::filled(rect, corner, Color32::WHITE).with_texture(picture.texture.id(), uv));
    if let Some(pictures::State::Ready(logo)) = logo {
        let size = logo.texture.size_vec2().max(Vec2::splat(1.0));
        let room = vec2(rect.width() * 0.36, rect.height() * 0.56);
        let drawn = size * (room.x / size.x).min(room.y / size.y);
        let margin = (rect.height() * 0.1).clamp(12.0, 24.0);
        let at = Rect::from_min_size(pos2(rect.left() + margin, rect.bottom() - margin - drawn.y), drawn);
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(logo.texture.id(), at, full, Color32::WHITE);
    }
}

/// A running game's frame rate, after a small dot that says it is live.
pub fn live_rate(ui: &mut Ui, fps: f32) {
    let p = palette();
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.5, p.ok);
        ui.label(RichText::new(format!("Running · {fps:.0} fps")).font(font::mono(12.0)).color(p.text_dim));
    });
}

/// An application's picture, or its first letter when there is none.
pub fn paint_picture(ui: &Ui, rect: Rect, name: &str, image: Option<&str>) {
    let p = palette();
    let corner = metrics::corner(8);
    let painter = ui.painter();
    if let Some(pictures::State::Ready(picture)) = image.map(|path| pictures::get(ui.ctx(), Path::new(path), false, DETAIL)) {
        let uv = cover(picture.texture.size_vec2(), rect.size());
        let shape = egui::epaint::RectShape::filled(rect, corner, Color32::WHITE).with_texture(picture.texture.id(), uv);
        painter.add(shape);
        return;
    }
    // No picture: a quiet tile, so the pictures of the others lead.
    painter.rect(rect, corner, p.tint(p.text, 0.05), Stroke::new(1.0, p.stroke), StrokeKind::Inside);
    let letter = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string());
    let size = (rect.height() * 0.3).min(40.0);
    let (text, font) = match letter {
        Some(letter) => (letter, font::regular(size)),
        None => (icons::APP_WINDOW.to_owned(), font::icon(size)),
    };
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, p.text_faint);
}

/// The part of a picture that fills a place without being stretched.
fn cover(picture: Vec2, place: Vec2) -> Rect {
    let (picture, place) = (picture.max(Vec2::splat(1.0)), place.max(Vec2::splat(1.0)));
    let ratio = (picture.x / picture.y) / (place.x / place.y);
    let part = if ratio > 1.0 { vec2(1.0 / ratio, 1.0) } else { vec2(1.0, ratio) };
    Rect::from_center_size(pos2(0.5, 0.5), part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::status::ApplicationSource;

    fn entry(key: &str, name: &str, running: bool) -> ApplicationEntry {
        ApplicationEntry {
            key: key.into(),
            name: name.into(),
            source: ApplicationSource::Steam,
            executable: None,
            image: None,
            hero: None,
            poster: None,
            logo: None,
            apis: Vec::new(),
            auto_launch: false,
            notes: Vec::new(),
            running,
            problem: None,
        }
    }

    #[test]
    fn the_search_finds_every_word_in_the_name_or_the_key() {
        let library = [entry("steam.app.1", "Beat Maker", false), entry("steam.app.22", "a Big Game", false), entry("x", "Zebra", true)];
        let names = |search: &str| found(&library, search).iter().map(|e| e.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(""), ["Zebra", "a Big Game", "Beat Maker"], "what runs comes first");
        assert_eq!(names("big GAME"), ["a Big Game"]);
        assert_eq!(names("app.22"), ["a Big Game"]);
        assert!(names("big zebra").is_empty());
    }

    #[test]
    fn pictures_are_cut_not_stretched() {
        assert_eq!(cover(vec2(200.0, 100.0), vec2(20.0, 10.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        assert_eq!(cover(vec2(400.0, 100.0), vec2(20.0, 10.0)).width(), 0.5);
        assert_eq!(cover(vec2(100.0, 100.0), vec2(20.0, 10.0)).height(), 0.5);
    }

    #[test]
    fn messages_of_the_runtime_read_as_sentences() {
        assert_eq!(sentence("this runtime does not look for applications"), "This runtime does not look for applications.");
        assert_eq!(sentence(""), "");
    }
}
