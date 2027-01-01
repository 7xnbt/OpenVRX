//! The OpenVRX widget kit: cards, buttons, toggles, segmented controls,
//! status pills, meters, rings and charts, all drawn from the brand palette
//! and animated through [`crate::motion`].

use std::sync::Arc;
use std::time::Duration;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Galley, InnerResponse, Layout, Margin, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, TextStyle, Ui, Vec2, Widget, WidgetInfo, WidgetText, WidgetType,
};

use crate::elements::{Element, Weight};
use crate::icon_paint;
use crate::inputs::{fills_column, paint_focus};
use crate::metrics;
use crate::motion::{self, easing};
use crate::own_icon::IconPlace;
use crate::styled::{self, Styled};
use crate::theme::{font, mix, palette, with_alpha, Palette, Tone};

pub use crate::choices::{chips, circles, dropdown};
pub use crate::inputs::{control_line, segmented, setting_row, setting_row_hint, slider, toggle, Slider, CONTROL_COLUMN};
pub use charts::{meter, paint_meter, paint_ring, paint_series, plot, spinner, stat, trim_number, Series};
pub use fold::{fold, more, open_folds, set_fold};

mod charts;
mod fold;
pub mod spot;

// ---------------------------------------------------------------------------
// Containers

/// Frame of a card.
pub fn card_frame() -> Frame {
    let p = palette();
    let s = styled::of(Element::Card);
    Frame::new()
        .fill(s.fill(p.surface))
        .stroke(Stroke::new(s.border_width(1.0), s.border(p.stroke)))
        .corner_radius(s.corner(14))
        .shadow(s.shadow(egui::epaint::Shadow::NONE))
        .inner_margin(Margin::same(s.padding(20.0).clamp(0.0, 127.0) as i8))
}

/// A full-width card.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::splat(styled::of(Element::Card).spacing(8.0));
        add(ui)
    })
}

/// Title row of a card: icon badge, title, optional subtitle and right-aligned
/// controls.  The controls are laid out first, so a long title or subtitle
/// wraps in the space left instead of running under them.
pub fn card_header(ui: &mut Ui, icon: &str, title: &str, subtitle: Option<&str>, right: impl FnOnce(&mut Ui)) {
    let p = palette();
    let (title_style, sub_style, badge) = (styled::of(Element::CardTitle), styled::of(Element::CardSubtitle), styled::of(Element::CardIcon));
    let marked = spot::before_card(ui, title);
    let drawn = ui.horizontal(|ui| {
        if badge.shown() {
            icon_badge(ui, icon, badge.accent(p.accent));
            ui.add_space(2.0);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            right(ui);
            let title = RichText::new(title).font(title_style.font(Weight::Semibold, 15.0)).color(title_style.text(p.text_strong));
            if subtitle.is_none() || !sub_style.shown() {
                // Beside the middle of the icon.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(title).truncate()));
                return;
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(egui::Label::new(title).truncate());
                if let Some(sub) = subtitle {
                    let sub = RichText::new(sub).font(font::regular(sub_style.text_size(12.5))).color(sub_style.text(p.text_dim));
                    ui.add(egui::Label::new(sub).wrap());
                }
            });
        });
    });
    spot::mark(ui, marked, drawn.response.rect);
    ui.add_space(4.0);
}

/// A quiet line of text on a card, in the style of a setting's explanation.
pub fn note(ui: &mut Ui, text: impl Into<String>) -> Response {
    let s = styled::of(Element::SettingDetail);
    let text = RichText::new(text).font(font::regular(s.text_size(12.5))).color(s.text(palette().text_dim));
    ui.add(egui::Label::new(text).wrap())
}

/// A rounded square with a tinted background and an icon.
pub fn icon_badge(ui: &mut Ui, icon: &str, color: Color32) -> Response {
    let s = styled::of(Element::CardIcon);
    let side = s.size(28.0).round();
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = palette();
        ui.painter().rect_filled(rect, s.corner(8), s.fill(p.tint(color, 0.16)));
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, font::icon(s.size(16.0)), color);
    }
    resp
}

