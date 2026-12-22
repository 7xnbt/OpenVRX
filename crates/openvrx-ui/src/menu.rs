//! Pop-up menus: the ≡ menu of the status window and the menu of each
//! device icon, with SteamVR's entries in SteamVR's order and sizes.
//!
//! The status window is small, so menus open in their own borderless,
//! always-on-top window, the way native menus extend past their window.
//! That window covers the menu and every place its submenus can open in; what
//! isn't painted is see-through.  A menu closes when an entry is chosen, on
//! Escape, when it loses focus, or on a click outside it.
//!
//! Entries for things OpenVRX can't do yet are there, greyed out, and say
//! why when pointed at.

use std::time::Duration;

use egui::text::LayoutJob;
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, Frame, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, ViewportCommand,
    ViewportId, WidgetInfo, WidgetType,
};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, palette, Palette};
use openvrx_brand::{icons, metrics, styled};

use crate::app::AppAction;
use crate::platform;
use crate::prefs::Prefs;
use crate::skin::{self, BackgroundCache, Ink, Skin};

mod entries;

pub use self::entries::MenuEnv;
use self::entries::{device_menu, main_menu};

/// Which menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    /// The ≡ menu.
    Main,
    /// A device's menu.
    Device(u32),
}

/// One line of a menu.
enum Entry {
    Item(Item),
    Sub { icon: &'static str, label: &'static str, items: Vec<Entry> },
    Sep,
}

struct Item {
    icon: &'static str,
    label: &'static str,
    /// What it does; the entry is greyed out without.
    action: Option<AppAction>,
    /// Why it is greyed out.
    why: &'static str,
    /// Whether it has a check mark: something that is on.
    checked: bool,
}

impl Entry {
    fn item(icon: &'static str, label: &'static str, action: AppAction) -> Entry {
        Entry::checked(icon, label, false, action)
    }

    /// An item with a check mark while something is on.
    fn checked(icon: &'static str, label: &'static str, checked: bool, action: AppAction) -> Entry {
        Entry::Item(Item { icon, label, action: Some(action), why: "", checked })
    }

    /// An item that needs something; `why` says what while that is missing.
    fn when(ready: bool, why: &'static str, icon: &'static str, label: &'static str, action: AppAction) -> Entry {
        Entry::Item(Item { icon, label, action: ready.then_some(action), why, checked: false })
    }

    /// Something OpenVRX can't do yet.
    fn missing(icon: &'static str, label: &'static str, why: &'static str) -> Entry {
        Entry::Item(Item { icon, label, action: None, why, checked: false })
    }

    fn label(&self) -> &'static str {
        match self {
            Entry::Item(Item { label, .. }) | Entry::Sub { label, .. } => label,
            Entry::Sep => "",
        }
    }

    /// Whether it does something.
    fn usable(&self) -> bool {
        match self {
            Entry::Item(item) => item.action.is_some(),
            Entry::Sub { .. } => true,
            Entry::Sep => false,
        }
    }

    /// Why it is greyed out, if it is.
    fn why(&self) -> Option<&'static str> {
        match self {
            Entry::Item(Item { action: None, why, .. }) => Some(why),
            _ => None,
        }
    }

    fn height(&self) -> f32 {
        match self {
            Entry::Item(_) | Entry::Sub { .. } => metrics::height(ROW_H),
            Entry::Sep => SEPARATOR,
        }
    }
}

// ---------------------------------------------------------------------------
// Layout

// Measurements of SteamVR's menus, in points.  Rows grow with large text.

const ROW_H: f32 = 27.0;
const SEPARATOR: f32 = 1.0;
const BORDER: f32 = 1.0;
/// Center of the icons.
const ICON_X: f32 = 14.0;
/// Where a row's text starts, and the room right of the longest one.
const TEXT_X: f32 = 28.0;
const RIGHT: f32 = 35.0;
const TEXT: f32 = 12.0;

/// Size of the menus' text.
fn text_size() -> f32 {
    styled::of(Element::Menu).text_size(TEXT)
}
/// How far submenus reach over the menu.
const OVERLAP: f32 = 4.0;

const WINDOW_TITLE: &str = "OpenVRX menu";
/// Space around the boxes for their shadow.
const SHADOW: f32 = 14.0;
const RADIUS: u8 = 8;

/// The note beside a greyed-out entry: its largest width, the gap between it
/// and the menu, and the time the pointer rests on the entry before it shows.
const NOTE_W: f32 = 190.0;
const NOTE_GAP: f32 = 4.0;
const NOTE_DELAY: f64 = 0.3;
/// Time the pointer stays on another row before an open submenu closes, so
/// that it can cut the corner on its way into the submenu.
const SUBMENU_DELAY: f64 = 0.2;

