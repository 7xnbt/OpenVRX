//! Settings, one per row.

use egui::{pos2, vec2, Align2, Color32, Id, Rect, Ui};
use openvrx_brand::{icons, metrics};
use openvrx_brand::theme::{font, mix, palette, with_alpha};

use super::widgets::{self, Span, Weight, BODY, SMALL};
use super::MARGIN;

/// Width of what is at the right end of a row.
const CONTROL: f32 = 346.0;
/// Space between a row's ends and what is in it.
const PAD: f32 = 18.0;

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
    count: usize,
    /// Titles and sliders share the width, or are on top of each other.
    narrow: bool,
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
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 30.0));
        widgets::line(
            ui,
            pos2(rect.left() + 4.0, rect.center().y - 2.0),
            Align2::LEFT_CENTER,
            title,
            font::semibold(SMALL),
            p.text_dim,
            rect.width(),
        );
    }
    let background = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().min;
    add(ui, &mut Rows { count: 0, narrow });
    let rect = Rect::from_min_max(top, pos2(top.x + ui.available_width(), ui.cursor().min.y));
    if rect.height() > 1.0 {
        ui.painter().set(background, egui::Shape::rect_filled(rect, metrics::corner(6), p.surface));
    }
    ui.add_space(18.0);
}

impl Rows {
    /// The place of the next row.
    pub fn next(&mut self, ui: &mut Ui, height: f32) -> Rect {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
        if self.count > 0 {
            let line = egui::Stroke::new(1.0, palette().stroke);
            ui.painter().hline(rect.left() + PAD..=rect.right() - PAD, rect.top(), line);
        }
        self.count += 1;
        rect
    }

    /// Write what a row is about, and return what is left for the control.
    fn describe(&mut self, ui: &mut Ui, title: &str, detail: &str, control: f32, tall: f32) -> Rect {
        let p = palette();
        let below = self.narrow && control > 60.0;
        let text_height = if detail.is_empty() { 22.0 } else { 40.0 };
        let height = if below { text_height + tall + 30.0 } else { (text_height + 24.0).max(tall + 14.0).max(54.0) };
        let rect = self.next(ui, height);
        let width = if below { rect.width() - 2.0 * PAD } else { rect.width() - 3.0 * PAD - control };
        let middle = if below { rect.top() + 12.0 + text_height / 2.0 } else { rect.center().y };
        let x = rect.left() + PAD;
        if detail.is_empty() {
            widgets::line(ui, pos2(x, middle), Align2::LEFT_CENTER, title, font::regular(BODY), p.text_strong, width);
        } else {
            widgets::line(ui, pos2(x, middle - 10.0), Align2::LEFT_CENTER, title, font::regular(BODY), p.text_strong, width);
            widgets::line(ui, pos2(x, middle + 11.0), Align2::LEFT_CENTER, detail, font::regular(SMALL), p.text_dim, width);
        }
        if below {
            Rect::from_min_size(pos2(x, rect.bottom() - tall - 8.0), vec2(rect.width() - 2.0 * PAD, tall))
        } else {
            Rect::from_center_size(pos2(rect.right() - PAD - control / 2.0, rect.center().y), vec2(control, tall))
        }
    }

    /// On or off.  The whole row can be clicked.  Returns the new value when
    /// the user changed it.
    pub fn toggle(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, on: bool) -> Option<bool> {
        let corner = metrics::corner(6);
        let hover = ui.painter().add(egui::Shape::Noop);
        let place = self.describe(ui, title, detail, 54.0, 30.0);
        let row = Rect::from_min_max(pos2(ui.min_rect().left(), ui.cursor().min.y - 1.0), ui.cursor().min);
        let height = if detail.is_empty() { 54.0 } else { 64.0 };
        let row = Rect::from_min_max(pos2(row.left(), row.bottom() - height), pos2(place.right() + PAD, row.bottom()));
        let touch = widgets::touch(ui, row, name, true);
        if touch.hover > 0.0 {
            let shade = with_alpha(widgets::control(), 0.6 * touch.hover);
            ui.painter().set(hover, egui::Shape::rect_filled(row, corner, shade));
        }
        widgets::switch(ui, place.center(), name, on, touch.hover);
        touch.clicked.then_some(!on)
    }

