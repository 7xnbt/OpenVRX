//! Controls the user sets something with: settings lines, sliders, switches
//! and segmented controls.  Their sizes follow SteamVR's settings pages.
//! Use them through [`crate::widgets`].

use std::hash::Hash;
use std::ops::RangeInclusive;

use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, Layout, Margin, Modifiers, Painter, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, Widget, WidgetInfo, WidgetType,
};

use crate::elements::{Element, Weight};
use crate::metrics;
use crate::motion;
use crate::styled::{self, Styled};
use crate::theme::{font, mix, palette};
use crate::widgets::spot;

/// Width of the column the controls of a settings page stand in.
pub const CONTROL_COLUMN: f32 = 220.0;

/// Narrowest column a setting's title may be wrapped in beside its control.
const MIN_TITLE: f32 = 130.0;

/// Whether a widget should take all the width there is: it stands in a
/// column of controls.
pub(crate) fn fills_column(ui: &Ui) -> bool {
    ui.layout().horizontal_justify()
}

/// The ring around the control the keyboard is on.
pub(crate) fn paint_focus(painter: &Painter, rect: Rect, radius: u8) {
    let s = styled::of(Element::Focus);
    let ring = if radius == 0 { 0 } else { radius.saturating_add(2) };
    let stroke = Stroke::new(s.border_width(1.5), s.accent(palette().accent));
    painter.rect_stroke(rect.expand(1.0 + stroke.width), CornerRadius::same(ring), stroke, StrokeKind::Outside);
}

/// The height of a settings line with one line of explanation, or none.
const ROW_HEIGHT: f32 = 40.0;
/// The height of most controls, for a line that wasn't measured yet.
const CONTROL_HEIGHT: f32 = 32.0;

/// A settings line: the title with a short explanation under it, and the
/// control at the right end, centered on both.
///
/// The control stands in a column of [`CONTROL_COLUMN`] width that buttons,
/// switches, segmented controls and sliders fill.  One that is wider by
/// nature keeps its width, which is remembered from the last time it was
/// drawn; where that leaves no room for the title, it moves under it.
pub fn setting_row<R>(ui: &mut Ui, title: &str, description: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    setting_row_hint(ui, title, description, "", control)
}