/// Size of the box around these entries.
fn box_size(ctx: &egui::Context, entries: &[Entry]) -> Vec2 {
    let width = |e: &Entry| ctx.fonts(|f| f.layout_no_wrap(e.label().to_owned(), font::regular(text_size()), Color32::PLACEHOLDER).size().x);
    let widest = entries.iter().map(width).fold(0.0, f32::max);
    vec2((TEXT_X + widest + RIGHT).ceil(), entries.iter().map(Entry::height).sum::<f32>() + 2.0 * BORDER)
}

/// The rows of a box with these entries.
fn rows(entries: &[Entry], bounds: Rect) -> impl Iterator<Item = (usize, &Entry, Rect)> {
    let mut y = bounds.top() + BORDER;
    entries.iter().enumerate().map(move |(i, e)| {
        let row = Rect::from_min_size(pos2(bounds.left(), y), vec2(bounds.width(), e.height()));
        y = row.bottom();
        (i, e, row)
    })
}

/// Where the boxes of a menu go.
#[derive(Debug, Clone)]
struct Placement {
    main: Rect,
    /// The submenu of each entry that has one, by the entry's index.
    subs: Vec<(usize, Rect)>,
    /// Submenus and notes open on the left.
    left: bool,
}

impl Placement {
    /// Open below `anchor`, what the menu belongs to, or above it when there
    /// is no room below.  Submenus open level with their row: on the right
    /// or, when there is no room, on the left.  `subs` has the index of their
    /// entry, the top of its row inside the menu, and their size.
    fn new(anchor: Rect, main: Vec2, subs: &[(usize, f32, Vec2)], screen: Option<Rect>) -> Placement {
        let mut at = anchor.left_bottom();
        let mut left = false;
        if let Some(screen) = screen {
            if at.y + main.y > screen.bottom() {
                let above = anchor.top() - main.y;
                at.y = if above >= screen.top() { above } else { screen.bottom() - main.y };
            }
            at.y = at.y.max(screen.top());
            at.x = at.x.min(screen.right() - main.x).max(screen.left());
            let beside = subs.iter().map(|(_, _, size)| size.x - OVERLAP).fold(0.0, f32::max) + NOTE_GAP + font::grown(NOTE_W);
            left = at.x + main.x + beside > screen.right() && at.x - beside >= screen.left();
        }
        let main = Rect::from_min_size(at, main);
        let subs = subs.iter().map(|(i, row, size)| {
            let x = if left { main.left() + OVERLAP - size.x } else { main.right() - OVERLAP };
            let mut y = main.top() + row - BORDER;
            if let Some(screen) = screen {
                y = y.min(screen.bottom() - size.y).max(screen.top());
            }
            (*i, Rect::from_min_size(pos2(x, y), *size))
        });
        Placement { main, subs: subs.collect(), left }
    }

    /// The window with all of it, and room for the notes and the shadows.
    fn window(&self) -> Rect {
        let mut all = self.subs.iter().fold(self.main, |all, (_, sub)| all.union(*sub));
        let note = NOTE_GAP + font::grown(NOTE_W);
        if self.left {
            all.min.x -= note;
        } else {
            all.max.x += note;
        }
        all.expand(SHADOW)
    }

    fn translated(mut self, by: Vec2) -> Placement {
        self.main = self.main.translate(by);
        for (_, sub) in &mut self.subs {
            *sub = sub.translate(by);
        }
        self
    }

    fn sub(&self, index: usize) -> Option<Rect> {
        self.subs.iter().find(|(i, _)| *i == index).map(|(_, rect)| *rect)
    }
}

// ---------------------------------------------------------------------------
// The open menu

struct OpenMenu {
    kind: MenuKind,
    /// What the menu belongs to, in screen points.
    anchor: Rect,
    /// The highlighted row of the menu, and of the open submenu.
    row: Option<usize>,
    sub_row: Option<usize>,
    /// The entry whose submenu is open.
    sub: Option<usize>,
    /// When the pointer moved the highlight there; none after a key did.
    since: Option<f64>,
    pointer: Option<Pos2>,
    was_focused: bool,
    frames: u32,
}

impl OpenMenu {
    fn new(kind: MenuKind, anchor: Rect) -> OpenMenu {
        OpenMenu { kind, anchor, row: None, sub_row: None, sub: None, since: None, pointer: None, was_focused: false, frames: 0 }
    }

