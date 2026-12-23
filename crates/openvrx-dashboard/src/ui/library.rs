//! The applications that can be started: the last ones on a shelf at the top
//! with their covers, and all of them below.

use egui::epaint::{Mesh, Vertex};
use egui::{pos2, vec2, Align2, Color32, Id, Pos2, Rect, Shape, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, legible, mix, palette, with_alpha};
use openvrx_brand::{icons, metrics, styled};
use openvrx_config::Covers;
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};

use super::widgets::{self, lay_out, line, touch, SMALL};
use super::{HEADER, MARGIN};
use crate::placement::PANEL;
use crate::state::{hero_key, logo_key, poster_key, Action, Page, Picture, Starting, State};

/// Space between tiles.
const GAP: f32 = 10.0;
/// Pictures are as wide, compared with their height, as the ones Steam has
/// for lists.
const ASPECT: f32 = 460.0 / 215.0;
/// The same for covers.
const COVER: f32 = 600.0 / 900.0;
/// Applications on the shelf: the first one with its wide picture, the
/// others with their covers.  The last one is cut off by the edge.
pub const SHELF: usize = 5;
/// Height of the pictures on the shelf.
const TALL: f32 = 192.0;
/// Space between them.
const CLOSE: f32 = 7.0;

/// Show them.
pub fn library(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let page = Rect::from_min_max(pos2(MARGIN, HEADER), pos2(PANEL.x - MARGIN, PANEL.y - 2.0));
    if let Some(starting) = &state.starting {
        launch(ui, state, starting, page, act);
        return;
    }
    let entries = state.library();
    if entries.is_empty() {
        match (&state.library_problem, &state.applications) {
            (Some(problem), _) => widgets::empty(
                ui,
                page,
                icons::WARNING_CIRCLE,
                "The library can't be shown",
                &format!("OpenVRX says: {problem}.\nVR applications that are started on the PC still show up here."),
            ),
            (None, None) => widgets::spinner(ui, page.center(), 20.0),
            (None, Some(_)) => widgets::empty(
                ui,
                page,
                icons::SQUARES_FOUR,
                "No VR applications were found",
                "OpenVRX lists VR games that are installed through Steam, and programs you add in the OpenVRX app on the PC.",
            ),
        }
        return;
    }
    let searched = !state.search.trim().is_empty();
    let found: Vec<&ApplicationEntry> = if searched { by_name(entries.iter().copied().filter(|e| state.is_found(&e.name)).collect()) } else { Vec::new() };
    if searched && found.is_empty() {
        widgets::empty(ui, page, icons::MAGNIFYING_GLASS, "Nothing has that name", "Every word of the search has to be in a name.");
        return;
    }
    // From edge to edge, for the picture behind the shelf.
    let all = Rect::from_min_max(pos2(1.0, HEADER), pos2(PANEL.x - MARGIN + 5.0, PANEL.y - 1.0));
    super::rows::scrolled(ui, all, ("library", searched), |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        if searched {
            ui.add_space(16.0);
            grid(ui, state, &found, false, act);
            return;
        }
        let has_shelf = state.config.dashboard.layout.shelf;
        if has_shelf {
            shelf(ui, state, &entries[..entries.len().min(SHELF)], act);
        } else {
            ui.add_space(14.0);
        }
        // A few are on the shelf already, all of them in full.
        if entries.len() < SHELF {
            if !has_shelf {
                grid(ui, state, &entries, false, act);
            }
        } else {
            let order = orders(ui, &entries);
            let listed = match order {
                Order::Recent => entries,
                Order::Name => by_name(entries),
                Order::Own => by_name(entries.into_iter().filter(|e| e.source != ApplicationSource::Steam).collect()),
            };
            grid(ui, state, &listed, has_shelf, act);
        }
    });
}

fn by_name(mut entries: Vec<&ApplicationEntry>) -> Vec<&ApplicationEntry> {
    entries.sort_by_cached_key(|e| e.name.to_lowercase());
    entries
}

/// What the list shows, in which order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Order {
    #[default]
    Recent,
    Name,
    /// Only what doesn't come from Steam.
    Own,
}