/// The same with details that only some people need: a sign beside the title
/// shows them while the pointer is on the title.
pub fn setting_row_hint<R>(ui: &mut Ui, title: &str, description: &str, hint: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette();
    let (row, detail) = (styled::of(Element::SettingRow), styled::of(Element::SettingDetail));
    let row_w = ui.available_width();
    // Remembered per text size, which changes every width.
    let id = ui.id().with(("setting-row", title, font::scale().to_bits()));
    let last: Option<Vec2> = ui.data(|d| d.get_temp(id));
    let control_w = last.map_or(0.0, |size| size.x).max(font::grown(CONTROL_COLUMN)).min(row_w);
    let room = row_w - control_w - 16.0;
    let title_font = font::regular(row.text_size(14.0));
    let detail_font = font::regular(detail.text_size(12.5));
    let ctx = ui.ctx().clone();
    let lines = |text: &str, font: &FontId, width: f32| ctx.fonts(|f| f.layout(text.to_owned(), font.clone(), Color32::PLACEHOLDER, width));
    let layout = |text: &str, font: &FontId, width: f32| lines(text, font, width).size();
    let sign = if hint.is_empty() { 0.0 } else { font::grown(20.0) };
    let description = if detail.shown() { description } else { "" };
    // In little room only what is short: an explanation of many short lines is
    // easier to read above the control.
    let short = || {
        let below = if description.is_empty() { 0 } else { lines(description, &detail_font, room.max(1.0)).rows.len() };
        layout(title, &title_font, f32::INFINITY).x + sign <= room && below <= 2
    };
    let beside = room >= font::grown(MIN_TITLE) || short();

    // The title with what explains it, `width` wide.
    let words = |ui: &mut Ui, width: f32| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.set_width(width);
        let text = RichText::new(title).font(title_font.clone()).color(row.text(p.text_strong));
        let label = ui
            .scope(|ui| {
                ui.set_max_width((width - sign).max(1.0));
                ui.add(egui::Label::new(text).wrap())
            })
            .inner;
        if !hint.is_empty() {
            // Behind the last word.
            let end = lines(title, &title_font, (width - sign).max(1.0)).rows.last().map_or(0.0, |line| line.rect.right());
            let area = Rect::from_min_max(label.rect.min, pos2(label.rect.right().max(label.rect.left() + end + sign), label.rect.bottom()));
            let pointed = ui.interact(area, id.with("hint"), Sense::hover()).on_hover_text(hint);
            let color = if pointed.hovered() { p.text } else { p.text_faint };
            let center = pos2(label.rect.left() + end + sign * 0.5 + 2.0, area.bottom() - title_font.size * 0.62);
            ui.painter().text(center, Align2::CENTER_CENTER, crate::icons::INFO, font::icon(font::grown(13.0)), color);
        }
        if !description.is_empty() {
            let text = RichText::new(description).font(detail_font.clone()).color(detail.text(p.text_dim));
            ui.add(egui::Label::new(text).wrap());
        }
    };

    let mut out = None;
    let mut used = Vec2::ZERO;
    let mut expected = Vec2::ZERO;
    let marked = spot::before_row(ui, title);
    let drawn = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = row.spacing(4.0);
        ui.add_space(row.spacing(4.0));
        if !beside {
            ui.scope(|ui| words(ui, row_w));
            // The control belongs to these words, but isn't a line of them.
            ui.add_space(row.spacing(4.0));
        }
        let top = ui.cursor().min;
        // The control is laid out first, where it was as high the last time.
        expected = last.unwrap_or(vec2(control_w, metrics::height(CONTROL_HEIGHT)));
        let words_h = if beside {
            let below = if description.is_empty() { 0.0 } else { 2.0 + layout(description, &detail_font, room.max(1.0)).y };
            layout(title, &title_font, (room - sign).max(1.0)).y + below
        } else {
            0.0
        };
        let least = if beside { words_h.max(metrics::height(ROW_HEIGHT)) } else { 0.0 };
        let shift = ((least - expected.y) * 0.5).max(0.0).round();
        let column = Rect::from_min_size(pos2(top.x + row_w - control_w, top.y + shift), vec2(control_w, f32::INFINITY));
        let mut child = ui.new_child(UiBuilder::new().max_rect(column).layout(Layout::top_down_justified(Align::Max)));
        child.spacing_mut().slider_width = control_w;
        out = Some(control(&mut child));
        used = child.min_rect().size();
        let line = Rect::from_min_size(top, vec2(row_w, (used.y + shift).max(least)));
        ui.allocate_rect(line, Sense::hover());
        if beside {
            let start = pos2(top.x, top.y + ((line.height() - words_h) * 0.5).round());
            let area = Rect::from_min_size(start, vec2(room.max(1.0), words_h));
            ui.scope_builder(UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)), |ui| words(ui, room.max(1.0)));
        }
        ui.add_space(row.spacing(4.0));
    });
    spot::mark(ui, marked, drawn.response.rect);
    if last != Some(used) {
        ui.data_mut(|d| d.insert_temp(id, used));
        // Lay this frame out again where the measured size moves anything.
        if used.x > control_w + 0.5 || last.is_some_and(|size| (size.x - used.x).abs() > 0.5) || (expected.y - used.y).abs() > 0.5 {
            ui.ctx().request_discard("setting row measured");
        }
    }
    out.expect("control closure ran")
}

/// Several small controls on the line of a [`setting_row`], from its right
/// end.  The row has no height of its own to center them in, so they get one.
pub fn control_line<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = vec2(ui.available_width(), metrics::height(30.0));
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add).inner
}

// ---------------------------------------------------------------------------
// Slider

/// A slider with its value inside the handle, as in SteamVR's settings.
///
/// Dragging the handle or pressing the track sets the value; clicking the
/// handle lets it be typed in, and the arrow keys move it by a step.
///
/// Only the user's own edits are clamped to the range and rounded.  A stored
/// value with more decimals than the slider shows (5.5556 ms shown as
/// "5.6 ms") stays as it is, so a settings page doesn't save an edit nobody
/// made just by being opened.
pub fn slider<Num: egui::emath::Numeric>(value: &mut Num, range: RangeInclusive<Num>) -> Slider<'_> {
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    let decimals = if Num::INTEGRAL { 0 } else { (2.0 - (hi - lo).abs().max(1e-6).log10()).ceil().clamp(0.0, 4.0) as usize };
    Slider {
        get_set: Box::new(move |new| {
            if let Some(v) = new {
                *value = Num::from_f64(v);
            }
            value.to_f64()
        }),
        range: lo..=hi,
        suffix: String::new(),
        decimals,
        step: None,
        logarithmic: false,
        percent: false,
        show_value: true,
        fill: false,
    }
}

