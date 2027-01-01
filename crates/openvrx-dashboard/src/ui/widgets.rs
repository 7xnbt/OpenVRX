//! Things to touch, in sizes for a pointer held in the hand.

use std::sync::Arc;

use egui::epaint::StrokeKind;
use egui::text::{LayoutJob, TextWrapping};
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Galley, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use openvrx_brand::elements::Element;
use openvrx_brand::own_icon::IconPlace;
use openvrx_brand::theme::{font, mix, palette, with_alpha, Tone};
use openvrx_brand::{icon_paint, icons, metrics, motion, styled};

use super::{mark, mark_button};
use crate::state::Picture;

/// Height of a button.
pub const BUTTON: f32 = 44.0;

/// Size of text that is read.
pub const BODY: f32 = 15.0;
/// Size of text that explains or repeats.
pub const SMALL: f32 = 13.0;

/// What the pointer does with a thing.
#[derive(Debug, Clone, Copy)]
pub struct Touch {
    /// Where the thing is, a little smaller while it is pressed.
    pub rect: Rect,
    /// From 0 to 1: the pointer is on it.
    pub hover: f32,
    /// The trigger was pulled and let go on it.
    pub clicked: bool,
    /// The trigger was pulled on it just now.
    pub pressed: bool,
    /// The trigger is held down on it.
    pub down: bool,
}

/// Make a place that can be clicked.  `name` is unique on its panel.
pub fn touch(ui: &Ui, rect: Rect, name: &str, enabled: bool) -> Touch {
    touch_as(ui, rect, name, enabled, Sense::click())
}

/// The same for something that can also be dragged.
pub fn touch_as(ui: &Ui, rect: Rect, name: &str, enabled: bool, sense: Sense) -> Touch {
    let ctx = ui.ctx();
    let id = Id::new((ctx.viewport_id(), name));
    let seen = rect.intersect(ui.clip_rect());
    let response = ui.interact(rect, id, if enabled { sense } else { Sense::hover() });
    let hovered = enabled && response.hovered();
    if seen.is_positive() {
        mark(ctx, name, seen, hovered);
        if enabled {
            mark_button(ctx, seen);
        }
    }
    let down = enabled && response.is_pointer_button_down_on();
    let before = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(id.with("down")), down));
    let press = motion::bool(ctx, id.with("press"), down, 0.08);
    let hover = motion::bool(ctx, id.with("hover"), hovered, motion::FAST);
    // As much as SteamVR's buttons give way.
    let scaled = Rect::from_center_size(rect.center(), rect.size() * (1.0 - 0.035 * press));
    Touch { rect: scaled, hover, clicked: enabled && response.clicked(), pressed: down && !before, down }
}

/// Write text, shortened with an ellipsis after `rows` lines of `width`.  A
/// single line ends within a word, so that a long first word leaves more than
/// the ellipsis.
pub fn lay_out(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width);
    job.wrap = TextWrapping { max_width: width, max_rows: rows, break_anywhere: rows == 1, overflow_character: Some('…') };
    ui.fonts(|f| f.layout_job(job))
}

/// Write one line at `at`, aligned like `align` says.  Returns its place.
pub fn line(ui: &Ui, at: Pos2, align: Align2, text: &str, font: FontId, color: Color32, width: f32) -> Rect {
    let galley = lay_out(ui, text, font, color, width, 1);
    let rect = align.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, color);
    rect
}

/// Draw an icon in the middle of something.
pub fn icon(ui: &Ui, center: Pos2, icon: &str, size: f32, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, icon, font::icon(size), color);
}

/// Draw an icon the user can change, on the plate of the rail or the bar.
/// `ink` is its color in the look and `lit` how much its button stands out.
/// `fills` are what is painted between the plate and the icon, the lowest
/// first.
pub fn own_icon(ui: &Ui, center: Pos2, (place, glyph): (IconPlace, &str), size: f32, ink: Color32, lit: f32, fills: &[Color32]) {
    let p = palette();
    let plate = p.bg0.blend(styled::of(Element::DashBar).fill(p.bg0));
    let back = fills.iter().fold(plate, |back, fill| back.blend(*fill));
    icon_paint::paint(ui.painter(), place, center, glyph, size, icon_paint::Button { ink, back, lit });
}

/// How much a button stands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// What most people want to do here.
    Main,
    /// Everything else.
    Plain,
    /// Something can be lost.
    Danger,
}