    /// The pointer is on row `index`, which `opens` a submenu or not.
    fn point_at(&mut self, index: usize, opens: bool, moved: bool, now: f64) {
        if moved && (self.row != Some(index) || self.sub_row.is_some() || self.since.is_none()) {
            self.row = Some(index);
            self.sub_row = None;
            self.since = Some(now);
        }
        let Some(since) = self.since.filter(|_| self.row == Some(index) && self.sub_row.is_none()) else { return };
        let wanted = opens.then_some(index);
        if self.sub != wanted && (self.sub.is_none() || now - since >= SUBMENU_DELAY) {
            self.sub = wanted;
        }
    }

    /// The pointer is on row `index` of the open submenu.
    fn point_into_sub(&mut self, index: usize, moved: bool, now: f64) {
        if moved && (self.sub_row != Some(index) || self.since.is_none()) {
            self.row = self.sub;
            self.sub_row = Some(index);
            self.since = Some(now);
        }
    }

    /// Move the highlight with the arrow keys; returns the action of an entry
    /// chosen with Enter.
    fn keyboard(&mut self, ui: &Ui, entries: &[Entry]) -> Option<AppAction> {
        let pressed = |key: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let next = |entries: &[Entry], from: Option<usize>, down: bool| {
            let n = entries.len();
            let from = from.unwrap_or(if down { n - 1 } else { 0 });
            (1..=n).map(|k| if down { (from + k) % n } else { (from + n - k) % n }).find(|i| entries[*i].usable())
        };
        // The keys work in the submenu once a row of it is highlighted.
        let inside = self.sub.filter(|_| self.sub_row.is_some()).and_then(|i| match entries.get(i) {
            Some(Entry::Sub { items, .. }) => Some(items.as_slice()),
            _ => None,
        });
        for (key, down) in [(Key::ArrowDown, true), (Key::ArrowUp, false)] {
            if pressed(key) {
                match inside {
                    Some(items) => self.sub_row = next(items, self.sub_row, down),
                    None => {
                        self.row = next(entries, self.row, down);
                        self.sub = None;
                    }
                }
                self.since = None;
            }
        }
        let enter = pressed(Key::Enter) || pressed(Key::Space);
        if let Some(items) = inside {
            if pressed(Key::ArrowLeft) {
                self.sub_row = None;
                self.since = None;
                return None;
            }
            return match items.get(self.sub_row?)? {
                Entry::Item(item) if enter => item.action.clone(),
                _ => None,
            };
        }
        match entries.get(self.row?)? {
            Entry::Sub { items, .. } if enter || pressed(Key::ArrowRight) => {
                self.sub = self.row;
                self.sub_row = next(items, None, true);
                self.since = None;
                None
            }
            Entry::Item(item) if enter => item.action.clone(),
            _ => None,
        }
    }

    /// Whether the pointer rested long enough for a note to show.
    fn rested(&self, now: f64) -> bool {
        self.since.is_some_and(|since| now - since >= NOTE_DELAY)
    }
}

/// The menu system: at most one menu is open.
#[derive(Default)]
pub struct Menus {
    open: Option<OpenMenu>,
    closed_at: f64,
    closed_kind: Option<MenuKind>,
    /// A submenu to open by label (used by the screenshot tour).
    want_sub: Option<&'static str>,
    /// The boxes' backgrounds: menu, submenu and note.
    backgrounds: [BackgroundCache; 3],
}

impl Menus {
    /// True while `kind` is open.
    pub fn is_open(&self, kind: MenuKind) -> bool {
        self.open.as_ref().is_some_and(|m| m.kind == kind)
    }

    /// True while any menu is open.
    pub fn any_open(&self) -> bool {
        self.open.is_some()
    }

    /// Open `kind` at `anchor` (what was clicked, in screen points), or close
    /// it if it is the menu that just closed because this very click took its
    /// focus.
    pub fn toggle(&mut self, kind: MenuKind, anchor: Rect, now: f64) {
        if self.is_open(kind) || (self.closed_kind == Some(kind) && now - self.closed_at < 0.35) {
            self.close(now);
            self.closed_kind = None;
            return;
        }
        self.open(kind, anchor);
    }

    /// Open `kind` at `anchor`.
    pub fn open(&mut self, kind: MenuKind, anchor: Rect) {
        self.open = Some(OpenMenu::new(kind, anchor));
    }

    /// Open the submenu labelled `label` of the open menu.
    pub fn open_sub(&mut self, label: &'static str) {
        self.want_sub = Some(label);
    }

    /// Close whatever is open.
    pub fn close(&mut self, now: f64) {
        if let Some(m) = self.open.take() {
            self.closed_at = now;
            self.closed_kind = Some(m.kind);
        }
    }