/// See [`slider`].
#[must_use = "add it with `ui.add`"]
pub struct Slider<'a> {
    /// Stores the value when there is one, and returns the current one.
    get_set: Box<dyn FnMut(Option<f64>) -> f64 + 'a>,
    range: RangeInclusive<f64>,
    suffix: String,
    decimals: usize,
    step: Option<f64>,
    logarithmic: bool,
    percent: bool,
    show_value: bool,
    fill: bool,
}

impl Slider<'_> {
    /// Text after the value, such as its unit.
    pub fn suffix(mut self, suffix: &str) -> Self {
        self.suffix = suffix.to_owned();
        self
    }

    /// Show this many decimals.
    pub fn decimals(mut self, n: usize) -> Self {
        self.decimals = n;
        self
    }

    /// Move in steps of this size.
    pub fn step_by(mut self, step: f64) -> Self {
        self.step = Some(step);
        self
    }

    /// Logarithmic scale, for ranges over several orders of magnitude.
    pub fn logarithmic(mut self) -> Self {
        self.logarithmic = true;
        self
    }

    /// Show a fraction as a percentage: 0.4 as "40%".
    pub fn percent(mut self) -> Self {
        self.percent = true;
        self.decimals = 0;
        self.suffix = "%".to_owned();
        self
    }

    /// A small handle without the value.
    pub fn without_value(mut self) -> Self {
        self.show_value = false;
        self
    }

    /// Use all the width there is instead of `spacing.slider_width`.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    fn value(&mut self) -> f64 {
        (self.get_set)(None)
    }

    /// The value as shown, without its unit.
    fn number(&self, v: f64) -> String {
        let shown = if self.percent { v * 100.0 } else { v };
        let text = format!("{shown:.*}", self.decimals);
        // Rounding can leave a minus sign on nothing.
        let is_zero = text.bytes().all(|b| matches!(b, b'-' | b'0' | b'.'));
        if is_zero {
            text.trim_start_matches('-').to_owned()
        } else {
            text
        }
    }

    fn text(&self, v: f64) -> String {
        format!("{}{}", self.number(v), self.suffix)
    }

    /// Read a typed value back: with or without its unit, with a decimal
    /// point or a comma.
    fn parse(&self, text: &str) -> Option<f64> {
        let text = text.trim();
        let text = text.strip_suffix(self.suffix.trim()).unwrap_or(text).trim().replace(',', ".");
        let v: f64 = text.parse().ok()?;
        v.is_finite().then_some(if self.percent { v / 100.0 } else { v })
    }

    /// Whether the scale is logarithmic, which takes a range above zero.
    fn log(&self) -> bool {
        self.logarithmic && *self.range.start() > 0.0
    }

    /// Where a value is on the track, 0 to 1.
    fn position(&self, v: f64) -> f64 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let t = if self.log() { (v.max(lo) / lo).ln() / (hi / lo).ln() } else { (v - lo) / (hi - lo) };
        if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The value at a place on the track.
    fn at(&self, t: f64) -> f64 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        if self.log() {
            lo * (hi / lo).powf(t)
        } else {
            lo + (hi - lo) * t
        }
    }

    /// Smallest change an edit makes: the step, or the last decimal shown.
    fn grain(&self) -> f64 {
        let shown = 10f64.powi(-(self.decimals as i32)) * if self.percent { 0.01 } else { 1.0 };
        self.step.unwrap_or(shown).max(1e-9)
    }

    /// Store an edit, kept in range and, with `snap`, on a step.  Returns
    /// whether that changed the value.
    fn set(&mut self, v: f64, snap: bool) -> bool {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let v = if snap { ((v - lo) / self.grain()).round() * self.grain() + lo } else { v };
        let before = self.value();
        let v = v.clamp(lo.min(hi), hi.max(lo));
        if self.text(v) == self.text(before) && (v - before).abs() < self.grain() {
            // Shown the same, so not an edit.
            return false;
        }
        (self.get_set)(Some(v)) != before
    }

    /// One press of an arrow key.
    fn nudged(&self, v: f64, presses: f64) -> f64 {
        let span = (self.range.end() - self.range.start()).abs();
        if self.step.is_some() || span / self.grain() <= 100.0 {
            v + presses * self.grain()
        } else {
            self.at((self.position(v) + presses * 0.01).clamp(0.0, 1.0))
        }
    }
}

