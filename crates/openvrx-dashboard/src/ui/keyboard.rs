//! The keyboard.

use egui::{pos2, vec2, Align2, Id, Rect, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, mix, palette};
use openvrx_brand::{icons, metrics, motion, styled};

use super::widgets::{self, line, Touch, SMALL};
use super::{begin, mark, mark_button, whole, KEYBOARD_PLACE};
use crate::desktop::keymap::{rows, Cell, Key, Keyboard, Purpose};
use crate::fingers::Finger;
use crate::placement::KEYBOARD;
use crate::state::{Action, State, Typing};

/// Space around the keys.
const PAD: f32 = 12.0;
/// Space between keys.
const BETWEEN: f32 = 6.0;
/// Height of a row of keys.
const ROW: f32 = 57.0;
/// Height of the line with the text.
const TEXT: f32 = 50.0;
/// A key that is held down repeats after this many seconds, and then this
/// often.
const REPEAT: (f64, f64) = (0.5, 0.07);

/// What is written on a key.
enum Cap {
    Text(String),
    Icon(&'static str),
}

fn cap(key: Key, keys: &Keyboard) -> Cap {
    let text = |t: &str| Cap::Text(t.to_owned());
    match key {
        Key::Character(code) => {
            if let Some(number) = function_key(code).filter(|_| keys.function) {
                return Cap::Text(format!("F{number}"));
            }
            Cap::Text(keys.layout.glyph(code, keys.shift.is_on(), keys.alt_gr.is_on()).text.clone())
        }
        Key::Space => text(""),
        Key::Enter => Cap::Icon(icons::ARROW_ELBOW_DOWN_LEFT),
        Key::Backspace => Cap::Icon(icons::BACKSPACE),
        Key::Tab => Cap::Icon(icons::ARROW_LINE_RIGHT),
        Key::Escape => text("Esc"),
        Key::Delete => text("Del"),
        Key::Left if keys.function => text("Home"),
        Key::Right if keys.function => text("End"),
        Key::Up if keys.function => text("PgUp"),
        Key::Down if keys.function => text("PgDn"),
        Key::Left => Cap::Icon(icons::ARROW_LEFT),
        Key::Right => Cap::Icon(icons::ARROW_RIGHT),
        Key::Up => Cap::Icon(icons::ARROW_UP),
        Key::Down => Cap::Icon(icons::ARROW_DOWN),
        Key::Shift => Cap::Icon(icons::ARROW_FAT_UP),
        Key::ShiftLock => Cap::Icon(icons::ARROW_FAT_LINE_UP),
        Key::Control => text("Ctrl"),
        Key::Alt => text("Alt"),
        Key::AltGr => text("AltGr"),
        Key::Windows if cfg!(windows) => Cap::Icon(icons::WINDOWS_LOGO),
        Key::Windows => text("Super"),
        Key::Function => text("Fn"),
        Key::Done => text("Done"),
        Key::Hide => Cap::Icon(icons::CARET_DOWN),
    }
}

/// Which F key a digit key is with Fn.
fn function_key(code: u16) -> Option<u16> {
    (0x02..=0x0D).contains(&code).then(|| code - 1)
}

/// A name for a key that nothing else on the keyboard has.
fn name(cell: &Cell, row: usize) -> String {
    match cell.key {
        Key::Character(code) => format!("key:{code}"),
        // Enter has a part in two rows, and Shift is twice in one.
        other => format!("key:{other:?}:{row}:{:.0}", cell.x),
    }
}

/// Show it.
pub fn keyboard(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    let Some(typing) = &state.keyboard else { return };
    whole(ctx, |ui| {
        let p = palette();
        let with_text = matches!(typing.purpose, Purpose::Text { .. }) || !typing.description.is_empty();
        let top = if with_text { TEXT } else { 0.0 };
        let height = top + 2.0 * PAD + 5.0 * ROW - BETWEEN;
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(KEYBOARD.x, height)).shrink(1.0);
        let s = styled::of(Element::DashKeyboard);
        ui.painter().rect(rect, s.corner(8), s.fill(p.bg0), egui::Stroke::new(1.5, p.stroke_hi), egui::StrokeKind::Inside);
        mark(ctx, KEYBOARD_PLACE, rect, false);
        if with_text {
            text_line(ui, typing, Rect::from_min_max(rect.min + vec2(PAD, 10.0), pos2(rect.right() - PAD, rect.top() + TEXT + 2.0)));
        }
        let (units, rows) = rows(typing.purpose);
        let unit = (rect.width() - 2.0 * PAD + BETWEEN) / units;
        for (row, cells) in rows.iter().enumerate() {
            let y = rect.top() + top + PAD + row as f32 * ROW;
            for cell in cells {
                let min = pos2(rect.left() + PAD + cell.x * unit, y);
                let place = Rect::from_min_size(min, vec2(cell.width * unit - BETWEEN, ROW - BETWEEN));
                key(ui, state, cell, row, place, act);
            }
        }
    });
}