/// The choice of the list's order, in the middle above it.
fn orders(ui: &mut Ui, entries: &[&ApplicationEntry]) -> Order {
    let p = palette();
    let id = Id::new("library order");
    let mut order = ui.data(|d| d.get_temp::<Order>(id)).unwrap_or_default();
    let mut choices = vec![(Order::Recent, "Recent"), (Order::Name, "A to Z")];
    if entries.iter().any(|e| e.source != ApplicationSource::Steam) {
        choices.push((Order::Own, "Added by you"));
    } else if order == Order::Own {
        order = Order::Recent;
    }
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 44.0));
    let words: Vec<_> = choices.iter().map(|(_, text)| lay_out(ui, text, font::semibold(SMALL), Color32::PLACEHOLDER, 160.0, 1)).collect();
    let width: f32 = words.iter().map(|w| w.size().x + 30.0).sum::<f32>() + 4.0 * (words.len() - 1) as f32;
    let mut x = PANEL.x / 2.0 - width / 2.0;
    for (index, ((choice, _), words)) in choices.into_iter().zip(words).enumerate() {
        let place = Rect::from_min_size(pos2(x, rect.top()), vec2(words.size().x + 30.0, 36.0));
        let touch = touch(ui, place, &format!("order:{index}"), true);
        let on = order == choice;
        let pill = Rect::from_center_size(place.center(), vec2(place.width(), 27.0));
        let fill = with_alpha(widgets::control(), if on { 1.0 } else { 0.5 * touch.hover });
        ui.painter().rect_filled(pill, metrics::corners().pill(pill.height()), fill);
        let ink = if on { p.text_strong } else { mix(p.text_dim, p.text_strong, touch.hover) };
        ui.painter().galley(pill.center() - words.size() / 2.0, words, ink);
        if touch.clicked {
            order = choice;
        }
        x = place.right() + 4.0;
    }
    ui.data_mut(|d| d.insert_temp(id, order));
    order
}

/// A rectangle that goes from one colour above to another below.
fn fade(ui: &Ui, rect: Rect, above: Color32, below: Color32) {
    let mut mesh = Mesh::default();
    let corner = |pos: Pos2, color: Color32| Vertex { pos, uv: egui::epaint::WHITE_UV, color };
    mesh.vertices = vec![
        corner(rect.left_top(), above),
        corner(rect.right_top(), above),
        corner(rect.left_bottom(), below),
        corner(rect.right_bottom(), below),
    ];
    mesh.indices = vec![0, 1, 2, 2, 1, 3];
    ui.painter().add(Shape::mesh(mesh));
}

/// What was started last, large, over the first one's wide picture.
fn shelf(ui: &mut Ui, state: &State, entries: &[&ApplicationEntry], act: &mut Vec<Action>) {
    let p = palette();
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), TALL + 72.0));
    let behind = Rect::from_min_max(pos2(1.0, rect.top()), pos2(PANEL.x - 1.0, rect.bottom()));
    let first = state.pictures.get(&hero_key(&entries[0].key));
    if let Some(Picture::Ready { .. }) = first {
        widgets::picture(ui, behind, 0, first, "", 0.0);
        let panel = styled::of(Element::DashPanel).fill(p.bg0);
        // It comes out of the line above it and is gone below the names.
        let (above, below) = behind.split_top_bottom_at_y(rect.top() + 46.0);
        let through = with_alpha(panel, 0.6);
        fade(ui, above, panel, through);
        fade(ui, below, through, panel);
    }
    let wide = (TALL * ASPECT).round();
    let upright = (TALL * COVER).round();
    let top = rect.top() + 16.0;
    let mut x = MARGIN;
    let mut places = Vec::new();
    let id = Id::new("on the shelf");
    let mut named = ui.data(|d| d.get_temp::<usize>(id)).filter(|index| *index < entries.len()).unwrap_or(0);
    for (index, entry) in entries.iter().enumerate() {
        let place = Rect::from_min_size(pos2(x, top), vec2(if index == 0 { wide } else { upright }, TALL));
        x = place.right() + CLOSE;
        let running = is_running(state, entry);
        let touch = touch(ui, place, &format!("app:{}", entry.key), true);
        let cover = state.pictures.get(&poster_key(&entry.key)).filter(|cover| index > 0 && matches!(cover, Picture::Ready { .. } | Picture::Loading));
        let shade = if entry.problem.is_some() && !running { 0.45 } else { 0.0 };
        widgets::picture(ui, touch.rect, 3, cover.or_else(|| state.pictures.get(&entry.key)), &entry.name, shade);
        if touch.hover > 0.0 || running {
            let ring = mix(if running { p.accent } else { with_alpha(p.text_strong, touch.hover) }, p.text_strong, touch.hover);
            ui.painter().rect_stroke(touch.rect, metrics::corner(3), egui::Stroke::new(2.0, ring), egui::StrokeKind::Inside);
        }
        if touch.hover > 0.5 {
            named = index;
        }
        if touch.clicked {
            act.push(start(running, entry));
        }
        places.push(place);
    }
    // Only one has its name below it: the one that was pointed at last.
    if ui.data(|d| d.get_temp::<usize>(id)) != Some(named) {
        ui.data_mut(|d| d.insert_temp(id, named));
    }
    let (entry, place) = (entries[named], places[named]);
    let left = place.left().min(PANEL.x - MARGIN - 300.0);
    let width = PANEL.x - MARGIN - left;
    let y = place.bottom() + 17.0;
    line(ui, pos2(left, y), Align2::LEFT_CENTER, &entry.name, font::semibold(16.0), p.text_strong, width.min(620.0));
    let y = y + 20.0;
    let (glyph, color, words) = match (is_running(state, entry), &entry.problem) {
        (true, _) => {
            let fps = state.running().filter(|r| r.key() == entry.key).map_or(0.0, |r| r.session.fps);
            (icons::CIRCLE, p.ok, if fps >= 1.0 { format!("Running · {fps:.0} fps") } else { "Running".into() })
        }
        (false, Some(problem)) => (icons::WARNING, p.warn, problem.clone()),
        (false, None) => (icons::PLAY, p.ok, "Play".into()),
    };
    match glyph {
        icons::CIRCLE => {
            ui.painter().circle_filled(pos2(left + 5.0, y), 4.0, color);
        }
        icons::PLAY => {
            let at = pos2(left + 1.0, y);
            ui.painter().add(Shape::convex_polygon(vec![at + vec2(0.0, -5.0), at + vec2(8.5, 0.0), at + vec2(0.0, 5.0)], color, egui::Stroke::NONE));
        }
        _ => widgets::icon(ui, pos2(left + 7.0, y), glyph, 15.0, color),
    }
    line(ui, pos2(left + 17.0, y), Align2::LEFT_CENTER, &words, font::semibold(SMALL), p.text_dim, width - 20.0);
}

