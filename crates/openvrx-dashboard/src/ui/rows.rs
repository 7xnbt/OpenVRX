//! Settings, one per row: a title, seldom a line of help, and what it is
//! changed with at the right end.  What few people change is under a
//! [fold](Rows::fold).

use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, Galley, Id, Rect, Ui};
use openvrx_brand::{icons, metrics};
use openvrx_brand::theme::{font, mix, palette, with_alpha};

use super::widgets::{self, Span, Weight};
use super::MARGIN;

/// Size of a row's title, and of what stands at its end.
pub const TITLE: f32 = 16.0;
/// Size of a line of help.
pub const HELP: f32 = 14.0;
/// Space between two groups, more than there is anywhere inside of one.
pub const GAP: f32 = 24.0;
/// The same in a narrow panel, which has less to give.
const NARROW_GAP: f32 = 18.0;
/// Height of a row with a title only.
const ROW: f32 = 56.0;
/// Width of what is at the right end of a row.
const CONTROL: f32 = 348.0;
/// Space between a row's ends and what is in it.
pub const PAD: f32 = 20.0;
/// How much further in the rows of a fold begin.
const INSET: f32 = 16.0;

/// What the user wants of one of a list whose order is theirs, see
/// [`Rows::arrange`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arranged {
    /// One place up.
    Up,
    /// One place down.
    Down,
    /// Show it, or hide it.
    Show(bool),
}

/// A group of rows on a common background.
pub struct Rows {
    /// Titles and sliders share the width, or are on top of each other.
    narrow: bool,
    /// How much further in the titles begin, inside of folds.
    inset: f32,
}

/// The place of a row, and of the control in it.
struct Slot {
    row: Rect,
    control: Rect,
}

/// Show a group of rows, with a title above it when it isn't empty.
pub fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui, &mut Rows)) {
    framed(ui, title, false, add);
}

/// The same for a narrow panel.
pub fn narrow_group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui, &mut Rows)) {
    framed(ui, title, true, add);
}

fn framed(ui: &mut Ui, title: &str, narrow: bool, add: impl FnOnce(&mut Ui, &mut Rows)) {
    let p = palette();
    ui.spacing_mut().item_spacing.y = 0.0;
    if !title.is_empty() {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 32.0));
        let at = pos2(rect.left() + 4.0, rect.center().y - 4.0);
        widgets::line(ui, at, Align2::LEFT_CENTER, title, font::semibold(TITLE), p.text, rect.width());
    }
    let background = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().min;
    add(ui, &mut Rows { narrow, inset: 0.0 });
    let rect = Rect::from_min_max(top, pos2(top.x + ui.available_width(), ui.cursor().min.y));
    if rect.height() > 1.0 {
        ui.painter().set(background, egui::Shape::rect_filled(rect, metrics::corner(6), p.surface));
    }
    ui.add_space(if narrow { NARROW_GAP } else { GAP });
}

/// Whether a fold is open, which is forgotten when the dashboard ends.
fn fold_id(name: &str) -> Id {
    Id::new(("fold", name))
}

/// Every fold is open unless the user closes it: for tests that look for
/// something in one.
#[cfg(test)]
pub fn unfold_all(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(fold_id(""), true));
}

fn starts_open(ui: &Ui) -> bool {
    cfg!(test) && ui.data(|d| d.get_temp::<bool>(fold_id(""))).unwrap_or(false)
}

impl Rows {
    /// The place of the next row.
    pub fn next(&mut self, ui: &mut Ui, height: f32) -> Rect {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
        rect
    }