/// The fill and ink of a button.
fn colors(weight: Weight, hover: f32, enabled: bool) -> (Color32, Color32) {
    let p = palette();
    if !enabled {
        return (with_alpha(control(), 0.5), p.text_faint);
    }
    let s = styled::of(Element::DashButton);
    match weight {
        Weight::Main => (mix(p.accent, p.accent_bright, hover), p.accent_ink),
        Weight::Plain => (mix(s.fill(control()), p.accent, 0.16 * hover), s.text(p.text_strong)),
        Weight::Danger => (mix(mix(control(), p.bad, 0.34), p.bad, 0.3 * hover), p.text_strong),
    }
}

/// What can be touched has this colour.  Light palettes have no surface
/// that stands out from a card.
pub fn control() -> Color32 {
    let p = palette();
    if p.is_light() {
        mix(p.surface, p.accent, 0.16)
    } else {
        p.surface_top
    }
}

/// Paint a button's face with a thin ring while the pointer is on it.
/// `corner` is in points of the stock look, as `metrics::corner` takes them.
pub fn face(ui: &Ui, rect: Rect, corner: u8, fill: Color32, hover: f32) {
    face_rounded(ui, rect, metrics::corner(corner), fill, hover);
}

/// The same with corners that are already worked out.
pub fn face_rounded(ui: &Ui, rect: Rect, corner: egui::CornerRadius, fill: Color32, hover: f32) {
    let p = palette();
    let ring = Stroke::new(1.5 + 0.5 * hover, with_alpha(p.text_strong, 0.8 * hover));
    ui.painter().rect(rect, corner, fill, ring, StrokeKind::Inside);
}

/// How wide a button with this text is.
pub fn button_width(ui: &Ui, has_icon: bool, text: &str) -> f32 {
    let text = lay_out(ui, text, font::semibold(BODY), Color32::WHITE, f32::INFINITY, 1).size().x;
    (text + 40.0 + if has_icon { 28.0 } else { 0.0 }).ceil()
}

/// A button with a text, and an icon when it isn't empty.
pub fn button(ui: &Ui, rect: Rect, name: &str, weight: Weight, glyph: &str, text: &str, enabled: bool) -> bool {
    let touch = touch(ui, rect, name, enabled);
    let (fill, ink) = colors(weight, touch.hover, enabled);
    face(ui, touch.rect, styled::of(Element::DashButton).corner_points(4), fill, touch.hover);
    let space = if glyph.is_empty() { 0.0 } else { 28.0 };
    let galley = lay_out(ui, text, font::semibold(BODY), ink, rect.width() - 24.0 - space, 1);
    let left = touch.rect.center().x - (galley.size().x + space) / 2.0;
    if !glyph.is_empty() {
        icon(ui, pos2(left + 10.0, touch.rect.center().y), glyph, 20.0, ink);
    }
    ui.painter().galley(pos2(left + space, touch.rect.center().y - galley.size().y / 2.0), galley, ink);
    touch.clicked
}

/// A small square button with an icon.
pub fn icon_button(ui: &Ui, rect: Rect, name: &str, glyph: &str, on: bool, enabled: bool) -> bool {
    let p = palette();
    let touch = touch(ui, rect, name, enabled);
    let (mut fill, mut ink) = colors(Weight::Plain, touch.hover, enabled);
    if on {
        (fill, ink) = (p.accent, p.accent_ink);
    }
    face(ui, touch.rect, 4, fill, touch.hover);
    icon(ui, touch.rect.center(), glyph, rect.height() * 0.5, ink);
    touch.clicked
}

/// How wide each of some choices is in `room`, given how wide their names
/// want to be: all the same while every name fits.  Otherwise the short ones
/// give the long ones what they don't need.
fn shares(wanted: &[f32], room: f32) -> Vec<f32> {
    let count = wanted.len().max(1) as f32;
    if wanted.iter().all(|w| *w <= room / count) {
        return vec![room / count; wanted.len()];
    }
    let total: f32 = wanted.iter().sum();
    if total <= room {
        return wanted.iter().map(|w| w + (room - total) / count).collect();
    }
    // Not even together: the shortest keep theirs, the rest share evenly.
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by(|a, b| wanted[*a].total_cmp(&wanted[*b]));
    let (mut left, mut widths) = (room, vec![0.0; wanted.len()]);
    for (done, index) in order.into_iter().enumerate() {
        widths[index] = wanted[index].min(left / (wanted.len() - done) as f32);
        left -= widths[index];
    }
    widths
}