/// Section heading with an optional dimmed detail.
pub fn section(ui: &mut Ui, title: &str, detail: &str) {
    let p = palette();
    let s = styled::of(Element::Section);
    ui.add_space(metrics::gap(6.0));
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(s.font(Weight::Semibold, 15.0)).color(s.text(p.text_strong)));
        if !detail.is_empty() {
            ui.label(RichText::new(detail).font(font::regular(13.0)).color(p.text_faint));
        }
    });
    ui.add_space(2.0);
}

/// An icon at the height of the first line of the body text beside it.
pub fn line_icon(ui: &mut Ui, icon: &str, size: f32, color: Color32) -> Response {
    let size = font::grown(size);
    let line = ui.text_style_height(&TextStyle::Body);
    let (rect, resp) = ui.allocate_exact_size(vec2(size, line), Sense::hover());
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, font::icon(size), color);
    resp
}

/// A tinted note box.
pub fn callout(ui: &mut Ui, icon: &str, tone: Tone, text: &str) {
    let p = palette();
    let s = styled::of(Element::Callout);
    let color = p.tone(tone);
    let pad = |normal: f32| s.padding(normal).clamp(0.0, 127.0) as i8;
    Frame::new()
        .fill(p.tint(color, 0.08))
        .stroke(Stroke::new(s.border_width(1.0), p.tint(color, 0.28)))
        .corner_radius(s.corner(10))
        .inner_margin(Margin::symmetric(pad(14.0), pad(10.0)))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                line_icon(ui, icon, 16.0, color);
                ui.add(egui::Label::new(RichText::new(text).color(s.text(p.text))).wrap());
            });
        });
}

/// Centered placeholder for empty lists.
pub fn empty_state(ui: &mut Ui, icon: &str, title: &str, body: &str) {
    let p = palette();
    let s = styled::of(Element::EmptyState);
    ui.vertical_centered(|ui| {
        ui.add_space(16.0);
        ui.label(RichText::new(icon).font(font::icon(s.size(34.0))).color(s.accent(p.text_faint)));
        ui.add_space(2.0);
        ui.label(RichText::new(title).font(font::semibold(15.0)).color(s.text(p.text)));
        ui.add(egui::Label::new(RichText::new(body).color(p.text_dim)).wrap());
        ui.add_space(16.0);
    });
}

/// Key/value line.
pub fn kv(ui: &mut Ui, key: &str, value: impl Into<WidgetText>) {
    let p = palette();
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).color(p.text_dim));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(value).truncate());
        });
    });
}

// ---------------------------------------------------------------------------
// Status

/// A soft, rounded label.
pub fn pill(ui: &mut Ui, text: &str, tone: Tone) -> Response {
    pill_colored(ui, text, palette().tone(tone), false, false)
}

/// A pill with a status dot; `live` adds a pulse to the dot.
pub fn status_pill(ui: &mut Ui, text: &str, tone: Tone, live: bool) -> Response {
    pill_colored(ui, text, palette().tone(tone), true, live)
}

/// A pill in an arbitrary color.
pub fn pill_colored(ui: &mut Ui, text: &str, color: Color32, dot: bool, live: bool) -> Response {
    let p = palette();
    let s = styled::of(Element::Pill);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), s.font(Weight::Semibold, 12.0), color);
    let dot_s = styled::of(Element::StatusDot);
    let radius = dot_s.size(3.5);
    let dot_w = if dot { radius * 2.0 + 6.0 } else { 0.0 };
    let h = (font::grown(22.0) * s.scale()).round().max(galley.size().y + 2.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + s.size(20.0) + dot_w, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, s.pill(h), with_alpha(p.tint(color, 0.15), s.opacity()));
        let mut x = rect.left() + s.size(10.0);
        if dot {
            let c = pos2(x + radius, rect.center().y);
            paint_status_dot(ui, c, radius, color, live);
            x += dot_w;
        }
        ui.painter().galley(pos2(x, rect.center().y - galley.size().y * 0.5), galley, color);
    }
    resp
}