    /// Show the open menu, if any, inside `screen`; returns the chosen action.
    pub fn show(&mut self, ctx: &egui::Context, env: &MenuEnv<'_>, screen: Option<Rect>, now: f64) -> Option<AppAction> {
        let menu = self.open.as_mut()?;
        let entries = match menu.kind {
            MenuKind::Main => main_menu(env),
            MenuKind::Device(id) => device_menu(env, id),
        };
        if entries.is_empty() {
            self.close(now);
            return None;
        }
        if let Some(want) = self.want_sub.take() {
            menu.row = entries.iter().position(|e| e.label() == want);
            menu.sub = menu.row;
        }
        let subs: Vec<(usize, f32, Vec2)> = rows(&entries, Rect::ZERO)
            .filter_map(|(i, entry, row)| match entry {
                Entry::Sub { items, .. } => Some((i, row.top(), box_size(ctx, items))),
                _ => None,
            })
            .collect();
        let place = Placement::new(menu.anchor, box_size(ctx, &entries), &subs, screen);
        let window = place.window();
        let place = place.translated(-window.min.to_vec2());

        let builder = platform::popup_builder(WINDOW_TITLE, true).with_position(window.min).with_inner_size(window.size());
        let mut action = None;
        let mut close = false;
        let mut paper = Paper::new(env.prefs, &mut self.backgrounds, now);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("openvrx-menu"), builder, |ctx, _class| {
            crate::tour::collect(ctx);
            menu.frames += 1;
            if menu.frames == 1 {
                platform::show_popup(WINDOW_TITLE, true);
            }
            if menu.frames == 2 {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            match ctx.input(|i| i.viewport().focused) {
                Some(true) => menu.was_focused = true,
                Some(false) if menu.was_focused => close = true,
                _ => {}
            }
            if ctx.input(|i| i.key_pressed(Key::Escape) || i.viewport().close_requested()) {
                close = true;
            }
            egui::CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                let pointer = ui.input(|i| i.pointer.hover_pos());
                let moved = pointer != std::mem::replace(&mut menu.pointer, pointer);
                let on = |rect: Rect| pointer.is_some_and(|p| rect.contains(p));
                let mut note = None;

                // The open submenu lies over the menu's edge.
                let covered = menu.sub.and_then(|s| place.sub(s)).is_some_and(on);
                paper.paint(ui, 0, place.main);
                for (i, entry, row) in rows(&entries, place.main) {
                    let clicked = row_ui(ui, &paper.palette, row, entry, menu.row == Some(i));
                    if covered || matches!(entry, Entry::Sep) {
                        continue;
                    }
                    if on(row) {
                        menu.point_at(i, matches!(entry, Entry::Sub { .. }), moved, now);
                        note = entry.why().map(|why| (why, row));
                    }
                    if let (Entry::Item(item), true) = (entry, clicked) {
                        action = item.action.clone();
                    }
                }
                if let Some((bounds, Entry::Sub { items, .. })) = menu.sub.and_then(|s| place.sub(s).zip(entries.get(s))) {
                    paper.paint(ui, 1, bounds);
                    for (i, entry, row) in rows(items, bounds) {
                        let clicked = row_ui(ui, &paper.palette, row, entry, menu.sub_row == Some(i));
                        if on(row) && !matches!(entry, Entry::Sep) {
                            menu.point_into_sub(i, moved, now);
                            note = entry.why().map(|why| (why, row));
                        }
                        if let (Entry::Item(item), true) = (entry, clicked) {
                            action = item.action.clone();
                        }
                    }
                }
                if action.is_none() {
                    action = menu.keyboard(ui, &entries);
                }
                if let Some((why, row)) = note {
                    if menu.rested(now) {
                        paint_note(ui, &mut paper, why, row, place.left);
                    }
                }

                // A click in the see-through area around the boxes closes the
                // menu.
                let inside = |p: Pos2| place.main.contains(p) || menu.sub.and_then(|s| place.sub(s)).is_some_and(|sub| sub.contains(p));
                if ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !inside(p))) {
                    close = true;
                }
            });
            // Submenus and notes also change while the pointer rests.
            if menu.since.is_some_and(|since| now - since < NOTE_DELAY + 0.1) {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        });
        if close || action.is_some() {
            self.close(now);
        }
        if action.is_some() {
            // Choosing an entry isn't a click elsewhere: the button that
            // opened the menu may open it again at once.
            self.closed_kind = None;
        }
        action
    }
}

// ---------------------------------------------------------------------------
// Painting

/// What the menus are painted on: the theme's surface or the status window's
/// background.
struct Paper<'a> {
    palette: Palette,
    skin: Option<&'a Skin>,
    backgrounds: &'a mut [BackgroundCache; 3],
    now: f64,
}

