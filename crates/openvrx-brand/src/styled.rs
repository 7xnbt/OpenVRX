//! Element styles as egui draws them.
//!
//! Drawing code asks for its element with [`of`] and hands each value it
//! would have used in the stock look to the [`Styled`] it gets back: a
//! card's radius goes through `styled.corner(14)`, its fill through
//! `styled.fill(p.surface)`.  What the user didn't change comes back as the
//! look has it, corners and density included.
//!
//! The styles are those of the look applied last with
//! [`crate::theme::apply_look`], for the whole process like the palette.

use std::sync::RwLock;

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontId};

use crate::elements::{Element, Elements, Paint, Place, Role, Source, Style, Weight};
use crate::look::Look;
use crate::metrics;
use crate::motion;
use crate::theme::{c, font, palette, Palette};

static ELEMENTS: RwLock<Option<Elements>> = RwLock::new(None);

/// Used by `theme::apply_look`.
pub(crate) fn set(elements: &Elements) {
    if let Ok(mut slot) = ELEMENTS.write() {
        *slot = Some(elements.clone());
    }
}

/// The style of an element in the active look.
pub fn style(element: Element) -> Style {
    ELEMENTS.read().ok().and_then(|all| all.as_ref().map(|all| all.get(element))).unwrap_or_default()
}

/// An element's style, ready to draw with.
pub fn of(element: Element) -> Styled {
    Styled { style: style(element), palette: palette() }
}

/// An element's style, drawn in the colors of `palette`.
pub fn with(element: Element, palette: &Palette) -> Styled {
    Styled { style: style(element), palette: *palette }
}

/// The style an element has in a look that isn't the active one, with the
/// palette of that look: for a drawing of another interface.
pub fn in_look(element: Element, look: &Look, palette: &Palette) -> Styled {
    Styled { style: look.elements.get(element), palette: *palette }
}

/// The color of a paint in a palette.
pub fn color(p: &Palette, paint: Paint) -> Color32 {
    let base = match paint.source {
        Source::Fixed(rgb) => c(rgb),
        Source::Role(role) => role_color(p, role),
    };
    if paint.alpha == 255 {
        base
    } else {
        base.gamma_multiply(f32::from(paint.alpha) / 255.0)
    }
}

/// The color a theme gives a role.
pub fn role_color(p: &Palette, role: Role) -> Color32 {
    let s = &p.swatches;
    match role {
        Role::Background => p.bg0,
        Role::Sidebar => p.bg1,
        Role::Card => p.surface,
        Role::Raised => p.surface_hi,
        Role::Control => p.surface_top,
        Role::Well => p.well,
        Role::Line => p.stroke,
        Role::StrongLine => p.stroke_hi,
        Role::Text => p.text,
        Role::StrongText => p.text_strong,
        Role::DimText => p.text_dim,
        Role::FaintText => p.text_faint,
        Role::Accent => p.accent,
        Role::AccentText => p.accent_text,
        Role::OnAccent => p.accent_ink,
        Role::SoftAccent => p.accent_soft,
        Role::Warm => p.warm,
        Role::Ok => p.ok,
        Role::Warn => p.warn,
        Role::Bad => p.bad,
        Role::Info => p.info,
        Role::Sand => c(s.sand),
        Role::Taupe => c(s.taupe),
        Role::Sage => c(s.sage),
        Role::Ice => c(s.ice),
        Role::Sky => c(s.sky),
        Role::Slate => c(s.slate),
    }
}

/// The font of a weight.
pub fn weight_font(weight: Weight, size: f32) -> FontId {
    match weight {
        Weight::Light => font::light(size),
        Weight::Regular => font::regular(size),
        Weight::Semibold => font::semibold(size),
        Weight::Bold => font::bold(size),
    }
}

/// An element's style with the palette it is drawn in.  Every method takes
/// what the stock look has and returns what to draw.
#[derive(Debug, Clone, Copy)]
pub struct Styled {
    /// What the user changed.
    pub style: Style,
    /// The colors of the look.
    pub palette: Palette,
}

impl Styled {
    /// Whether it is shown.
    pub fn shown(&self) -> bool {
        self.style.hidden != Some(true)
    }