/// Height of a slider's handle.
fn handle_height(s: &Styled, show_value: bool) -> f32 {
    s.height(if show_value { 38.0 } else { 22.0 })
}

/// How the pointer holds a slider.
#[derive(Clone, Copy, Default)]
struct Grab {
    /// Distance from the middle of the handle.
    offset: f32,
    on_handle: bool,
}

impl Widget for Slider<'_> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let p = palette();
        let s = styled::of(Element::Slider);
        let value_font = font::semibold(s.text_size(11.5));
        let handle_h = handle_height(&s, self.show_value);
        // Wide enough for the longest value, so that it keeps its size.
        let widest = if self.show_value {
            let values = [*self.range.start(), *self.range.end(), self.value()];
            values
                .map(|v| ui.fonts(|f| f.layout_no_wrap(self.text(v), value_font.clone(), Color32::PLACEHOLDER).size().x))
                .into_iter()
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        let handle_w = (widest + 12.0).max(handle_h).round();
        let available = ui.available_width();
        let width = if self.fill || fills_column(ui) { available } else { ui.spacing().slider_width.min(available) }.max(handle_w + 24.0);
        let (id, rect) = ui.allocate_space(vec2(width, handle_h + 3.0));
        let span = rect.left() + handle_w * 0.5..=rect.right() - handle_w * 0.5;
        let handle_of = |slider: &mut Self| {
            let v = slider.value();
            Rect::from_center_size(pos2(egui::lerp(span.clone(), slider.position(v) as f32), rect.center().y), vec2(handle_w, handle_h))
        };
        let enabled = ui.is_enabled();
        let edit_id = id.with("edit");

        if let Some(text) = ui.data(|d| d.get_temp::<String>(edit_id)) {
            let handle = handle_of(&mut self);
            paint_track(&s, ui.painter(), rect, &span, handle.center().x, enabled);
            return self.type_in(ui, id, edit_id, text, handle.expand2(vec2(5.0, -3.0)));
        }

        let mut resp = ui.interact(rect, id, Sense::click_and_drag());
        let grab_id = id.with("grab");
        if resp.is_pointer_button_down_on() {
            if let Some(pointer) = resp.interact_pointer_pos() {
                // Holding the handle keeps it where it was taken; pressing
                // the track brings it there.
                let handle = handle_of(&mut self);
                let grab = ui.data_mut(|d| {
                    *d.get_temp_mut_or_insert_with(grab_id, || {
                        let on_handle = handle.contains(pointer);
                        Grab { offset: if on_handle { pointer.x - handle.center().x } else { 0.0 }, on_handle }
                    })
                });
                if !grab.on_handle || resp.dragged() {
                    let t = egui::remap_clamp(pointer.x - grab.offset, span.clone(), 0.0..=1.0);
                    if self.set(self.at(f64::from(t)), true) {
                        resp.mark_changed();
                    }
                }
            }
        } else {
            let on_handle = ui.data_mut(|d| d.remove_temp::<Grab>(grab_id)).is_some_and(|g| g.on_handle);
            let enter = resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if self.show_value && enabled && (resp.clicked() && on_handle || enter) {
                let v = self.value();
                let text = self.number(v);
                start_typing(ui, id, &text);
                ui.data_mut(|d| d.insert_temp(edit_id, text));
            }
        }
        if resp.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
            let presses = ui.input(|i| i.num_presses(Key::ArrowRight) as f64 - i.num_presses(Key::ArrowLeft) as f64);
            if presses != 0.0 {
                let v = self.value();
                if self.set(self.nudged(v, presses), true) {
                    resp.mark_changed();
                }
            }
        }
        let shown = self.value();
        let label = self.text(shown);
        resp.widget_info(|| WidgetInfo::slider(enabled, shown, label.clone()));
        if ui.is_rect_visible(rect) {
            let hover = s.animate_bool(ui.ctx(), id.with("hover"), resp.hovered() || resp.dragged(), motion::FAST);
            let handle = handle_of(&mut self);
            let painter = ui.painter();
            paint_track(&s, painter, rect, &span, handle.center().x, enabled);
            let accent = s.accent(p.accent);
            let (bright, deep) = if s.has_accent() { (mix(accent, p.text_strong, 0.12), mix(accent, p.text_strong, 0.24)) } else { (p.accent_bright, p.accent_deep) };
            let face = if !enabled {
                mix(accent, p.surface, 0.55)
            } else if resp.is_pointer_button_down_on() {
                deep
            } else {
                mix(accent, bright, hover)
            };
            let radius = s.pill(handle_h);
            painter.rect_filled(handle, radius, face);
            if self.show_value {
                painter.text(handle.center(), Align2::CENTER_CENTER, label, value_font, s.text(p.accent_ink));
            }
            if resp.has_focus() {
                paint_focus(painter, handle, radius.nw);
            }
        }
        if enabled {
            resp.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            resp
        }
    }
}