/// A status dot; when `live`, a ring pulses out of it.
pub fn paint_status_dot(ui: &Ui, center: Pos2, radius: f32, color: Color32, live: bool) {
    let painter = ui.painter();
    let s = styled::of(Element::StatusDot);
    if live && s.animated() {
        let t = (motion::time(ui.ctx()) * s.speed() / 1.8).fract();
        let e = easing::out_cubic(t);
        painter.circle_filled(center, radius + 5.0 * e, with_alpha(color, 0.4 * (1.0 - e)));
        ui.ctx().request_repaint_after(Duration::from_millis(40));
    }
    painter.circle_filled(center, radius, color);
}

// ---------------------------------------------------------------------------
// Buttons

/// Visual weight of a [`Btn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    /// Filled with the accent: the main action of a view.
    Primary,
    /// Bordered neutral button.
    Secondary,
    /// Text-only until hovered.
    Ghost,
    /// Destructive action.
    Danger,
}

/// A branded button.
#[must_use = "add it with ui.add(..)"]
pub struct Btn<'a> {
    kind: BtnKind,
    icon: Option<&'a str>,
    text: &'a str,
    small: bool,
    min_width: f32,
}

impl<'a> Btn<'a> {
    /// A button of the given kind.
    pub fn new(kind: BtnKind, text: &'a str) -> Self {
        Btn { kind, icon: None, text, small: false, min_width: 0.0 }
    }
    /// Primary button.
    pub fn primary(text: &'a str) -> Self {
        Self::new(BtnKind::Primary, text)
    }
    /// Secondary button.
    pub fn secondary(text: &'a str) -> Self {
        Self::new(BtnKind::Secondary, text)
    }
    /// Ghost button.
    pub fn ghost(text: &'a str) -> Self {
        Self::new(BtnKind::Ghost, text)
    }
    /// Danger button.
    pub fn danger(text: &'a str) -> Self {
        Self::new(BtnKind::Danger, text)
    }
    /// Leading icon (a Phosphor glyph).
    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }
    /// Compact size.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    /// Minimum width.
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }
}

impl BtnKind {
    /// The element whose style it has.
    pub fn element(self) -> Element {
        match self {
            BtnKind::Primary => Element::ButtonPrimary,
            BtnKind::Secondary => Element::ButtonSecondary,
            BtnKind::Ghost => Element::ButtonGhost,
            BtnKind::Danger => Element::ButtonDanger,
        }
    }
}

impl Widget for Btn<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = palette();
        let s = styled::of(self.kind.element());
        let (h, text_size, icon_size, pad) = if self.small { (28.0, 13.0, 15.0, 11.0) } else { (34.0, 14.0, 17.0, 15.0) };
        // A small button keeps its difference to a large one.
        let text_size = s.text_size(14.0) - (14.0 - text_size);
        let pad = s.padding(pad);
        let galley = (!self.text.is_empty())
            .then(|| ui.painter().layout_no_wrap(self.text.to_owned(), s.font(Weight::Semibold, text_size), Color32::PLACEHOLDER));
        let icon_galley = self.icon.map(|i| ui.painter().layout_no_wrap(i.to_owned(), font::icon(s.size(icon_size)), Color32::PLACEHOLDER));
        let h = s.height(h);
        let gap = if galley.is_some() && icon_galley.is_some() { 7.0 } else { 0.0 };
        let content_w = galley.as_ref().map_or(0.0, |g| g.size().x) + icon_galley.as_ref().map_or(0.0, |g| g.size().x) + gap;
        let w = if galley.is_none() { h } else { (content_w + pad * 2.0).max(self.min_width) };
        let w = if fills_column(ui) { ui.available_width().max(w) } else { w };
        let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
        let enabled = ui.is_enabled();
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, self.text));
        if ui.is_rect_visible(rect) {
            let hover = s.animate_bool(ui.ctx(), resp.id.with("hover"), resp.hovered(), motion::FAST);
            let down = resp.is_pointer_button_down_on();
            let (fill, stroke, fg) = button_colors(&s, self.kind, hover, down);
            let r = if down { rect.shrink(0.75) } else { rect };
            let cr = s.corner(10);
            let painter = ui.painter();
            let shadow = s.shadow(egui::epaint::Shadow::NONE);
            if shadow.blur > 0 {
                painter.add(shadow.as_shape(r, cr));
            }
            painter.rect_filled(r, cr, fill);
            let width = s.border_width(if stroke.is_some() { 1.0 } else { 0.0 });
            if width > 0.0 {
                let line = stroke.unwrap_or_else(|| s.border(p.stroke_hi));
                painter.rect_stroke(r, cr, Stroke::new(width, line), StrokeKind::Inside);
            }
            if resp.has_focus() {
                paint_focus(painter, rect, cr.nw);
            }
            let mut x = r.center().x - content_w * 0.5;
            if let Some(g) = icon_galley {
                let gw = g.size().x;
                painter.galley(pos2(x, r.center().y - g.size().y * 0.5), g, fg);
                x += gw + gap;
            }
            if let Some(g) = galley {
                painter.galley(pos2(x, r.center().y - g.size().y * 0.5), g, fg);
            }
        }
        if enabled {
            resp.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            resp
        }
    }
}