    /// One of a list whose items have names too long for [`Self::choice`]:
    /// a row with a round mark at its end, filled when it is the one.  The
    /// whole row can be clicked.  True when it was clicked while it wasn't
    /// the one.
    pub fn pick(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, on: bool) -> bool {
        let p = palette();
        let corner = metrics::corner(6);
        let hover = ui.painter().add(egui::Shape::Noop);
        let place = self.describe(ui, title, detail, 30.0, 30.0);
        let height = if detail.is_empty() { 54.0 } else { 64.0 };
        let bottom = ui.cursor().min.y;
        let row = Rect::from_min_max(pos2(ui.min_rect().left(), bottom - height), pos2(place.right() + PAD, bottom));
        let touch = widgets::touch(ui, row, name, !on);
        if touch.hover > 0.0 {
            let shade = with_alpha(widgets::control(), 0.6 * touch.hover);
            ui.painter().set(hover, egui::Shape::rect_filled(row, corner, shade));
        }
        let center = place.center();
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
        let place = self.describe(ui, title, detail, 2.0 * BUTTON + 6.0 + 18.0 + 54.0, BUTTON);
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
                wanted = Some(Arranged::Show(!on));
            }
        }
        wanted
    }

    /// A number.  Returns the new one when the user changed it.
    #[allow(clippy::too_many_arguments)]
    pub fn slider(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, value: f32, span: Span, text: &str) -> Option<f32> {
        let place = self.describe(ui, title, detail, CONTROL, 40.0);
        let readout = 66.0;
        let track = Rect::from_min_max(place.min, pos2(place.right() - readout, place.bottom()));
        let changed = widgets::slider(ui, track, name, value, span, true);
        let at = pos2(place.right(), place.center().y);
        widgets::line(ui, at, Align2::RIGHT_CENTER, text, font::semibold(BODY), palette().text_strong, readout - 4.0);
        changed
    }

    /// One of a few.  Returns the one that was clicked.
    pub fn choice(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, options: &[&str], selected: Option<usize>) -> Option<usize> {
        let place = self.describe(ui, title, detail, CONTROL, 42.0);
        widgets::segments(ui, place, name, options, selected)
    }

    /// One of a few short values, each with a circle.  Returns the one that
    /// was clicked, also when it is the selected one.
    pub fn circles(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, options: &[&str], selected: Option<usize>) -> Option<usize> {
        let place = self.describe(ui, title, detail, widgets::CIRCLE * options.len() as f32, 42.0);
        widgets::circles(ui, place, name, options, selected)
    }

    /// Something that is done when the button at its end is clicked.
    #[allow(clippy::too_many_arguments)]
    pub fn button(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, weight: Weight, label: &str, enabled: bool) -> bool {
        let width = widgets::button_width(ui, false, label);
        let place = self.describe(ui, title, detail, width, 40.0);
        widgets::button(ui, place, name, weight, "", label, enabled)
    }

    /// Something to read, in as many lines as it needs, under a title unless
    /// that is empty.  Below it is how far something has got, if it says so.
    pub fn read(&mut self, ui: &mut Ui, title: &str, text: &str, part: Option<f32>) {
        let p = palette();
        let width = ui.available_width() - 2.0 * PAD;
        let text = widgets::lay_out(ui, text, font::regular(SMALL), p.text_dim, width, 6);
        let above = if title.is_empty() { 0.0 } else { 24.0 };
        let below = if part.is_some() { 20.0 } else { 0.0 };
        let rect = self.next(ui, 24.0 + above + text.size().y + below);
        let left = rect.left() + PAD;
        if !title.is_empty() {
            widgets::line(ui, pos2(left, rect.top() + 22.0), Align2::LEFT_CENTER, title, font::regular(BODY), p.text_strong, width);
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
        let left = rect.left() + PAD;
        widgets::icon(ui, pos2(left + 11.0, rect.center().y), icon, 22.0, color);
        widgets::line(ui, pos2(left + 34.0, rect.center().y), Align2::LEFT_CENTER, text, font::regular(BODY), ink, rect.width() - 2.0 * PAD - 34.0);
    }

    /// Something to know.
    pub fn value(&mut self, ui: &mut Ui, title: &str, value: &str) {
        let place = self.describe(ui, title, "", CONTROL, 30.0);
        let at = if self.narrow { place.left_center() } else { place.right_center() };
        let align = if self.narrow { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER };
        widgets::line(ui, at, align, value, font::regular(BODY), palette().text_dim, place.width());
    }

    /// A few colours to pick one of.
    pub fn colors(&mut self, ui: &mut Ui, name: &str, title: &str, detail: &str, colors: &[Color32], selected: Option<usize>) -> Option<usize> {
        let size = 34.0;
        let width = colors.len() as f32 * (size + 10.0) - 10.0;
        let place = self.describe(ui, title, detail, width, size);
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