/// Choices next to each other, one of them taken.  Returns the one that was
/// clicked.
pub fn segments(ui: &Ui, rect: Rect, name: &str, options: &[&str], selected: Option<usize>) -> Option<usize> {
    let p = palette();
    let s = styled::of(Element::DashControl);
    let well = s.fill(p.well);
    ui.painter().rect_filled(rect, metrics::corner(5), well);
    let wanted: Vec<f32> = options
        .iter()
        .map(|option| lay_out(ui, option, font::semibold(BODY), p.text, f32::INFINITY, 1).size().x.ceil() + 12.0)
        .collect();
    let mut left = rect.left() + 3.0;
    let mut clicked = None;
    for (index, (option, width)) in options.iter().zip(shares(&wanted, rect.width() - 6.0)).enumerate() {
        let min = pos2(left, rect.top() + 3.0);
        left += width;
        let place = Rect::from_min_size(min, vec2(width, rect.height() - 6.0));
        let touch = touch(ui, place, &format!("{name}:{index}"), true);
        let on = selected == Some(index);
        let on_part = motion::bool(ui.ctx(), Id::new((ui.ctx().viewport_id(), name, index, "on")), on, motion::FAST);
        let fill = mix(mix(well, control(), touch.hover), s.accent(p.accent), on_part);
        ui.painter().rect_filled(touch.rect, metrics::corner(4), fill);
        let ink = if on { p.accent_ink } else { p.text };
        line(ui, place.center(), Align2::CENTER_CENTER, option, font::semibold(BODY), ink, width - 8.0);
        if touch.clicked && !on {
            clicked = Some(index);
        }
    }
    clicked
}

/// How wide one of the [`circles`] is with its label.
pub const CIRCLE: f32 = 68.0;

/// Circles in a row, each with a short label, of which one is filled.
pub fn circles(ui: &Ui, rect: Rect, name: &str, options: &[&str], selected: Option<usize>) -> Option<usize> {
    const RADIUS: f32 = 10.0;
    let p = palette();
    let s = styled::of(Element::DashControl);
    let mut clicked = None;
    for (index, option) in options.iter().enumerate() {
        let place = Rect::from_min_size(pos2(rect.left() + index as f32 * CIRCLE, rect.top()), vec2(CIRCLE, rect.height()));
        let touch = touch(ui, place, &format!("{name}:{index}"), true);
        let on = selected == Some(index);
        let on_part = motion::bool(ui.ctx(), Id::new((ui.ctx().viewport_id(), name, index, "on")), on, motion::FAST);
        let accent = s.accent(p.accent);
        let center = pos2(place.left() + RADIUS + 4.0, place.center().y);
        let ring = mix(mix(p.stroke_hi, p.text, 0.4 + 0.6 * touch.hover), accent, on_part);
        ui.painter().circle(center, RADIUS, s.fill(p.well), egui::Stroke::new(2.0, ring));
        ui.painter().circle_filled(center, (RADIUS - 4.5) * on_part, accent);
        let ink = mix(p.text, p.text_strong, touch.hover.max(on_part));
        let left = center.x + RADIUS + 7.0;
        line(ui, pos2(left, center.y), Align2::LEFT_CENTER, option, font::semibold(15.0), ink, place.right() - left);
        if touch.clicked {
            clicked = Some(index);
        }
    }
    clicked
}

/// A switch.
pub fn switch(ui: &Ui, center: Pos2, name: &str, on: bool, hover: f32) {
    let p = palette();
    let s = styled::of(Element::DashControl);
    let part = motion::bool(ui.ctx(), Id::new((ui.ctx().viewport_id(), name, "switch")), on, motion::NORMAL);
    let rect = Rect::from_center_size(center, vec2(54.0, 30.0));
    let off = if s.has_fill() { s.fill(control()) } else { mix(control(), p.stroke_hi, 0.35) };
    let fill = mix(mix(off, p.stroke_hi, 0.25 * hover), s.accent(p.accent), part);
    let round = metrics::corners().pill(rect.height());
    ui.painter().rect_filled(rect, round, fill);
    let x = rect.left() + 15.0 + 24.0 * part;
    let knob = mix(p.text, p.accent_ink, part);
    if round > 0.0 {
        ui.painter().circle_filled(pos2(x, center.y), 10.5 + hover, knob);
    } else {
        ui.painter().rect_filled(Rect::from_center_size(pos2(x, center.y), Vec2::splat(21.0)), 0.0, knob);
    }
}