fn is_running(state: &State, entry: &ApplicationEntry) -> bool {
    entry.running || state.running().is_some_and(|r| r.key() == entry.key)
}

/// What a click on an application asks for.
fn start(running: bool, entry: &ApplicationEntry) -> Action {
    if running {
        Action::Show(Page::Playing)
    } else {
        Action::Launch(entry.key.clone())
    }
}

/// Rows of applications.  `again`: the ones on the shelf have another name
/// here, because names are unique.
fn grid(ui: &mut Ui, state: &State, entries: &[&ApplicationEntry], again: bool, act: &mut Vec<Action>) {
    let on_shelf: Vec<&str> = if again { state.library().into_iter().take(SHELF).map(|e| e.key.as_str()).collect() } else { Vec::new() };
    let layout = &state.config.dashboard.layout;
    let columns = layout.tiles.columns(layout.covers);
    let whole = PANEL.x - 2.0 * MARGIN;
    let width = (whole - GAP * (columns - 1) as f32) / columns as f32;
    for entries in entries.chunks(columns) {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), width / aspect(layout.covers) + 44.0 + GAP));
        for (index, entry) in entries.iter().enumerate() {
            let min = pos2(MARGIN + index as f32 * (width + GAP), rect.top());
            let kind = if on_shelf.contains(&entry.key.as_str()) { "all" } else { "app" };
            tile(ui, state, entry, Rect::from_min_size(min, vec2(width, rect.height() - GAP)), kind, act);
        }
    }
}

/// Width of a tile's picture compared with its height.
fn aspect(covers: Covers) -> f32 {
    match covers {
        Covers::Wide => ASPECT,
        Covers::Upright => COVER,
    }
}

