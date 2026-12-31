//! The bar below the main panel: a plate of its own for the way home, and a
//! long one with what is open on its left and the headset's state on its
//! right, in the arrangement of SteamVR's.

use egui::{pos2, vec2, Color32, CornerRadius, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::logo::LogoPose;
use openvrx_brand::own_icon::IconPlace;
use openvrx_brand::theme::{font, mix, palette, with_alpha};
use openvrx_brand::{icon_paint, icons, mark, metrics, motion, styled};

use super::header::{battery_color, battery_icon};
use super::widgets::{self, lay_out, touch, touch_as, SMALL};
use super::{begin, whole};
use crate::placement::{BAR, BAR_HEIGHT, BAR_TOP};
use crate::state::{Action, Page, Popover, Role, State};

/// Width of the plate for the way home.
const HOME: f32 = 80.0;
/// Space between the two plates.
const APART: f32 = 15.0;
/// Width of a thing that is open.
const TAB: f32 = 74.0;
/// Width of the one that runs, with its picture.
const GAME: f32 = 122.0;
/// Width of a button on the right.
const TOOL: f32 = 58.0;
/// The long plate is at least this wide, unless the user took things from it.
const LEAST: f32 = 590.0;
/// Monitors that have a tab; the others are in a menu.
const MONITORS: usize = 3;
/// Pages of other programs that have a tab; the others are in a menu.
pub const INLINE_PAGES: usize = 2;
/// Where the bar can be grabbed to move the dashboard.
pub const HANDLE: Rect = Rect { min: pos2(BAR.x / 2.0 - 170.0, BAR_TOP + BAR_HEIGHT + 2.0), max: pos2(BAR.x / 2.0 + 170.0, BAR.y) };

/// Something that is open and can be shown.
struct Tab {
    name: String,
    label: String,
    /// None when its own is laid over the bar.
    icon: Option<IconPlace>,
    on: bool,
    /// What a click asks for.
    actions: Vec<Action>,
}

/// The name of what the pointer is on, above it.
fn hint(ui: &Ui, x: f32, text: &str, opacity: f32) {
    let p = palette();
    let galley = lay_out(ui, text, font::semibold(SMALL), with_alpha(p.text_strong, opacity), 260.0, 1);
    let size = vec2(galley.size().x + 22.0, 25.0);
    let x = x.clamp(size.x / 2.0 + 2.0, BAR.x - size.x / 2.0 - 2.0);
    let rect = Rect::from_center_size(pos2(x, BAR_TOP / 2.0 - 1.0), size);
    ui.painter().rect_filled(rect, metrics::corner(4), with_alpha(widgets::control(), opacity));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

/// The blue mark at the lower edge of what is shown.  It rises a little as
/// it comes.
fn shown_mark(ui: &Ui, rect: Rect, name: &str, on: bool) {
    let part = motion::bool(ui.ctx(), Id::new((name, "shown")), on, motion::FAST);
    if part > 0.0 {
        let accent = styled::of(Element::DashBarButton).accent(palette().accent);
        let mark = Rect::from_min_max(pos2(rect.center().x - 16.0, rect.bottom() - 4.0 * part), pos2(rect.center().x + 16.0, rect.bottom()));
        ui.painter().rect_filled(mark, CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, accent);
    }
}

/// The light behind a thing of the bar while the pointer is on it, as high as
/// the bar.
fn light(ui: &Ui, rect: Rect, hover: f32, corner: CornerRadius) {
    if hover > 0.0 {
        ui.painter().rect_filled(rect, corner, with_alpha(palette().surface_hi, hover));
    }
}

fn plate(ui: &Ui, rect: Rect) -> CornerRadius {
    let p = palette();
    let s = styled::of(Element::DashBar);
    let corner = s.corner(6);
    ui.painter().rect(rect, corner, s.fill(p.bg0), Stroke::new(s.border_width(0.0), s.border(p.stroke)), StrokeKind::Inside);
    corner
}

/// The way home: the library.
fn home(ui: &Ui, state: &State, rect: Rect, act: &mut Vec<Action>) {
    let p = palette();
    let corner = plate(ui, rect);
    let touch = touch(ui, rect, "home", true);
    light(ui, rect, touch.hover, corner);
    let ink = mix(p.text, p.text_strong, touch.hover);
    let place = Rect::from_center_size(touch.rect.center(), egui::Vec2::splat(44.0));
    mark::paint_logo_flat(ui.painter(), place, &LogoPose::REST, ink, ink, Color32::TRANSPARENT);
    let on = !matches!(state.page, Page::Desktop | Page::Playing | Page::Other(_));
    shown_mark(ui, rect, "home", on);
    if touch.hover > 0.0 {
        hint(ui, rect.center().x, "Home", touch.hover);
    }
    if touch.clicked {
        act.push(Action::Show(Page::Library));
    }
}

/// What is open and has a tab, except for the application that runs.
fn tabs(state: &State) -> (Vec<Tab>, Vec<Tab>) {
    let count = state.desktop.monitors.len();
    let monitors = monitors_in_bar(state).into_iter().map(|index| Tab {
        name: if index == 0 { "desktop".into() } else { format!("desktop:{}", index + 1) },
        label: if count > 1 { format!("Desktop {}", index + 1) } else { "Desktop".into() },
        icon: Some(IconPlace::DashMonitors),
        on: shown_monitor(state) == Some(index),
        actions: show_monitor(state, index),
    });
    let pages = pages_in_bar(state).into_iter().map(|index| {
        let page = &state.others[index];
        Tab {
            name: format!("page:{}", page.overlay),
            label: page.name.clone(),
            icon: page.icon.is_none().then_some(IconPlace::DashPrograms),
            on: state.page == Page::Other(page.overlay),
            actions: vec![Action::Show(Page::Other(page.overlay))],
        }
    });
    (monitors.collect(), pages.collect())
}

/// Show the desktop with one of the monitors.
pub(super) fn show_monitor(state: &State, index: usize) -> Vec<Action> {
    let mut actions = vec![Action::Show(Page::Desktop)];
    if state.desktop.selected != index {
        actions.push(Action::Monitor(index));
    }
    actions
}

fn tab(ui: &Ui, rect: Rect, tab: Tab, corner: CornerRadius, act: &mut Vec<Action>) {
    let p = palette();
    let b = styled::of(Element::DashBarButton);
    let touch = touch(ui, rect, &tab.name, true);
    light(ui, rect, touch.hover, corner);
    if let Some(icon) = tab.icon {
        let lit = touch.hover.max(if tab.on { 1.0 } else { 0.0 });
        let ink = mix(b.text(p.text_dim), p.text_strong, lit);
        widgets::own_icon(ui, touch.rect.center(), (icon, icon_paint::glyph(icon)), 32.0, ink, lit, &[with_alpha(p.surface_hi, touch.hover)]);
    }
    shown_mark(ui, rect, &tab.name, tab.on);
    if touch.hover > 0.0 {
        hint(ui, rect.center().x, &tab.label, touch.hover);
    }
    if touch.clicked {
        act.extend(tab.actions);
    }
}

/// What runs, starts or closes: its picture, and what it is waited for.
fn game(ui: &Ui, state: &State, rect: Rect, corner: CornerRadius, act: &mut Vec<Action>) {
    let p = palette();
    // What starts has the library as its page, all others the one for them.
    let page = if state.running().is_none() && state.starting.is_some() { Page::Library } else { Page::Playing };
    let (name, key, words, runs) = match (state.running(), &state.starting) {
        (Some(running), _) => {
            let words = if running.session.fps >= 1.0 { "" } else { "Waiting" };
            (running.name().to_owned(), running.key().to_owned(), words, true)
        }
        (None, Some(starting)) => {
            let words = if state.waits_for().is_some() { "Waiting" } else { "Starting" };
            (starting.name.clone(), starting.key.clone(), words, false)
        }
        (None, None) => match state.leaving() {
            Some(leaving) => (leaving.name.to_owned(), leaving.key.to_owned(), "Closing", false),
            None => return,
        },
    };
    let touch = touch(ui, rect, "playing", true);
    light(ui, rect, touch.hover, corner);
    let width = GAME - 26.0;
    let size = vec2(width, width / (460.0 / 215.0));
    // In the middle, and higher while there are words below it.
    let up = motion::bool(ui.ctx(), Id::new("playing words"), !words.is_empty(), motion::FAST);
    let middle = rect.center().y - size.y / 2.0;
    let picture = Rect::from_min_size(pos2(rect.center().x - width / 2.0, middle + (rect.top() + 9.0 - middle) * up), size);
    widgets::picture(ui, picture, 4, state.pictures.get(&key), &name, if runs { 0.0 } else { 0.4 });
    if !runs {
        widgets::spinner(ui, picture.center(), 11.0);
    }
    if !words.is_empty() {
        let words = lay_out(ui, words, font::semibold(12.5), mix(p.text_dim, p.text_strong, touch.hover), width, 1);
        let y = (picture.bottom() + rect.bottom() - 5.0) / 2.0;
        ui.painter().galley(pos2(rect.center().x, y) - words.size() / 2.0, words, p.text);
    }
    shown_mark(ui, rect, "playing", page == Page::Playing && state.page == page);
    if touch.hover > 0.0 {
        hint(ui, rect.center().x, &name, touch.hover);
    }
    if touch.clicked {
        act.push(Action::Show(page));
    }
}

/// The shade over the right part of the bar.
fn shade() -> Color32 {
    with_alpha(palette().well, 0.55)
}

/// A round button, which stands on `under` on the plate.  Returns whether it
/// was clicked.
fn tool(ui: &Ui, rect: Rect, name: &str, label: &str, icon: (IconPlace, &str), under: Color32, on: bool) -> bool {
    let p = palette();
    let b = styled::of(Element::DashBarButton);
    let touch = touch(ui, rect, name, true);
    let round = Rect::from_center_size(touch.rect.center(), egui::Vec2::splat(46.0 * touch.rect.height() / rect.height()));
    let part = motion::bool(ui.ctx(), Id::new((name, "on")), on, motion::FAST);
    let fill = mix(with_alpha(widgets::control(), touch.hover), b.accent(p.accent), part);
    ui.painter().rect_filled(round, metrics::corners().pill(round.height()), fill);
    let ink = mix(mix(b.text(p.text_dim), p.text_strong, touch.hover), p.accent_ink, part);
    widgets::own_icon(ui, round.center(), icon, 26.0, ink, touch.hover.max(part), &[under, fill]);
    if touch.hover > 0.0 {
        hint(ui, rect.center().x, label, touch.hover);
    }
    touch.clicked
}

/// The icons below the clock: batteries, then the sound.  There is always
/// one, because the way to the quick settings is there.
fn small_icons(state: &State) -> Vec<(&'static str, Color32)> {
    let p = palette();
    let mut all = Vec::new();
    if state.config.dashboard.batteries {
        let devices = [Role::Headset, Role::Left, Role::Right].into_iter().filter_map(|role| state.device(role));
        all.extend(devices.filter(|d| d.battery.is_some()).map(|d| (battery_icon(d), battery_color(d))));
    }
    let shows_sound = state.config.dashboard.layout.sound;
    let sound = state.sound.output.as_ref().filter(|_| shows_sound).map(|o| if o.muted || o.level <= 0.0 { icons::SPEAKER_X } else { icons::SPEAKER_HIGH });
    all.extend(sound.map(|glyph| (glyph, p.text_dim)));
    if shows_sound && state.sound.input.as_ref().is_some_and(|i| i.muted) {
        all.push((icons::MICROPHONE_SLASH, p.text_dim));
    }
    if all.is_empty() {
        all.push((icons::SLIDERS_HORIZONTAL, p.text_dim));
    }
    all
}

/// Width of an icon below the clock, with the space after it.
const SMALL_ICON: f32 = 25.0;

/// The clock with what is below it, all of which opens the quick settings.
/// `clock` is empty when it isn't to be shown.
fn status(ui: &Ui, state: &State, rect: Rect, clock: &str, act: &mut Vec<Action>) {
    let p = palette();
    let s = styled::of(Element::DashHeader);
    let touch = touch(ui, rect, "quick", true);
    let on = motion::bool(ui.ctx(), Id::new(("quick", "on")), state.popover == Some(Popover::Quick), motion::FAST);
    ui.painter().rect_filled(rect.shrink2(vec2(3.0, 8.0)), metrics::corner(6), with_alpha(p.surface_hi, touch.hover.max(on)));
    let icons = small_icons(state);
    let small = icons.len() as f32 * SMALL_ICON - 4.0;
    let y = if clock.is_empty() {
        rect.center().y
    } else {
        let ink = mix(s.text(p.text_dim), p.text_strong, touch.hover.max(on));
        let galley = lay_out(ui, clock, font::semibold(s.text_size(22.0)), ink, rect.width(), 1);
        ui.painter().galley(pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - 1.0 - galley.size().y), galley, ink);
        rect.center().y + 14.0
    };
    let mut x = rect.center().x - small / 2.0 + (SMALL_ICON - 4.0) / 2.0;
    for (glyph, color) in icons {
        widgets::icon(ui, pos2(x, y), glyph, 21.0, color);
        x += SMALL_ICON;
    }
    if touch.hover > 0.0 {
        hint(ui, rect.center().x, "Quick settings", touch.hover);
    }
    if touch.clicked {
        act.push(Action::Toggle(Popover::Quick, pos2(rect.center().x, rect.center().y)));
    }
}

/// The handle below the bar.  It moves the dashboard, which happens outside
/// of here: dragging in a thing that moves along is a riddle.
fn handle(ui: &Ui) {
    let p = palette();
    let touch = touch_as(ui, HANDLE, "handle", true, Sense::drag());
    // It lies in front of the room, where a light line is hard to see.
    let rest = if p.is_light() { 0.45 } else { 0.15 };
    let color = if touch.down { p.accent } else { mix(p.stroke_hi, p.text_strong, rest + (1.0 - rest) * touch.hover) };
    let rect = Rect::from_center_size(pos2(HANDLE.center().x, HANDLE.top() + 12.0), vec2(250.0 + 25.0 * touch.hover, 6.0));
    ui.painter().rect_filled(rect, metrics::corners().pill(6.0), color);
}

/// The bar.
pub fn bar(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    whole(ctx, |ui| {
        let p = palette();
        let (mut monitors, mut pages) = tabs(state);
        let layout = &state.config.dashboard.layout;
        let has_game = state.running().is_some() || state.leaving().is_some();
        let busy = (layout.game || state.page == Page::Playing) && (has_game || state.starting.is_some());
        // The menu with everything that can be shown belongs to both kinds
        // of tabs.  Without them it is there while something of it is shown,
        // and while it is the only way to what runs.
        let has_more =
            layout.monitors || layout.programs || matches!(state.page, Page::Desktop | Page::Other(_)) || (!layout.game && has_game);
        let camera = state.camera.as_ref().filter(|c| layout.camera && c.present && c.allowed);
        let clock = if state.config.dashboard.clock { state.clock.as_str() } else { "" };

        let small = small_icons(state).len() as f32 * SMALL_ICON;
        let words = lay_out(ui, clock, font::semibold(styled::of(Element::DashHeader).text_size(22.0)), p.text, 200.0, 1).size().x;
        let info = words.max(small).max(60.0) + 34.0;
        let tools = usize::from(layout.recenter) + usize::from(camera.is_some());
        let right = TOOL * tools as f32 + info + 14.0;
        let most = BAR.x - 4.0 - HOME - APART;
        // What doesn't fit is in the menu behind the plus.
        let others = if busy { GAME } else { 0.0 } + if has_more { TOOL + 6.0 } else { 0.0 };
        fit(&mut monitors, &mut pages, ((most - right - others) / TAB).max(0.0) as usize);
        let left = (monitors.len() + pages.len()) as f32 * TAB + others;
        let is_whole = layout.monitors && layout.game && layout.programs && layout.recenter && layout.camera;
        let long = (left + right).max(if is_whole { LEAST } else { 0.0 }).min(most);

        let x = (BAR.x - HOME - APART - long) / 2.0;
        let square = Rect::from_min_size(pos2(x, BAR_TOP), vec2(HOME, BAR_HEIGHT));
        home(ui, state, square, act);
        let main = Rect::from_min_size(pos2(square.right() + APART, BAR_TOP), vec2(long, BAR_HEIGHT));
        super::mark(ctx, super::BAR_PLACE, Rect::from_min_max(square.min, pos2(main.right(), HANDLE.top())), false);
        let corner = plate(ui, main);
        // The right part is a little darker.
        let darker = Rect::from_min_max(pos2(main.right() - right, main.top()), main.max);
        let darker_corner = if left > 0.0 { CornerRadius { nw: 0, sw: 0, ..corner } } else { corner };
        ui.painter().rect_filled(darker, darker_corner, shade());

        let mut x = main.left();
        // Whatever is first has the round corners of the plate.
        let corner_at = |x: f32| if x <= main.left() { CornerRadius { ne: 0, se: 0, ..corner } } else { CornerRadius::ZERO };
        for one in monitors {
            tab(ui, Rect::from_min_size(pos2(x, main.top()), vec2(TAB, BAR_HEIGHT)), one, corner_at(x), act);
            x += TAB;
        }
        if busy {
            game(ui, state, Rect::from_min_size(pos2(x, main.top()), vec2(GAME, BAR_HEIGHT)), corner_at(x), act);
            x += GAME;
        }
        for one in pages {
            tab(ui, Rect::from_min_size(pos2(x, main.top()), vec2(TAB, BAR_HEIGHT)), one, corner_at(x), act);
            x += TAB;
        }
        if has_more {
            let more = Rect::from_min_size(pos2(x, main.top()), vec2(TOOL, BAR_HEIGHT));
            let icon = (IconPlace::DashMore, icon_paint::glyph(IconPlace::DashMore));
            if tool(ui, more, "pages", "Show something else", icon, Color32::TRANSPARENT, state.popover == Some(Popover::Pages)) {
                act.push(Action::Toggle(Popover::Pages, more.center()));
            }
        }

        let mut x = darker.left() + 4.0;
        let place = |x: f32| Rect::from_min_size(pos2(x, main.top()), vec2(TOOL, BAR_HEIGHT));
        if layout.recenter {
            let icon = (IconPlace::DashRecenter, icon_paint::glyph(IconPlace::DashRecenter));
            if tool(ui, place(x), "recenter", "Recenter", icon, shade(), false) {
                act.push(Action::Recenter);
            }
            x += TOOL;
        }
        if let Some(camera) = camera {
            let (label, glyph) = if camera.shown { ("Hide the room", icons::EYE) } else { ("See the room", icons::EYE_SLASH) };
            if tool(ui, place(x), "camera", label, (IconPlace::DashCamera, glyph), shade(), camera.shown) {
                act.push(Action::ShowCamera(!camera.shown));
            }
            x += TOOL;
        }
        status(ui, state, Rect::from_min_max(pos2(x, main.top()), pos2(main.right() - 8.0, main.bottom())), clock, act);
        handle(ui);
    });
}

/// Leave out tabs until there are `most`: the last pages first, then the last
/// monitors, but never the one that is shown.
fn fit(monitors: &mut Vec<Tab>, pages: &mut Vec<Tab>, most: usize) {
    while monitors.len() + pages.len() > most {
        let last = |tabs: &[Tab]| tabs.iter().rposition(|tab| !tab.on);
        if let Some(index) = last(pages) {
            pages.remove(index);
        } else if let Some(index) = last(monitors) {
            monitors.remove(index);
        } else {
            return;
        }
    }
}

/// The first `most` of `listed`.  The one that is shown always is among them,
/// also when it isn't listed.
fn first_ones(mut listed: Vec<usize>, shown: Option<usize>, most: usize) -> Vec<usize> {
    if let Some(shown) = shown {
        if listed.iter().position(|i| *i == shown).is_none_or(|place| place >= most) {
            listed.retain(|i| *i != shown);
            listed.insert((most - 1).min(listed.len()), shown);
        }
    }
    listed.truncate(most);
    listed
}

/// The monitor that is shown.  A single one, or one that isn't known yet, is
/// always the first.
fn shown_monitor(state: &State) -> Option<usize> {
    let count = state.desktop.monitors.len();
    let selected = if count < 2 { 0 } else { state.desktop.selected };
    (state.page == Page::Desktop && selected < count.max(1)).then_some(selected)
}

/// Which monitors have a tab: the first ones, or none if the user doesn't
/// want them, and the one that is shown.  The menu has all of them.
fn monitors_in_bar(state: &State) -> Vec<usize> {
    let count = if state.config.dashboard.layout.monitors { state.desktop.monitors.len().max(1) } else { 0 };
    first_ones((0..count).collect(), shown_monitor(state), MONITORS)
}

/// The same for the pages of other programs, as places in [`State::others`].
fn pages_in_bar(state: &State) -> Vec<usize> {
    let wanted = state.config.dashboard.layout.programs;
    let listed = (0..state.others.len()).filter(|i| wanted && !state.others[*i].options.unlisted).collect();
    let shown = state.others.iter().position(|p| state.page == Page::Other(p.overlay));
    first_ones(listed, shown, INLINE_PAGES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Monitor;

    #[test]
    fn the_page_that_is_shown_always_has_a_tab() {
        let mut state = State { others: crate::sample::pages(), ..State::default() };
        assert!(state.others.len() > INLINE_PAGES + 1, "the sample has enough of them");
        assert_eq!(pages_in_bar(&state), [0, 1]);
        state.page = Page::Other(state.others[2].overlay);
        assert_eq!(pages_in_bar(&state), [0, 2]);
        // One that isn't listed has a tab while it is shown.
        state.page = Page::Other(state.others[3].overlay);
        assert_eq!(pages_in_bar(&state), [0, 3]);
        state.page = Page::Library;
        state.others.truncate(1);
        assert_eq!(pages_in_bar(&state), [0]);
        state.others[0].options.unlisted = true;
        state.page = Page::Other(state.others[0].overlay);
        assert_eq!(pages_in_bar(&state), [0]);
    }

    #[test]
    fn tabs_that_do_not_fit_are_left_out_but_never_the_one_that_is_shown() {
        let tab = |name: &str, on| Tab { name: name.into(), label: String::new(), icon: None, on, actions: Vec::new() };
        let left = |on: &str, most| {
            let make = |names: &[&str]| names.iter().map(|n| tab(n, *n == on)).collect::<Vec<_>>();
            let (mut monitors, mut pages) = (make(&["m1", "m2", "m3"]), make(&["p1", "p2"]));
            fit(&mut monitors, &mut pages, most);
            monitors.iter().chain(&pages).map(|t| t.name.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(left("m1", 9), "m1 m2 m3 p1 p2");
        assert_eq!(left("m1", 4), "m1 m2 m3 p1");
        assert_eq!(left("p2", 4), "m1 m2 m3 p2");
        assert_eq!(left("m3", 2), "m1 m3");
        assert_eq!(left("p2", 0), "p2");
    }

    #[test]
    fn every_monitor_has_a_tab_up_to_three() {
        let monitor = |n: i32| Monitor { device: n.to_string(), area: [n * 100, 0, n * 100 + 100, 50], primary: n == 0 };
        let mut state = State { page: Page::Desktop, ..State::default() };
        assert_eq!(tabs(&state).0.len(), 1, "the desktop is there before its monitors are known");
        state.desktop.monitors = (0..5).map(monitor).collect();
        state.desktop.selected = 1;
        let (tabs, _) = tabs(&state);
        assert_eq!(tabs.iter().map(|t| (t.name.as_str(), t.on)).collect::<Vec<_>>(), [("desktop", false), ("desktop:2", true), ("desktop:3", false)]);
        assert!(matches!(tabs[0].actions[..], [Action::Show(Page::Desktop), Action::Monitor(0)]));
        assert!(matches!(tabs[1].actions[..], [Action::Show(Page::Desktop)]));
        // One further back takes the last place while it is shown.
        state.desktop.selected = 4;
        assert_eq!(monitors_in_bar(&state), [0, 1, 4]);
        state.page = Page::Library;
        assert_eq!(monitors_in_bar(&state), [0, 1, 2]);
    }

    #[test]
    fn what_is_hidden_has_a_tab_while_it_is_shown() {
        let monitor = |n: i32| Monitor { device: n.to_string(), area: [n * 100, 0, n * 100 + 100, 50], primary: n == 0 };
        let mut state = State { others: crate::sample::pages(), ..State::default() };
        state.desktop.monitors = (0..2).map(monitor).collect();
        state.desktop.selected = 1;
        let layout = &mut state.config.dashboard.layout;
        (layout.monitors, layout.programs) = (false, false);
        let shown = |state: &State| {
            let (monitors, pages) = tabs(state);
            monitors.into_iter().chain(pages).map(|tab| (tab.name, tab.on)).collect::<Vec<_>>()
        };
        assert_eq!(shown(&state), []);
        state.page = Page::Desktop;
        assert_eq!(shown(&state), [("desktop:2".to_owned(), true)]);
        state.page = Page::Other(state.others[2].overlay);
        assert_eq!(shown(&state), [("page:103".to_owned(), true)]);
    }
}
