//! What menus, their notes and the status window's hints are painted on: the
//! status window's own background, or a plain surface of the theme where that
//! is switched off ([`crate::prefs::Surfaces`]).
//!
//! It is the same background, made to fit something small that is full of
//! text: its corners and its border stay slim, and nothing of it or behind it
//! makes the text hard to read ([`SmallText`]).

use egui::epaint::Shadow;
use egui::{vec2, Color32, Context, CornerRadius, Painter, Rect, Response, Sense, Stroke, StrokeKind};
use openvrx_brand::elements::Element;
use openvrx_brand::styled::{self, Styled};
use openvrx_brand::theme::{font, palette, with_alpha, Palette};

use super::{BORDER, TEXT};
use crate::prefs::Prefs;
use crate::skin::{self, BackgroundCache, Skin, SmallText};

/// Corners in the stock look, and the roundest ones.
const RADIUS: u8 = 8;
/// The widest border: a wider one would lie over the rows.
const WIDEST: f32 = 2.0;
/// The least contrast of its border with what it is on.
const EDGE: f32 = 1.2;

/// What something is painted on, and the colors of what is on it.
pub struct Paper<'a> {
    pub palette: Palette,
    /// Behind the row under the pointer.
    pub highlight: Color32,
    style: Styled,
    on: On<'a>,
    now: f64,
}

enum On<'a> {
    /// The status window's look.
    Window { skin: &'a Skin, small: SmallText, dark_mode: bool },
    /// One color.
    Plain(Color32),
}

impl<'a> Paper<'a> {
    /// For a menu, or a note ([`Element::MenuNote`]).  `background` is the one
    /// it is painted with afterwards.  A color that somebody chose for menus
    /// counts more than the window's background.
    pub fn new(ctx: &Context, prefs: &'a Prefs, element: Element, background: &mut BackgroundCache, now: f64) -> Paper<'a> {
        let own = [element, Element::Menu].map(styled::of).into_iter().find(Styled::has_fill);
        if own.is_some() || !prefs.surfaces.menus {
            let p = palette();
            let (style, fill) = (styled::with(Element::Menu, &p), own.map_or(p.surface_top, |own| own.fill(p.surface_top)));
            return Paper { palette: p, highlight: style.accent(p.accent_soft), style, on: On::Plain(fill), now };
        }
        background.find_picture(ctx, &prefs.skin.background);
        let small = SmallText::new(&prefs.skin, background, &prefs.look);
        let p = small.ink.palette(&prefs.look);
        let style = styled::with(Element::Menu, &p);
        let on = On::Window { skin: &prefs.skin, small, dark_mode: !palette().is_light() };
        Paper { palette: p, highlight: style.accent(with_alpha(p.text, 0.12)), style, on, now }
    }

    /// Its corners in points.
    pub fn radius(&self) -> u8 {
        match &self.on {
            On::Window { skin, .. } if self.style.style.corner.is_none() => skin.corner_radius.round().clamp(0.0, f32::from(RADIUS)) as u8,
            _ => self.style.corner_points(RADIUS),
        }
    }

    /// Paint it.
    pub fn paint(&self, painter: &Painter, background: &mut BackgroundCache, rect: Rect) {
        let (s, p) = (&self.style, &self.palette);
        let radius = CornerRadius::same(self.radius());
        let flat = matches!(&self.on, On::Window { skin, .. } if !skin.shadow);
        let alpha = if palette().is_light() { 50 } else { 120 };
        let shadow = s.shadow(if flat { Shadow::NONE } else { Shadow { offset: [0, 5], blur: 14, spread: 0, color: Color32::from_black_alpha(alpha) } });
        if shadow.blur > 0 {
            painter.add(shadow.as_shape(rect, radius));
        }
        let line = match &self.on {
            On::Plain(fill) => {
                painter.rect_filled(rect, radius, *fill);
                Stroke::new(BORDER, p.stroke_hi)
            }
            On::Window { skin, small, dark_mode } => {
                painter.rect_filled(rect, radius, small.under);
                let mut see_through = painter.clone();
                see_through.multiply_opacity(skin.opacity);
                skin::paint_background(&see_through, rect, radius, &skin.background, background, self.now, *dark_mode);
                painter.rect_filled(rect, radius, small.veil);
                // It lies over the window, whose background is the same: it
                // needs a border that can be told from it.
                let own = Stroke::new(skin.border.width.min(WIDEST), skin.border.color.color32());
                if skin.border.enabled && small.contrast(own.color) >= EDGE { own } else { Stroke::new(BORDER, p.stroke_hi) }
            }
        };
        painter.rect_stroke(rect, radius, Stroke::new(s.border_width(line.width), s.border(line.color)), StrokeKind::Inside);
    }
}

/// Show `text` while the pointer rests on something in the status window.
pub fn hint(response: Response, prefs: &Prefs, background: &mut BackgroundCache, now: f64, text: &str) -> Response {
    // As everywhere else, also in a color of its own.
    if !prefs.surfaces.menus || styled::of(Element::Popups).has_fill() {
        return response.on_hover_text(text);
    }
    if !response.hovered() && !response.is_tooltip_open() {
        return response;
    }
    let ctx = response.ctx.clone();
    let paper = Paper::new(&ctx, prefs, Element::MenuNote, background, now);
    let note = styled::with(Element::MenuNote, &paper.palette);
    // egui's own frame would lie around it.
    let style = ctx.style();
    ctx.style_mut(|s| (s.visuals.window_fill, s.visuals.window_stroke, s.visuals.popup_shadow) = (Color32::TRANSPARENT, Stroke::NONE, Shadow::NONE));
    let response = response.on_hover_ui(|ui| {
        let color = note.text(paper.palette.text);
        let text = ui.fonts(|f| f.layout(text.to_owned(), font::regular(note.text_size(TEXT)), color, ui.available_width()));
        let (rect, _) = ui.allocate_exact_size(text.size(), Sense::hover());
        paper.paint(ui.painter(), background, rect.expand2(vec2(8.0, 6.0)));
        ui.painter().galley(rect.min, text, color);
    });
    ctx.set_style(style);
    response
}