/// What the fingers do with a key.
fn touch(ui: &Ui, rect: Rect, name: &str, fingers: &[Finger]) -> Touch {
    let ctx = ui.ctx();
    let hovered = fingers.iter().any(|finger| rect.contains(finger.at));
    let pressing = || fingers.iter().filter(|finger| finger.down.is_some_and(|at| rect.contains(at)));
    let (down, pressed) = (pressing().next().is_some(), pressing().any(|finger| finger.tapped));
    mark(ctx, name, rect, hovered);
    mark_button(ctx, rect);
    // Quick, so that it is seen where the hands are.
    let hover = motion::bool(ctx, Id::new((ctx.viewport_id(), name, "hover")), hovered, 0.06);
    Touch { rect, hover, clicked: pressed, pressed, down }
}

fn key(ui: &Ui, state: &State, cell: &Cell, row: usize, place: Rect, act: &mut Vec<Action>) {
    let p = palette();
    let s = styled::of(Element::DashKey);
    let cap = cap(cell.key, &state.keys);
    let empty = matches!(&cap, Cap::Text(t) if t.is_empty()) && cell.key != Key::Space;
    if empty {
        // The layout has nothing on this key.
        ui.painter().rect_filled(place, s.corner(4), mix(p.bg0, p.surface, 0.5));
        return;
    }
    let name = name(cell, row);
    // No gaps between keys: an unsteady hand always hits one.
    let touch = touch(ui, place.expand(BETWEEN / 2.0), &name, &state.fingers);
    let face = place.shrink(if touch.down { 1.5 } else { 0.0 });
    let writes = matches!(cell.key, Key::Character(_) | Key::Space);
    let on = state.keys.is_on(cell.key);
    // A key that writes stands out from the others; a color of its own is
    // given to both, a little lighter on those that write.
    let base = match (s.has_fill(), writes) {
        (true, true) => mix(s.fill(p.surface), p.text_strong, 0.08),
        (true, false) => s.fill(p.surface),
        (false, true) => widgets::control(),
        (false, false) => p.surface,
    };
    let (fill, ink) = match cell.key {
        _ if on => (p.accent, p.accent_ink),
        Key::Done => (mix(p.accent, p.accent_bright, touch.hover), p.accent_ink),
        _ => (mix(base, p.accent, 0.2 * touch.hover + if touch.down { 0.25 } else { 0.0 }), s.text(p.text_strong)),
    };
    widgets::face_rounded(ui, face, s.corner(4), fill, touch.hover);
    match cap {
        Cap::Text(text) => {
            let size = s.text_size(20.0) * if writes { 1.0 } else { 14.5 / 20.0 };
            line(ui, face.center(), Align2::CENTER_CENTER, &text, font::semibold(size), ink, face.width() - 4.0);
        }
        Cap::Icon(glyph) => widgets::icon(ui, face.center(), glyph, 22.0, ink),
    }
    // What the key writes with Shift, small in its corner.
    if let Key::Character(code) = cell.key {
        let keys = &state.keys;
        let plain = &keys.layout.glyph(code, false, false).text;
        let shifted = &keys.layout.glyph(code, true, false).text;
        let is_letter = plain.chars().next().is_some_and(char::is_alphabetic);
        if !is_letter && !keys.shift.is_on() && !keys.alt_gr.is_on() && !keys.function && !shifted.is_empty() {
            let at = face.right_top() + vec2(-6.0, 3.0);
            line(ui, at, Align2::RIGHT_TOP, shifted, font::regular(SMALL), p.text_dim, 20.0);
        }
    }
    if touch.pressed || repeats(ui, &name, cell.key, touch.down, touch.pressed) {
        act.push(Action::Key(cell.key));
    }
}