/// The values of a slider.
#[derive(Debug, Clone, Copy)]
pub struct Span {
    /// The least.
    pub min: f32,
    /// The most.
    pub max: f32,
    /// What the buttons next to it add and take away, and what it stops at.
    pub step: f32,
    /// Equal distances multiply the value by the same factor.
    pub logarithmic: bool,
}

impl Span {
    /// Even distances.
    pub const fn new(min: f32, max: f32, step: f32) -> Self {
        Self { min, max, step, logarithmic: false }
    }

    fn part_of(&self, value: f32) -> f32 {
        let value = value.clamp(self.min, self.max);
        if self.logarithmic {
            (value / self.min).ln() / (self.max / self.min).ln()
        } else {
            (value - self.min) / (self.max - self.min)
        }
    }

    fn at(&self, part: f32) -> f32 {
        let part = part.clamp(0.0, 1.0);
        let value = if self.logarithmic { self.min * (self.max / self.min).powf(part) } else { self.min + (self.max - self.min) * part };
        self.snap(value)
    }

    /// The nearest value it stops at.
    pub fn snap(&self, value: f32) -> f32 {
        // Through whole numbers, so that 0.1 steps give 0.3 and not
        // 0.30000001.
        let per_one = (1.0 / self.step).round();
        let snapped =
            if per_one >= 2.0 { ((value / self.step).round() as f64 / f64::from(per_one)) as f32 } else { (value / self.step).round() * self.step };
        snapped.clamp(self.min, self.max)
    }
}

/// A slider: buttons for one step down and up, and a track between them.
/// Returns the new value when the user changed it.
pub fn slider(ui: &Ui, rect: Rect, name: &str, value: f32, span: Span, enabled: bool) -> Option<f32> {
    let p = palette();
    let side = 36.0;
    let button = |x: f32| Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(side));
    let mut changed = None;
    if icon_button(ui, button(rect.left() + side / 2.0), &format!("{name}-"), icons::MINUS, false, enabled && value > span.min) {
        changed = Some(span.snap(value - span.step));
    }
    if icon_button(ui, button(rect.right() - side / 2.0), &format!("{name}+"), icons::PLUS, false, enabled && value < span.max) {
        changed = Some(span.snap(value + span.step));
    }
    let (left, right) = (rect.left() + side + 20.0, rect.right() - side - 20.0);
    let track = Rect::from_min_max(pos2(left, rect.center().y - 3.0), pos2(right, rect.center().y + 3.0));
    let touch = touch_as(ui, track.expand2(vec2(10.0, 17.0)), name, enabled, Sense::click_and_drag());
    if touch.down {
        if let Some(pointer) = ui.ctx().pointer_interact_pos() {
            changed = Some(span.at((pointer.x - left) / (right - left)));
        }
    }
    let shown = changed.unwrap_or(value);
    let x = left + (right - left) * span.part_of(shown);
    let s = styled::of(Element::DashControl);
    let accent = s.accent(p.accent);
    let ink = if enabled { mix(accent, if s.has_accent() { p.text_strong } else { p.accent_bright }, 0.2 * touch.hover) } else { p.stroke_hi };
    ui.painter().rect_filled(track, metrics::corners().pill(6.0), s.fill(p.well));
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(x, track.bottom())), metrics::corners().pill(6.0), ink);
    ui.painter().circle(pos2(x, rect.center().y), 10.0 + 1.5 * touch.hover, p.text_strong, Stroke::new(3.0, p.surface));
    changed.filter(|v| *v != value)
}

/// Paint a picture so that it fills `rect`; what doesn't fit is cut off.
/// When too much would be lost it is shown whole, over its average colour.
/// `shade` from 0 to 1 darkens it.
pub fn picture(ui: &Ui, rect: Rect, corner: u8, picture: Option<&Picture>, name: &str, shade: f32) {
    let p = palette();
    let round = metrics::corner(corner);
    let Some(Picture::Ready { texture, average }) = picture else {
        // Its initials, rather than an empty box.
        ui.painter().rect_filled(rect, round, mix(control(), p.accent, 0.12));
        if matches!(picture, Some(Picture::Loading)) {
            return;
        }
        let size = (rect.height() * 0.42).min(72.0);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, initials(name), font::display(size), with_alpha(p.text, 0.75));
        return;
    };
    let image = texture.size_vec2();
    let aspect = image.x / image.y.max(1.0);
    let wanted = rect.aspect_ratio();
    let tint = Color32::from_gray((255.0 * (1.0 - shade)) as u8);
    let part = (aspect / wanted).min(wanted / aspect);
    if part < 0.62 {
        ui.painter().rect_filled(rect, round, mix(*average, Color32::BLACK, 0.25 + shade * 0.5));
        let size = if aspect > wanted { vec2(rect.width(), rect.width() / aspect) } else { vec2(rect.height() * aspect, rect.height()) };
        let place = Rect::from_center_size(rect.center(), size);
        egui::Image::new((texture.id(), size)).tint(tint).paint_at(ui, place);
        return;
    }
    let uv = if aspect > wanted {
        Rect::from_center_size(pos2(0.5, 0.5), vec2(wanted / aspect, 1.0))
    } else {
        Rect::from_center_size(pos2(0.5, 0.5), vec2(1.0, aspect / wanted))
    };
    egui::Image::new((texture.id(), rect.size())).uv(uv).corner_radius(round).tint(tint).paint_at(ui, rect);
}