fn tile(ui: &Ui, state: &State, entry: &ApplicationEntry, rect: Rect, kind: &str, act: &mut Vec<Action>) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = palette();
    let running = is_running(state, entry);
    let touch = touch(ui, rect, &format!("{kind}:{}", entry.key), true);
    let s = styled::of(Element::DashTile);
    let corner = egui::CornerRadius::same(s.corner_points(3));
    let back = mix(s.fill(p.surface_hi), widgets::control(), touch.hover);
    ui.painter().rect_filled(touch.rect, corner, back);

    let covers = state.config.dashboard.layout.covers;
    let picture = Rect::from_min_size(touch.rect.min, vec2(touch.rect.width(), touch.rect.width() / aspect(covers)));
    let cannot = entry.problem.is_some() && !running;
    // Without a cover there is still the wide picture.
    let cover = state.pictures.get(&poster_key(&entry.key)).filter(|p| covers == Covers::Upright && matches!(p, Picture::Ready { .. } | Picture::Loading));
    widgets::picture(ui, picture, 3, cover.or_else(|| state.pictures.get(&entry.key)), &entry.name, if cannot { 0.45 } else { 0.0 });
    let edge = s.border(p.text_strong);
    let ring = match running {
        true => egui::Stroke::new(2.0, p.accent),
        // A ring of its own always shows; the stock one only under the pointer.
        false if s.border_width(0.0) > 0.0 => egui::Stroke::new(s.border_width(0.0), mix(edge, p.text_strong, 0.6 * touch.hover)),
        false => egui::Stroke::new(1.5, with_alpha(edge, 0.7 * touch.hover)),
    };
    ui.painter().rect_stroke(touch.rect, corner, ring, egui::StrokeKind::Inside);

    let (left, width) = (touch.rect.left() + 10.0, touch.rect.width() - 20.0);
    let middle = (picture.bottom() + touch.rect.bottom()) / 2.0;
    let (below, color) = match (&entry.problem, running) {
        (_, true) => ("Running", p.ok),
        (Some(problem), false) => (problem.as_str(), p.warn),
        (None, false) => ("", p.text_dim),
    };
    let y = if below.is_empty() { middle } else { middle - 9.0 };
    line(ui, pos2(left, y), Align2::LEFT_CENTER, &entry.name, font::semibold(14.0), s.text(p.text), width);
    if !below.is_empty() {
        line(ui, pos2(left, middle + 9.0), Align2::LEFT_CENTER, below, font::regular(SMALL), legible(color, back), width);
    }
    if touch.clicked {
        act.push(start(running, entry));
    }
}

/// While a game starts: its own art across the page, its logo on it, and
/// how long it has been starting, or what it waits for.  The rest of the dashboard stays where it
/// is, so the user can go elsewhere meanwhile.
fn launch(ui: &Ui, state: &State, starting: &Starting, page: Rect, act: &mut Vec<Action>) {
    let p = palette();
    let entry = state.applications.iter().flatten().find(|e| e.key == starting.key);
    let top = page.top() + 16.0;
    let height = (page.width() / HERO_ASPECT).min(page.height() * 0.62).round();
    let art = Rect::from_min_size(pos2(page.left(), top), vec2(page.width(), height));
    let hero = state.pictures.get(&hero_key(&starting.key));
    match hero {
        Some(Picture::Ready { .. }) => widgets::picture(ui, art, 4, hero, &starting.name, 0.0),
        // Without one, the picture of the list, or the initials.
        _ => widgets::picture(ui, art, 4, state.pictures.get(&starting.key), &starting.name, 0.0),
    }
    let logo = state.pictures.get(&logo_key(&starting.key));
    if let (Some(Picture::Ready { .. }), Some(Picture::Ready { texture, .. })) = (hero, logo) {
        let size = texture.size_vec2().max(vec2(1.0, 1.0));
        let room = vec2(art.width() * 0.36, art.height() * 0.56);
        let drawn = size * (room.x / size.x).min(room.y / size.y);
        let margin = (art.height() * 0.1).clamp(14.0, 28.0);
        let at = Rect::from_min_size(pos2(art.left() + margin, art.bottom() - margin - drawn.y), drawn);
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), at, full, egui::Color32::WHITE);
    }
    let name_y = art.bottom() + 34.0;
    line(ui, pos2(page.left(), name_y), Align2::LEFT_CENTER, &starting.name, font::semibold(26.0), p.text_strong, page.width() - 190.0);
    let status_y = name_y + 34.0;
    widgets::spinner(ui, pos2(page.left() + 10.0, status_y), 9.0);
    let seconds = starting.since.elapsed().as_secs();
    let words = match state.waits_for() {
        Some(waits) => waits,
        None if seconds < 2 => "Starting".to_owned(),
        None => format!("Starting · {seconds} s"),
    };
    line(ui, pos2(page.left() + 32.0, status_y), Align2::LEFT_CENTER, &words, font::regular(SMALL + 1.0), p.text_dim, page.width() - 40.0);
    if let Some(problem) = entry.and_then(|e| e.notes.first()) {
        line(ui, pos2(page.left(), status_y + 30.0), Align2::LEFT_CENTER, problem, font::regular(SMALL), p.text_dim, page.width() - 8.0);
    }
    let wide = widgets::button_width(ui, true, "Cancel").max(140.0);
    let cancel = Rect::from_min_size(pos2(page.right() - wide, name_y + 17.0 - widgets::BUTTON / 2.0), vec2(wide, widgets::BUTTON));
    if widgets::button(ui, cancel, "cancel-launch", widgets::Weight::Plain, icons::X, "Cancel", true) {
        act.push(Action::CancelLaunch(starting.key.clone()));
    }
    // The seconds count on.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
}

/// How wide Steam's large picture of a game is, compared with its height.
const HERO_ASPECT: f32 = 3840.0 / 1240.0;