/// Fill, border and text of a button, hovered by `hover` (0 to 1).
fn button_colors(s: &Styled, kind: BtnKind, hover: f32, down: bool) -> (Color32, Option<Color32>, Color32) {
    let p = &s.palette;
    let lift = |c: Color32| mix(c, mix(c, p.text, 0.08), hover);
    match kind {
        BtnKind::Primary => {
            let fill = s.fill(p.accent);
            let fill = if !s.has_fill() {
                if down { p.accent_deep } else { mix(p.accent, p.accent_bright, hover) }
            } else if down {
                mix(fill, p.text_strong, 0.18)
            } else {
                lift(fill)
            };
            (fill, s.style.border.map(|_| s.border(p.accent)), s.text(p.accent_ink))
        }
        BtnKind::Secondary => {
            let line = s.border(p.stroke_hi);
            (lift(s.fill(p.surface_top)), Some(mix(line, mix(line, p.text, 0.18), hover)), s.text(p.text_strong))
        }
        BtnKind::Ghost => {
            let fill = if s.has_fill() { lift(s.fill(p.surface_top)) } else { with_alpha(p.surface_top, hover) };
            let text = if s.style.text.is_some() { s.text(p.text_strong) } else { mix(p.text_dim, p.text_strong, hover) };
            (fill, s.style.border.map(|_| s.border(p.stroke_hi)), text)
        }
        BtnKind::Danger => {
            let fill = if s.has_fill() { lift(s.fill(p.bad)) } else { p.tint(p.bad, 0.13 + 0.10 * hover) };
            (fill, Some(s.border(with_alpha(p.bad, 0.40 + 0.25 * hover))), s.text(p.bad))
        }
    }
}

/// A square icon-only ghost button with a tooltip.
pub fn icon_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    ui.add(Btn::ghost("").icon(icon).small()).on_hover_text(tooltip)
}

// ---------------------------------------------------------------------------
// Inputs

/// A one-line text box, as tall as the buttons next to it.
pub fn text_field<'t>(text: &'t mut dyn egui::TextBuffer, hint: impl Into<WidgetText>) -> egui::TextEdit<'t> {
    let s = styled::of(Element::Field);
    let mut field = egui::TextEdit::singleline(text)
        .hint_text(hint)
        .margin(Margin::symmetric(10, 5))
        .vertical_align(Align::Center)
        .min_size(vec2(0.0, s.height(30.0)));
    if s.style.text.is_some() {
        field = field.text_color(s.text(s.palette.text));
    }
    field
}

/// A round color swatch (accent picker).
pub fn swatch(ui: &mut Ui, color: Color32, selected: bool, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = palette();
        let sel = motion::bool(ui.ctx(), resp.id, selected, motion::NORMAL);
        let hover = motion::bool(ui.ctx(), resp.id.with("hover"), resp.hovered(), motion::FAST);
        let c = rect.center();
        if sel > 0.0 {
            ui.painter().circle_stroke(c, 14.5, Stroke::new(2.0, with_alpha(p.text_strong, sel)));
        }
        ui.painter().circle_filled(c, 10.5 + hover * 1.0 - sel * 0.5, color);
    }
    resp.on_hover_text(tooltip).on_hover_cursor(CursorIcon::PointingHand)
}