    fn paint(&self, paint: Option<Paint>, stock: Color32) -> Color32 {
        paint.map_or(stock, |paint| color(&self.palette, paint))
    }

    /// Its background.
    pub fn fill(&self, stock: Color32) -> Color32 {
        self.paint(self.style.fill, stock)
    }

    /// Whether its background was chosen.
    pub fn has_fill(&self) -> bool {
        self.style.fill.is_some()
    }

    /// Its text color.
    pub fn text(&self, stock: Color32) -> Color32 {
        self.paint(self.style.text, stock)
    }

    /// The color of the part that shows its state.
    pub fn accent(&self, stock: Color32) -> Color32 {
        self.paint(self.style.accent, stock)
    }

    /// Whether the mark color was chosen.
    pub fn has_accent(&self) -> bool {
        self.style.accent.is_some()
    }

    /// Its border color.
    pub fn border(&self, stock: Color32) -> Color32 {
        self.paint(self.style.border, stock)
    }

    /// Its border width.
    pub fn border_width(&self, stock: f32) -> f32 {
        self.style.border_width.unwrap_or(stock)
    }

    /// Its corners, where the stock look has `soft` points.  The look's
    /// corner setting applies unless the user chose a radius here.
    pub fn corner(&self, soft: u8) -> CornerRadius {
        CornerRadius::same(self.corner_points(soft))
    }

    /// The same as a number.
    pub fn corner_points(&self, soft: u8) -> u8 {
        self.style.corner.map_or_else(|| metrics::corner_points(soft), |r| r.round().clamp(0.0, 255.0) as u8)
    }

    /// Corners of something `height` high whose ends are half circles in the
    /// stock look.
    pub fn pill(&self, height: f32) -> CornerRadius {
        match self.style.corner {
            Some(r) => CornerRadius::same(r.min(height * 0.5).round().clamp(0.0, 255.0) as u8),
            None => metrics::pill(height),
        }
    }

    /// Its shadow: the stock one, or one of the chosen size.
    pub fn shadow(&self, stock: Shadow) -> Shadow {
        match self.style.shadow {
            None => stock,
            Some(size) => {
                let blur = size.round().clamp(0.0, 255.0) as u8;
                let color = if stock.color == Color32::TRANSPARENT { self.palette.shadow } else { stock.color };
                Shadow { offset: [0, (size / 3.0).round().clamp(0.0, 127.0) as i8], blur, spread: 0, color }
            }
        }
    }

    /// Its text size in points before the text size setting, where the stock
    /// look has `stock`.
    pub fn text_size(&self, stock: f32) -> f32 {
        self.style.text_size.unwrap_or(stock)
    }

    /// Its font, where the stock look has `stock` at `size` points.  The text
    /// size setting applies.
    pub fn font(&self, stock: Weight, size: f32) -> FontId {
        weight_font(self.style.font.unwrap_or(stock), self.text_size(size))
    }

    /// Its weight.
    pub fn weight(&self, stock: Weight) -> Weight {
        self.style.font.unwrap_or(stock)
    }

    /// A size of it, where the stock look has `stock`.
    pub fn size(&self, stock: f32) -> f32 {
        stock * self.style.size.unwrap_or(1.0)
    }

    /// The size factor alone.
    pub fn scale(&self) -> f32 {
        self.style.size.unwrap_or(1.0)
    }

    /// A height that holds a line of text, `normal` points in the stock look:
    /// density and large text apply, then the size.
    pub fn height(&self, normal: f32) -> f32 {
        (metrics::height(normal) * self.scale()).round()
    }

    /// Room inside it, `normal` points in the stock look.
    pub fn padding(&self, normal: f32) -> f32 {
        (metrics::gap(normal) * self.style.padding.unwrap_or(1.0)).round()
    }

    /// Room between its parts, `normal` points in the stock look.
    pub fn spacing(&self, normal: f32) -> f32 {
        (metrics::gap(normal) * self.style.spacing.unwrap_or(1.0)).round()
    }

    /// Its opacity, 1 when nothing shows through.
    pub fn opacity(&self) -> f32 {
        self.style.opacity.unwrap_or(1.0)
    }