impl Slider<'_> {
    /// The handle while its value is typed in.  It has the slider's own id,
    /// so losing the focus here is the slider losing it.
    fn type_in(mut self, ui: &mut Ui, id: Id, edit_id: Id, mut text: String, rect: Rect) -> Response {
        let cancel = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let field = egui::TextEdit::singleline(&mut text)
            .id(id)
            .font(font::semibold(styled::of(Element::Slider).text_size(11.5)))
            .horizontal_align(Align::Center)
            .vertical_align(Align::Center)
            .margin(Margin::symmetric(2, 0))
            .desired_width(rect.width() - 4.0)
            .min_size(rect.size());
        let mut resp = ui.put(rect, field);
        if resp.lost_focus() || cancel {
            ui.data_mut(|d| d.remove_temp::<String>(edit_id));
            if cancel {
                ui.memory_mut(|m| m.surrender_focus(id));
            } else if self.parse(&text).is_some_and(|v| self.set(v, false)) {
                resp.mark_changed();
            }
        } else {
            ui.data_mut(|d| d.insert_temp(edit_id, text));
        }
        resp
    }
}

/// Put the keyboard into the field `id` is about to become, with its text
/// selected so that typing replaces it.
fn start_typing(ui: &Ui, id: Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
    state.store(ui.ctx(), id);
    ui.memory_mut(|m| m.request_focus(id));
    ui.ctx().request_repaint();
}

/// The groove of a slider, filled up to its handle.
fn paint_track(s: &Styled, painter: &Painter, rect: Rect, span: &RangeInclusive<f32>, handle_x: f32, enabled: bool) {
    let p = palette();
    let half = s.size(3.0);
    let (top, bottom) = (rect.center().y - half, rect.center().y + half);
    let groove = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), bottom));
    let round = s.pill(groove.height());
    painter.rect_filled(groove, round, s.fill(p.surface_top));
    painter.rect_stroke(groove, round, Stroke::new(1.0, s.border(p.stroke)), StrokeKind::Inside);
    let accent = s.accent(p.accent);
    let fill = if enabled { accent } else { mix(accent, p.surface, 0.55) };
    painter.rect_filled(groove.with_max_x(handle_x.max(*span.start())), round, fill);
}

// ---------------------------------------------------------------------------
// Switches and choices

/// An "Off | On" switch.  In a column of controls it fills the column.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (mut resp, chosen) = segments(ui, Element::Switch, None, &["Off", "On"], Some(usize::from(*on)));
    if let Some(i) = chosen {
        *on = i == 1;
        resp.mark_changed();
    }
    let (enabled, value) = (ui.is_enabled(), *on);
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, value, ""));
    resp
}

/// A segmented control with a sliding selection.  In a column of controls it
/// fills the column.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, id_salt: impl Hash, value: &mut T, options: &[(T, &str)]) -> Response {
    let id = ui.make_persistent_id(id_salt);
    let labels: Vec<&str> = options.iter().map(|(_, label)| *label).collect();
    let (mut resp, chosen) = segments(ui, Element::Segmented, Some(id), &labels, options.iter().position(|(v, _)| v == value));
    if let Some(i) = chosen {
        *value = options[i].0;
        resp.mark_changed();
    }
    resp
}