    /// Write what a row is about, and return where it is and what is left for
    /// the control.  Help that is too long for one line gets a second one.
    fn describe(&mut self, ui: &mut Ui, title: &str, detail: &str, control: f32, tall: f32) -> Slot {
        let p = palette();
        let below = self.narrow && control > 60.0;
        let whole = ui.available_width() - 2.0 * PAD - self.inset;
        let width = if below { whole } else { whole - PAD - control };
        let help: Option<Arc<Galley>> = (!detail.is_empty()).then(|| widgets::lay_out(ui, detail, font::regular(HELP), p.text_dim, width, 2));
        let lines = help.as_ref().map_or(0, |help| help.rows.len()) as f32;
        let text = 22.0 + help.as_ref().map_or(0.0, |help| help.size().y);
        let least = if lines == 0.0 { ROW } else { ROW - 4.0 + 16.0 * lines };
        let height = if below { text + tall + 30.0 } else { least.max(tall + 16.0) };
        let row = self.next(ui, height);
        let x = row.left() + PAD + self.inset;
        let top = if below { row.top() + 12.0 } else { row.center().y - text / 2.0 };
        widgets::line(ui, pos2(x, top + 11.0), Align2::LEFT_CENTER, title, font::regular(TITLE), p.text_strong, width);
        if let Some(help) = help {
            ui.painter().galley(pos2(x, top + 22.0), help, p.text_dim);
        }
        let control = if below {
            Rect::from_min_size(pos2(x, row.bottom() - tall - 8.0), vec2(whole, tall))
        } else {
            Rect::from_center_size(pos2(row.right() - PAD - control / 2.0, row.center().y), vec2(control, tall))
        };
        Slot { row, control }
    }

    /// The same when only the control matters.
    fn slot(&mut self, ui: &mut Ui, title: &str, detail: &str, control: f32, tall: f32) -> Rect {
        self.describe(ui, title, detail, control, tall).control
    }

    /// A row that can be clicked anywhere, which `hover`, a shape under what
    /// is written in it, shows.
    fn touched(ui: &Ui, row: Rect, name: &str, enabled: bool, hover: egui::layers::ShapeIdx) -> widgets::Touch {
        let touch = widgets::touch(ui, row, name, enabled);
        if touch.hover > 0.0 {
            let shade = with_alpha(widgets::control(), 0.6 * touch.hover);
            ui.painter().set(hover, egui::Shape::rect_filled(row, metrics::corner(6), shade));
        }
        touch
    }

    /// Settings that few people need, under a row that shows and hides them.
    /// `now` is what somebody should know without opening it, such as what is
    /// chosen.  It is closed at first unless `needed`: something in it is as
    /// few people have it, or doesn't work.
    pub fn fold(&mut self, ui: &mut Ui, name: &str, title: &str, now: &str, needed: bool, add: impl FnOnce(&mut Ui, &mut Rows)) {
        let p = palette();
        let id = fold_id(name);
        let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(needed || starts_open(ui));
        let hover = ui.painter().add(egui::Shape::Noop);
        let row = self.next(ui, ROW);
        let touch = Self::touched(ui, row, &format!("fold:{name}"), true, hover);
        let ink = mix(p.text_dim, p.text_strong, touch.hover);
        let y = row.center().y;
        let glyph = if open { icons::CARET_UP } else { icons::CARET_DOWN };
        widgets::icon(ui, pos2(row.right() - PAD - 10.0, y), glyph, 20.0, ink);
        let left = row.left() + PAD + self.inset;
        let title = widgets::line(ui, pos2(left, y), Align2::LEFT_CENTER, title, font::regular(TITLE), p.text_strong, row.width() / 2.0);
        if !now.is_empty() && !open {
            let right = row.right() - PAD - 32.0;
            widgets::line(ui, pos2(right, y), Align2::RIGHT_CENTER, now, font::regular(TITLE), p.text_dim, right - title.right() - PAD);
        }
        if touch.clicked {
            ui.data_mut(|d| d.insert_temp(id, !open));
            ui.ctx().request_repaint();
        }
        if open {
            self.inset += INSET;
            add(ui, self);
            self.inset -= INSET;
        }
    }

    /// On or off.  The whole row can be clicked.  Returns the new value when
    /// the user changed it.
    pub fn toggle(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, on: bool) -> Option<bool> {
        let hover = ui.painter().add(egui::Shape::Noop);
        let slot = self.describe(ui, title, detail, 54.0, 30.0);
        let touch = Self::touched(ui, slot.row, name, true, hover);
        widgets::switch(ui, slot.control.center(), name, on, touch.hover);
        touch.clicked.then(|| {
            super::mark_switched(ui.ctx(), !on);
            !on
        })
    }