    /// Where it stands.
    pub fn place(&self, stock: Place) -> Place {
        self.style.place.unwrap_or(stock)
    }

    /// How long an animation of `duration` seconds takes: zero when it is
    /// turned off here or motion is reduced.
    pub fn duration(&self, duration: f32) -> f32 {
        match self.style.motion {
            Some(speed) if speed <= 0.0 => 0.0,
            Some(speed) => motion::secs(duration) / speed,
            None => motion::secs(duration),
        }
    }

    /// Whether it moves on its own: not when turned off here or when motion
    /// is reduced.
    pub fn animated(&self) -> bool {
        !motion::reduce_motion() && self.style.motion.is_none_or(|speed| speed > 0.0)
    }

    /// How fast what moves on its own goes, 1 is normal.
    pub fn speed(&self) -> f32 {
        self.style.motion.unwrap_or(1.0).max(0.0)
    }

    /// Eased `0..1` animation of a boolean at this element's speed.
    pub fn animate_bool(&self, ctx: &egui::Context, id: egui::Id, on: bool, duration: f32) -> f32 {
        ctx.animate_bool_with_time_and_easing(id, on, self.duration(duration), motion::easing::out_cubic)
    }

    /// Eased animation of a value at this element's speed.
    pub fn animate_value(&self, ctx: &egui::Context, id: egui::Id, target: f32, duration: f32) -> f32 {
        // `motion::value` applies reduced motion itself.
        let duration = match self.style.motion {
            Some(speed) if speed <= 0.0 => 0.0,
            Some(speed) => duration / speed,
            None => duration,
        };
        motion::value(ctx, id, target, duration, motion::easing::out_cubic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;
    use crate::look::Appearance;

    fn with(elements: Elements, test: impl FnOnce()) {
        // The styles are for the whole process; tests that change them take
        // turns.
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let ctx = egui::Context::default();
        crate::theme::apply_look(&ctx, &Appearance { look: Look { elements, ..Look::default() }, ..Appearance::default() });
        test();
        crate::theme::apply_look(&ctx, &Appearance::default());
    }

    #[test]
    fn what_is_not_changed_is_the_look() {
        with(Elements::default(), || {
            let s = of(Element::Card);
            let p = palette();
            assert_eq!(s.fill(p.surface), p.surface);
            assert_eq!(s.corner(14), metrics::corner(14));
            assert_eq!(s.height(34.0), metrics::height(34.0));
            assert_eq!(s.duration(0.2), motion::secs(0.2));
            assert!(s.shown() && s.animated());
        });
    }

    #[test]
    fn what_is_changed_is_drawn() {
        let mut elements = Elements::default();
        elements.edit(Element::Card, |s| {
            s.fill = Some(Paint::role(Role::Sand));
            s.border = Some(Paint::fixed(Rgb(1, 2, 3)).with_opacity(0.5));
            s.corner = Some(3.0);
            s.padding = Some(2.0);
            s.shadow = Some(12.0);
            // A card has no animation, so this isn't kept.
            s.motion = Some(0.0);
        });
        elements.edit(Element::ButtonPrimary, |s| {
            s.size = Some(2.0);
            s.motion = Some(0.0);
        });
        with(elements, || {
            let s = of(Element::Card);
            let p = palette();
            assert_eq!(s.fill(p.surface), c(p.swatches.sand));
            assert_eq!(s.border(p.stroke), Color32::from_rgb(1, 2, 3).gamma_multiply(0.5));
            assert_eq!(s.corner(14), CornerRadius::same(3));
            assert_eq!(s.pill(4.0), CornerRadius::same(2), "never rounder than half its height");
            assert_eq!(s.padding(10.0), 20.0);
            assert_eq!(s.shadow(Shadow::NONE).blur, 12);
            assert!(s.animated());
            let button = of(Element::ButtonPrimary);
            assert_eq!(button.size(10.0), 20.0);
            assert_eq!(button.duration(0.2), 0.0);
            assert!(!button.animated());
            assert!(of(Element::Chips).style.is_stock(), "the others keep the look");
        });
    }
}