/// Draw a segmented control.  Also returns the part the user picked, unless
/// it is the selected one.
fn segments(ui: &mut Ui, element: Element, id: Option<Id>, labels: &[&str], selected: Option<usize>) -> (Response, Option<usize>) {
    let p = palette();
    let s = styled::of(element);
    let size = s.text_size(13.0);
    let (h, inset) = (s.height(32.0), 3.0);
    let n = labels.len().max(1) as f32;
    // Measured in the heavier face of the selected one, so that choosing
    // another doesn't move anything.
    let mut widths: Vec<f32> = labels
        .iter()
        .map(|label| ui.fonts(|f| f.layout_no_wrap((*label).to_owned(), s.font(Weight::Semibold, 13.0), Color32::PLACEHOLDER).size().x))
        .collect();
    // The labels move together a little before the control leaves its column.
    let spare = (ui.available_width() - inset * 2.0 - widths.iter().sum::<f32>()) / n;
    let around = if fills_column(ui) { spare.clamp(11.0, 24.0) } else { 24.0 };
    widths.iter_mut().for_each(|width| *width += around);
    let natural = widths.iter().sum::<f32>() + inset * 2.0;
    let total = if fills_column(ui) { ui.available_width().max(natural) } else { natural };
    let (rect, resp) = ui.allocate_exact_size(vec2(total, h), Sense::hover());
    let id = id.unwrap_or(resp.id);

    // Equal parts where every label fits in one, else the rest of the width
    // is shared out.
    let equal = (total - inset * 2.0) / n;
    let even = fills_column(ui) && widths.iter().all(|w| *w <= equal + 0.5);
    let mut right = rect.left() + inset;
    let parts: Vec<Rect> = widths
        .iter()
        .map(|w| {
            let left = right;
            right += if even { equal } else { w + (total - natural) / n };
            Rect::from_min_max(pos2(left, rect.top() + inset), pos2(right, rect.bottom() - inset))
        })
        .collect();
    let (mut hovered, mut focused, mut chosen) = (None, None, None);
    for (i, part) in parts.iter().enumerate() {
        let r = ui.interact(*part, id.with(i), Sense::click());
        if r.hovered() && ui.is_enabled() {
            hovered = Some(i);
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if r.has_focus() {
            focused = Some(i);
        }
        if r.clicked() && selected != Some(i) {
            chosen = Some(i);
        }
    }
    let selected = chosen.or(selected);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let outer = s.corner(10);
        // The selection sits inside the frame with the same distance all round.
        let inner = egui::CornerRadius::same(outer.nw.saturating_sub(2));
        let width = s.border_width(1.0);
        painter.rect_filled(rect, outer, s.fill(p.well));
        if width > 0.0 {
            painter.rect_stroke(rect, outer, Stroke::new(width, s.border(p.stroke)), StrokeKind::Inside);
        }
        if let Some(target) = selected.and_then(|i| parts.get(i)) {
            let l = s.animate_value(ui.ctx(), id.with("l"), target.left() - rect.left(), motion::NORMAL);
            let r = s.animate_value(ui.ctx(), id.with("r"), target.right() - rect.left(), motion::NORMAL);
            let hl = Rect::from_min_max(pos2(rect.left() + l, target.top()), pos2(rect.left() + r, target.bottom()));
            painter.rect_filled(hl, inner, s.accent(p.surface_top));
            if width > 0.0 {
                painter.rect_stroke(hl, inner, Stroke::new(width, p.stroke_hi), StrokeKind::Inside);
            }
        }
        // On a chosen mark color the selected text takes what reads on it.
        let on_mark = if s.has_accent() { readable_on(s.accent(p.surface_top), p.text_strong, p.accent_ink) } else { p.text_strong };
        for (i, (label, part)) in labels.iter().zip(&parts).enumerate() {
            let (color, face) = if selected == Some(i) {
                (s.text(on_mark), s.font(Weight::Semibold, 13.0))
            } else if hovered == Some(i) {
                (s.text(p.text), font::regular(size))
            } else {
                (s.text(p.text_dim), font::regular(size))
            };
            painter.text(part.center(), Align2::CENTER_CENTER, *label, face, color);
        }
        if let Some(part) = focused.and_then(|i| parts.get(i)) {
            let focus = styled::of(Element::Focus);
            painter.rect_stroke(*part, inner, Stroke::new(focus.border_width(1.5), focus.accent(p.accent)), StrokeKind::Inside);
        }
    }
    (resp, chosen)
}

/// Whichever of two text colors reads better on `background`.
pub(crate) fn readable_on(background: Color32, first: Color32, second: Color32) -> Color32 {
    use crate::color::contrast_ratio;
    use crate::theme::rgb;
    if contrast_ratio(rgb(first), rgb(background)) >= contrast_ratio(rgb(second), rgb(background)) {
        first
    } else {
        second
    }
}

#[cfg(test)]
mod tests;