    /// One of a list whose items have names too long for [`Self::choice`]:
    /// a row with a round mark at its end, filled when it is the one.  The
    /// whole row can be clicked.  True when it was clicked while it wasn't
    /// the one.
    pub fn pick(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, on: bool) -> bool {
        let p = palette();
        let hover = ui.painter().add(egui::Shape::Noop);
        let slot = self.describe(ui, title, detail, 30.0, 30.0);
        let touch = Self::touched(ui, slot.row, name, !on, hover);
        let center = slot.control.center();
        let ring = if on { p.accent } else { mix(p.stroke_hi, p.text, 0.3 * touch.hover) };
        ui.painter().circle_stroke(center, 12.0, egui::Stroke::new(2.0, ring));
        if on {
            ui.painter().circle_filled(center, 6.5, p.accent);
        }
        touch.clicked && !on
    }

    /// One of a list whose order is the user's: buttons that move it up and
    /// down, as far as `can` says, and a switch unless it is always `shown`
    /// (`None`).
    pub fn arrange(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, shown: Option<bool>, can: [bool; 2]) -> Option<Arranged> {
        const BUTTON: f32 = 40.0;
        let place = self.slot(ui, title, detail, 2.0 * BUTTON + 6.0 + 18.0 + 54.0, BUTTON);
        let mut wanted = None;
        let button = |x: f32| Rect::from_min_size(pos2(place.left() + x, place.top()), vec2(BUTTON, BUTTON));
        if widgets::icon_button(ui, button(0.0), &format!("{name}-up"), icons::ARROW_UP, false, can[0]) {
            wanted = Some(Arranged::Up);
        }
        if widgets::icon_button(ui, button(BUTTON + 6.0), &format!("{name}-down"), icons::ARROW_DOWN, false, can[1]) {
            wanted = Some(Arranged::Down);
        }
        if let Some(on) = shown {
            let area = Rect::from_min_max(pos2(place.right() - 54.0, place.top()), place.max);
            let touch = widgets::touch(ui, area, name, true);
            widgets::switch(ui, area.center(), name, on, touch.hover);
            if touch.clicked {
                super::mark_switched(ui.ctx(), !on);
                wanted = Some(Arranged::Show(!on));
            }
        }
        wanted
    }

    /// A number.  Returns the new one when the user changed it.
    #[allow(clippy::too_many_arguments)]
    pub fn slider(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, value: f32, span: Span, text: &str) -> Option<f32> {
        let place = self.slot(ui, title, detail, CONTROL, 40.0);
        let readout = 76.0;
        let track = Rect::from_min_max(place.min, pos2(place.right() - readout, place.bottom()));
        let changed = widgets::slider(ui, track, name, value, span, true);
        let at = pos2(place.right(), place.center().y);
        widgets::line(ui, at, Align2::RIGHT_CENTER, text, font::semibold(TITLE), palette().text_strong, readout - 4.0);
        changed
    }

    /// One of a few.  Returns the one that was clicked.
    pub fn choice(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, options: &[&str], selected: Option<usize>) -> Option<usize> {
        let place = self.slot(ui, title, detail, CONTROL, 42.0);
        widgets::segments(ui, place, name, options, selected)
    }

    /// One of a few short values, each with a circle.  Returns the one that
    /// was clicked, also when it is the selected one.
    pub fn circles(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, options: &[&str], selected: Option<usize>) -> Option<usize> {
        let place = self.slot(ui, title, detail, widgets::CIRCLE * options.len() as f32, 42.0);
        widgets::circles(ui, place, name, options, selected)
    }

    /// Something that is done when the button at its end is clicked.
    #[allow(clippy::too_many_arguments)]
    pub fn button(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, weight: Weight, label: &str, enabled: bool) -> bool {
        let width = widgets::button_width(ui, false, label);
        let place = self.slot(ui, title, detail, width, 40.0);
        widgets::button(ui, place, name, weight, "", label, enabled)
    }