// ---------------------------------------------------------------------------
// Navigation

/// A sidebar entry, as wide as the sidebar, with a bar on the selected one.
pub fn nav_item(ui: &mut Ui, icon: &str, label: &str, selected: bool, badge: Option<(&str, Tone)>) -> Response {
    nav_item_in(ui, &palette(), (icon, None), label, selected, badge)
}

/// A sidebar entry in the colors of `p`, for a sidebar with a background of
/// its own.  The icon has its place when the user can change it.
pub fn nav_item_in(
    ui: &mut Ui,
    p: &Palette,
    (icon, place): (&str, Option<IconPlace>),
    label: &str,
    selected: bool,
    badge: Option<(&str, Tone)>,
) -> Response {
    let s = styled::with(Element::NavItem, p);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), s.height(37.0)), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, label));
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx();
        let hover = s.animate_bool(ctx, resp.id.with("hover"), resp.hovered() && !selected, motion::FAST);
        let sel = s.animate_bool(ctx, resp.id.with("sel"), selected, motion::NORMAL);
        let chosen = s.fill(p.surface_hi);
        let fill = mix(with_alpha(chosen, hover * 0.75), chosen, sel);
        let accent = s.accent(p.accent);
        let painter = ui.painter();
        // A rounded entry stands off the sidebar's edges a little.
        let corner = s.style.corner.map_or(CornerRadius::ZERO, |_| s.corner(0));
        let face = if corner == CornerRadius::ZERO { rect } else { rect.shrink2(vec2(6.0, 1.0)) };
        painter.rect_filled(face, corner, fill);
        if sel > 0.0 {
            let bar = Rect::from_center_size(pos2(face.left() + 1.5, rect.center().y), vec2(3.0, face.height() * sel));
            painter.rect_filled(bar, CornerRadius::same(corner.nw.min(1)), accent);
        }
        if resp.has_focus() {
            painter.rect_stroke(rect.shrink(1.0), metrics::corner(4), Stroke::new(1.5, p.accent), StrokeKind::Inside);
        }
        let text = s.text(p.text_strong);
        let icon_c = mix(mix(p.text_dim, p.text, hover), accent, sel);
        let text_c = if s.style.text.is_some() { text } else { mix(mix(p.text_dim, p.text, hover), p.text_strong, sel) };
        let own = place.map(icon_paint::of).unwrap_or_default();
        let button = icon_paint::Button { ink: icon_c, back: p.bg1.blend(fill), lit: hover.max(sel) };
        icon_paint::paint_as(painter, &own, pos2(rect.left() + 29.0, rect.center().y), icon, s.size(18.0).min(rect.height()), button);
        let size = s.text_size(15.0);
        let label_font = if selected { s.font(Weight::Semibold, size) } else { s.font(Weight::Regular, size) };
        let galley = elided(ui, label, label_font, text_c, rect.width() - 56.0);
        painter.galley(pos2(rect.left() + 48.0, rect.center().y - galley.size().y * 0.5), galley, text_c);
        if let Some((text, tone)) = badge {
            let color = p.tone(tone);
            let g = painter.layout_no_wrap(text.to_owned(), font::semibold(11.5), color);
            let w = (g.size().x + 12.0).max(20.0);
            let b = Rect::from_center_size(pos2(rect.right() - 10.0 - w * 0.5, rect.center().y), vec2(w, font::grown(19.0)));
            painter.rect_filled(b, metrics::pill(b.height()), p.tint(color, 0.18));
            painter.galley(b.center() - g.size() * 0.5, g, color);
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

// ---------------------------------------------------------------------------
// Data display

/// One line of text, cut off with "…" where it would be wider than
/// `max_width` (`Galley::elided` tells).
pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(max_width);
    ui.fonts(|f| f.layout_job(job))
}

/// Distance from the top of a text to the line its letters stand on.
pub fn baseline(text: &Galley) -> f32 {
    text.rows.first().and_then(|row| row.glyphs.first()).map_or(0.0, |glyph| glyph.pos.y)
}