impl<'a> Paper<'a> {
    fn new(prefs: &'a Prefs, backgrounds: &'a mut [BackgroundCache; 3], now: f64) -> Paper<'a> {
        let skin = prefs.surfaces.menus.then_some(&prefs.skin);
        let palette = skin.map_or_else(palette, |skin| Ink::new(skin, &backgrounds[0], &prefs.look).palette(&prefs.look));
        Paper { palette, skin, backgrounds, now }
    }

    /// Paint one of the boxes.
    fn paint(&mut self, ui: &Ui, which: usize, rect: Rect) {
        let (painter, light) = (ui.painter(), palette().is_light());
        let s = styled::with(Element::Menu, &self.palette);
        let radius = s.corner(RADIUS);
        let stock = egui::epaint::Shadow { offset: [0, 5], blur: 14, spread: 0, color: Color32::from_black_alpha(if light { 50 } else { 120 }) };
        let shadow = s.shadow(stock);
        if shadow.blur > 0 {
            painter.add(shadow.as_shape(rect, radius));
        }
        match self.skin {
            Some(skin) => {
                skin::paint_background(painter, rect, radius, &skin.background, &mut self.backgrounds[which], self.now, !light);
                skin::paint_border(painter, rect, radius, &skin.border);
            }
            None => {
                // The note beside a greyed-out entry may have a fill of its own.
                let note = styled::with(Element::MenuNote, &self.palette);
                let fill = if which == 2 && note.has_fill() { note.fill(self.palette.surface_top) } else { s.fill(self.palette.surface_top) };
                let stroke = Stroke::new(s.border_width(BORDER), s.border(self.palette.stroke_hi));
                painter.rect(rect, radius, fill, stroke, StrokeKind::Inside);
            }
        }
    }
}

/// Draw one row; returns whether it was clicked.
fn row_ui(ui: &mut Ui, p: &Palette, row: Rect, entry: &Entry, highlighted: bool) -> bool {
    let s = styled::with(Element::Menu, p);
    let (icon, label, mark) = match entry {
        Entry::Sep => {
            ui.painter().rect_filled(row.shrink2(vec2(8.0, 0.0)), CornerRadius::ZERO, p.stroke);
            return false;
        }
        Entry::Item(item) => (item.icon, item.label, item.checked.then_some((icons::CHECK, p.accent_text))),
        Entry::Sub { icon, label, .. } => (*icon, *label, Some((icons::CARET_RIGHT, p.text_dim))),
    };
    let usable = entry.usable();
    let id = Id::new(("menu-row", row.left() as i32, row.top() as i32));
    let response = ui.interact(row, id, if usable { Sense::click() } else { Sense::hover() });
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, usable, label));
    let painter = ui.painter();
    if highlighted && usable {
        painter.rect_filled(row.shrink2(vec2(4.0, 1.0)), metrics::corner(5), s.accent(p.accent_soft));
    }
    let y = row.center().y;
    let (icon_color, text_color) = if usable { (p.accent_text, s.text(p.text_strong)) } else { (p.text_faint, p.text_faint) };
    painter.text(pos2(row.left() + ICON_X, y), Align2::CENTER_CENTER, icon, font::icon(font::grown(14.0)), icon_color);
    painter.text(pos2(row.left() + TEXT_X, y), Align2::LEFT_CENTER, label, font::regular(text_size()), text_color);
    if let Some((glyph, color)) = mark {
        painter.text(pos2(row.right() - 14.0, y), Align2::CENTER_CENTER, glyph, font::icon(font::grown(12.0)), color);
    }
    response.clicked()
}

/// Why the entry in `row` is greyed out, in a box beside it.
fn paint_note(ui: &Ui, paper: &mut Paper<'_>, why: &str, row: Rect, left: bool) {
    let note = styled::with(Element::MenuNote, &paper.palette);
    let color = note.text(paper.palette.text);
    let pad = vec2(9.0, 6.0);
    let size = note.text_size(TEXT);
    let text = ui.fonts(|f| f.layout_job(LayoutJob::simple(why.to_owned(), font::regular(size), color, font::grown(NOTE_W) - pad.x * 2.0)));
    let size = text.size() + pad * 2.0;
    let x = if left { row.left() - NOTE_GAP - size.x } else { row.right() + NOTE_GAP };
    let y = row.top().min(ui.max_rect().bottom() - SHADOW - size.y);
    let rect = Rect::from_min_size(pos2(x, y), size);
    paper.paint(ui, 2, rect);
    ui.painter().galley(rect.min + pad, text, color);
}

#[cfg(test)]
mod tests;