/// Up to two letters that stand for a name.
pub fn initials(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let letters: String = words.filter_map(|w| w.chars().next()).take(2).collect();
    letters.to_uppercase()
}

/// The colour of news.
pub fn tone(tone: Tone) -> Color32 {
    palette().tone(tone)
}

/// A large picture and two lines in the middle of a page that has nothing
/// to show.
pub fn empty(ui: &Ui, rect: Rect, glyph: &str, title: &str, detail: &str) {
    let p = palette();
    let width = (rect.width() - 80.0).min(560.0);
    let title = lay_out(ui, title, font::semibold(19.0), p.text_strong, width, 2);
    let mut job = LayoutJob::simple(detail.to_owned(), font::regular(BODY), p.text_dim, width);
    job.halign = Align::Center;
    job.wrap.max_rows = 6;
    let detail = ui.fonts(|f| f.layout_job(job));
    let height = 64.0 + title.size().y + 8.0 + detail.size().y;
    let mut y = rect.center().y - height / 2.0;
    icon(ui, pos2(rect.center().x, y + 22.0), glyph, 44.0, p.text_faint);
    y += 64.0;
    let title_height = title.size().y;
    ui.painter().galley(pos2(rect.center().x - title.size().x / 2.0, y), title, p.text_strong);
    y += title_height + 8.0;
    ui.painter().galley(pos2(rect.center().x, y), detail, p.text_dim);
}

/// Something is being waited for.
pub fn spinner(ui: &Ui, center: Pos2, radius: f32) {
    let p = palette();
    let time = ui.input(|i| i.time) as f32;
    let start = if motion::reduce_motion() { 0.0 } else { time * 4.5 };
    let points: Vec<Pos2> = (0..=24).map(|i| center + radius * Vec2::angled(start + i as f32 / 24.0 * 4.4)).collect();
    ui.painter().circle_stroke(center, radius, Stroke::new(3.0, with_alpha(p.stroke_hi, 0.5)));
    ui.painter().add(egui::Shape::line(points, Stroke::new(3.0, p.accent)));
    if !motion::reduce_motion() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_stops_at_round_numbers() {
        let span = Span::new(0.5, 2.0, 0.05);
        assert_eq!(span.at(0.0), 0.5);
        assert_eq!(span.at(1.0), 2.0);
        assert_eq!(span.snap(1.0 + 0.05), 1.05);
        assert_eq!(span.snap(0.3), 0.5);
        for i in 0..=30 {
            let value = span.at(i as f32 / 30.0);
            assert!((value * 20.0 - (value * 20.0).round()).abs() < 1e-4, "{value}");
        }
        let wide = Span { min: 0.1, max: 10.0, step: 0.01, logarithmic: true };
        assert_eq!(wide.at(0.5), 1.0);
        assert!((wide.part_of(1.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn long_choices_get_what_short_ones_leave() {
        assert_eq!(shares(&[40.0, 90.0, 60.0], 300.0), [100.0; 3], "all of them fit");
        let widths = shares(&[60.0, 130.0, 80.0], 300.0);
        assert_eq!(widths, [70.0, 140.0, 90.0]);
        assert_eq!(shares(&[40.0, 200.0, 180.0], 300.0), [40.0, 130.0, 130.0], "the short one isn't cut");
        assert!(shares(&[], 300.0).is_empty());
    }

    #[test]
    fn a_name_becomes_letters() {
        assert_eq!(initials("Wren & the Clockwork Forest"), "WT");
        assert_eq!(initials("éclair"), "É");
        assert_eq!(initials("  --"), "");
        assert_eq!(initials("2 Ships"), "2S");
    }
}
