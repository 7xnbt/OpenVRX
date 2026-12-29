//! The line at the top of the main panel: the way back, and what is shown or
//! the search in the library.  The desktop and the pages of other programs
//! have the whole panel instead.

use egui::{pos2, vec2, Align2, Color32, Rect, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, mix, palette, with_alpha};
use openvrx_brand::{icons, styled};

use super::widgets::{self, line, touch, BODY};
use super::HEADER;
use crate::placement::PANEL;
use crate::state::{Action, Device, Page, State};

/// Where the line between the way back and the rest is.
const DIVIDER: f32 = 96.0;

/// Name and icon of a page.
pub fn title(state: &State) -> (String, &'static str) {
    match state.page {
        Page::Library => ("Library".into(), icons::HOUSE),
        Page::Playing if state.leaving().is_some() => ("Closing".into(), icons::HOURGLASS),
        Page::Playing => ("Now playing".into(), icons::PLAY_CIRCLE),
        Page::Desktop => ("Desktop".into(), icons::MONITOR),
        Page::Room => ("Room".into(), icons::BOUNDING_BOX),
        Page::Settings(_) => ("Settings".into(), icons::GEAR_SIX),
        Page::Other(_) => (state.other().map_or_else(|| "Closed".into(), |p| p.name.clone()), icons::APP_WINDOW),
    }
}

/// The icon that shows how full a battery is.
pub fn battery_icon(device: &Device) -> &'static str {
    let level = device.battery.unwrap_or(0.0);
    match () {
        _ if device.charging => icons::BATTERY_CHARGING,
        _ if level < 0.10 => icons::BATTERY_EMPTY,
        _ if level < 0.35 => icons::BATTERY_LOW,
        _ if level < 0.65 => icons::BATTERY_MEDIUM,
        _ if level < 0.90 => icons::BATTERY_HIGH,
        _ => icons::BATTERY_FULL,
    }
}

/// Green while there is enough in it, red when it is nearly empty.
pub fn battery_color(device: &Device) -> Color32 {
    let p = palette();
    match device.battery {
        Some(level) if level < 0.10 && !device.charging => p.bad,
        Some(level) if level < 0.25 && !device.charging => p.warn,
        _ => p.ok,
    }
}

/// Show it.
pub fn header(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let p = palette();
    let s = styled::of(Element::DashHeader);
    let y = HEADER / 2.0;
    let can = !state.back.is_empty();
    let back = touch(ui, Rect::from_min_max(pos2(4.0, 3.0), pos2(DIVIDER - 4.0, HEADER - 3.0)), "back", can);
    let ink = if can { mix(s.text(p.text_dim), p.text_strong, back.hover) } else { with_alpha(p.text_faint, 0.7) };
    widgets::icon(ui, pos2(back.rect.left() + 20.0, y), icons::ARROW_LEFT, 20.0, ink);
    line(ui, pos2(back.rect.left() + 38.0, y), Align2::LEFT_CENTER, "Back", font::regular(BODY), ink, 50.0);
    if back.clicked {
        act.push(Action::Back);
    }
    ui.painter().vline(DIVIDER, 9.0..=HEADER - 9.0, egui::Stroke::new(1.0, p.stroke_hi));
    if state.page == Page::Library {
        search(ui, state, act);
    } else {
        let (title, glyph) = title(state);
        widgets::icon(ui, pos2(DIVIDER + 24.0, y), glyph, 20.0, s.text(p.text_dim));
        let width = PANEL.x - DIVIDER - 60.0;
        line(ui, pos2(DIVIDER + 42.0, y), Align2::LEFT_CENTER, &title, font::semibold(s.text_size(16.0)), s.text(p.text_strong), width);
    }
}

/// The search in the library.  It is typed with the dashboard's keyboard.
fn search(ui: &Ui, state: &State, act: &mut Vec<Action>) {
    let p = palette();
    let y = HEADER / 2.0;
    let typing = state.keyboard.as_ref().is_some_and(|k| k.search);
    // The keyboard of a program that waits for a text isn't taken away.
    let can = typing || state.keyboard.is_none();
    let searched = !state.search.is_empty();
    let right = PANEL.x - if searched { 56.0 } else { 12.0 };
    let field = Rect::from_min_max(pos2(DIVIDER + 4.0, 3.0), pos2(right, HEADER - 3.0));
    let touch = touch(ui, field, "search", can);
    let on = touch.hover.max(if typing { 1.0 } else { 0.0 });
    widgets::icon(ui, pos2(DIVIDER + 24.0, y), icons::MAGNIFYING_GLASS, 18.0, mix(p.text_dim, p.text_strong, on));
    let at = pos2(DIVIDER + 42.0, y);
    let end = if searched {
        line(ui, at, Align2::LEFT_CENTER, &state.search, font::regular(BODY), p.text_strong, field.width() - 60.0).right()
    } else {
        line(ui, at, Align2::LEFT_CENTER, "Search your library", font::regular(BODY), mix(p.text_dim, p.text_strong, on), field.width() - 60.0);
        at.x - 3.0
    };
    if typing {
        ui.painter().vline(end + 2.0, y - 10.0..=y + 10.0, egui::Stroke::new(2.0, p.accent));
    }
    if touch.clicked {
        act.push(Action::Search(!typing));
    }
    if searched {
        let clear = Rect::from_center_size(pos2(PANEL.x - 30.0, y), vec2(40.0, HEADER - 6.0));
        let touch = widgets::touch(ui, clear, "search-clear", true);
        widgets::icon(ui, touch.rect.center(), icons::X, 18.0, mix(p.text_dim, p.text_strong, touch.hover));
        if touch.clicked {
            act.push(Action::ClearSearch);
        }
    }
}