/// Whether a key that is held down types again now.
fn repeats(ui: &Ui, name: &str, key: Key, down: bool, pressed: bool) -> bool {
    if !key.repeats() {
        return false;
    }
    let id = Id::new((name, "next"));
    let now = ui.input(|i| i.time);
    if pressed {
        ui.data_mut(|d| d.insert_temp(id, now + REPEAT.0));
    }
    if !down {
        return false;
    }
    let next = ui.data(|d| d.get_temp::<f64>(id)).unwrap_or(f64::INFINITY);
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((next - now).clamp(0.01, 1.0)));
    if now < next || pressed {
        return false;
    }
    ui.data_mut(|d| d.insert_temp(id, now + REPEAT.1));
    true
}

fn text_line(ui: &Ui, typing: &Typing, rect: Rect) {
    let p = palette();
    let mut left = rect.left() + 8.0;
    if !typing.description.is_empty() {
        let width = if matches!(typing.purpose, Purpose::Text { .. }) { 250.0 } else { rect.width() - 16.0 };
        let place = line(ui, pos2(left, rect.center().y), Align2::LEFT_CENTER, &typing.description, font::semibold(14.5), p.text_dim, width);
        left = place.right() + 14.0;
    }
    if !matches!(typing.purpose, Purpose::Text { .. }) {
        return;
    }
    let field = Rect::from_min_max(pos2(left, rect.top()), rect.max);
    ui.painter().rect(field, metrics::corner(4), p.well, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
    let text: String = if typing.password {
        "•".repeat(typing.text.chars().count())
    } else {
        // A text of several lines is written in one here; the program shows
        // it as it is.
        typing.text.replace('\n', " ⏎ ")
    };
    let galley = ui.fonts(|f| f.layout_no_wrap(text, font::regular(17.0), p.text_strong));
    // The end is what one looks at while typing.
    let room = field.width() - 28.0;
    let x = field.left() + 12.0 - (galley.size().x - room).max(0.0);
    let end = x + galley.size().x;
    let inside = ui.painter().with_clip_rect(field.shrink2(vec2(8.0, 0.0)));
    inside.galley(pos2(x, field.center().y - galley.size().y / 2.0), galley, p.text_strong);
    inside.vline(end + 2.0, (field.center().y - 11.0)..=(field.center().y + 11.0), egui::Stroke::new(2.0, p.accent));
    if typing.most > 0 {
        let count = format!("{} of {}", typing.text.chars().count(), typing.most);
        let at = pos2(field.right() - 10.0, field.center().y);
        let galley = widgets::lay_out(ui, &count, font::regular(SMALL), p.text_dim, 100.0, 1);
        let back = Rect::from_min_max(pos2(at.x - galley.size().x - 8.0, field.top() + 4.0), pos2(field.right() - 3.0, field.bottom() - 4.0));
        ui.painter().rect_filled(back, 0.0, p.well);
        line(ui, at, Align2::RIGHT_CENTER, &count, font::regular(SMALL), p.text_dim, 100.0);
    }
}