    /// Something to read, in as many lines as it needs, under a title unless
    /// that is empty.  Below it is how far something has got, if it says so.
    pub fn read(&mut self, ui: &mut Ui, title: &str, text: &str, part: Option<f32>) {
        let p = palette();
        let width = ui.available_width() - 2.0 * PAD - self.inset;
        let text = widgets::lay_out(ui, text, font::regular(HELP), p.text_dim, width, 6);
        let above = if title.is_empty() { 0.0 } else { 24.0 };
        let below = if part.is_some() { 20.0 } else { 0.0 };
        let rect = self.next(ui, 24.0 + above + text.size().y + below);
        let left = rect.left() + PAD + self.inset;
        if !title.is_empty() {
            widgets::line(ui, pos2(left, rect.top() + 22.0), Align2::LEFT_CENTER, title, font::regular(TITLE), p.text_strong, width);
        }
        ui.painter().galley(pos2(left, rect.top() + 12.0 + above), text, p.text_dim);
        if let Some(part) = part {
            let bar = Rect::from_min_size(pos2(left, rect.bottom() - 20.0), vec2(width, 8.0));
            openvrx_brand::widgets::paint_meter(ui.painter(), bar, part, p.accent);
        }
    }

    /// Something that has to be done, and whether it is.
    pub fn task(&mut self, ui: &mut Ui, text: &str, done: bool) {
        let p = palette();
        let rect = self.next(ui, 44.0);
        let (icon, color, ink) = if done { (icons::CHECK_CIRCLE, p.ok, p.text_dim) } else { (icons::CIRCLE_DASHED, p.text_dim, p.text_strong) };
        let left = rect.left() + PAD + self.inset;
        widgets::icon(ui, pos2(left + 11.0, rect.center().y), icon, 22.0, color);
        widgets::line(ui, pos2(left + 34.0, rect.center().y), Align2::LEFT_CENTER, text, font::regular(TITLE), ink, rect.width() - 2.0 * PAD - 34.0);
    }

    /// Something to know.
    pub fn value(&mut self, ui: &mut Ui, title: &str, value: &str) {
        let place = self.slot(ui, title, "", CONTROL, 30.0);
        let at = if self.narrow { place.left_center() } else { place.right_center() };
        let align = if self.narrow { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER };
        widgets::line(ui, at, align, value, font::regular(TITLE), palette().text_dim, place.width());
    }

    /// A few colours to pick one of.
    pub fn colors(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, colors: &[Color32], selected: Option<usize>) -> Option<usize> {
        let size = 34.0;
        let width = colors.len() as f32 * (size + 10.0) - 10.0;
        let place = self.slot(ui, title, detail, width, size);
        let p = palette();
        let mut clicked = None;
        for (index, color) in colors.iter().enumerate() {
            let center = pos2(place.left() + size / 2.0 + index as f32 * (size + 10.0), place.center().y);
            let touch = widgets::touch(ui, Rect::from_center_size(center, vec2(size + 8.0, size + 8.0)), &format!("{name}:{index}"), true);
            let on = selected == Some(index);
            let ring = if on { p.text_strong } else { with_alpha(p.stroke_hi, 0.6 + 0.4 * touch.hover) };
            ui.painter().circle(center, size / 2.0 - 4.0 + touch.hover, *color, egui::Stroke::new(1.0, mix(*color, p.text, 0.3)));
            ui.painter().circle_stroke(center, size / 2.0, egui::Stroke::new(if on { 3.0 } else { 1.0 }, ring));
            if touch.clicked && !on {
                clicked = Some(index);
            }
        }
        clicked
    }
}

/// A page that can be scrolled.  The scroll bar is in the margin to the right
/// of `rect`.
pub fn scrolled(ui: &mut Ui, rect: Rect, salt: impl std::hash::Hash, add: impl FnOnce(&mut Ui)) {
    let with_bar = Rect::from_min_max(rect.min, pos2(rect.right() + MARGIN - 6.0, rect.bottom()));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(with_bar).id_salt(Id::new(salt)));
    ui.set_clip_rect(with_bar.intersect(ui.clip_rect()));
    egui::ScrollArea::vertical().auto_shrink(false).show(&mut ui, |ui| {
        ui.set_max_width(rect.width());
        add(ui);
        ui.add_space(6.0);
    });
}
