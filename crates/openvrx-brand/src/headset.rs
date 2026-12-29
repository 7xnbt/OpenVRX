//! What the dashboard in the headset makes of a look.

use egui::Color32;

use crate::color::{contrast_ratio, ensure_contrast, Mode, Rgb, Swatches};
use crate::elements::{Area, Element, Paint, Role, Source};
use crate::look::{DashboardColors, Look, StatusColors};
use crate::palette::{c, mix, rgb};
use crate::{styled, theme};

/// Least contrast of small text in the color of a state.
const TEXT: f32 = 4.5;
/// Least contrast that lets a color the user picked for one element stay.
pub(crate) const SEEN: f32 = 3.0;

/// Whether a color is worked out again for light and dark, unlike one that
/// was picked.
fn follows(paint: Paint) -> bool {
    match paint.source {
        Source::Fixed(_) => false,
        Source::Role(role) => !matches!(role, Role::Sand | Role::Taupe | Role::Sage | Role::Ice | Role::Sky | Role::Slate),
    }
}

impl Look {
    /// This look as the dashboard in the headset has it.  The dashboard and
    /// the drawings of it in the app all ask here.
    ///
    /// Whether a look is the stock one is seen by its swatches, not by its
    /// name: a theme that only changes corners or the accent still has the
    /// stock colors.
    ///
    /// Colors picked for single elements come along as long as they can be
    /// read: where the dashboard is dark and the app light, or the other way
    /// around, those that can't are left out.  The colors of states are made
    /// strong enough for small text, which the dashboard writes in them.
    pub fn in_headset(&self, colors: DashboardColors) -> Look {
        let stock = self.swatches == Swatches::default();
        let (mode, night) = match colors {
            DashboardColors::Theme if !stock => (self.mode, false),
            DashboardColors::Theme | DashboardColors::Black => (Mode::Dark, true),
            DashboardColors::Dark => (Mode::Dark, false),
            DashboardColors::Light => (Mode::Light, false),
        };
        // Surfaces of swatches without any hue, such as those of the high
        // contrast, stay as they are.
        let hued = !stock && !night && crate::palette::hue(&self.swatches).is_some();
        let mut look = Look { mode, night, hued, ..self.clone() };
        if night {
            // The color of the app's windows would take the place of the
            // near-black.
            look.elements.edit(Element::Background, |s| s.fill = None);
        }
        if mode != self.mode {
            // Those of the app's window and its text were picked for the
            // other mode, and stand for everything here.
            look.elements.edit(Element::Background, |s| s.fill = s.fill.filter(|paint| follows(*paint)));
            look.elements.edit(Element::BodyText, |s| s.text = s.text.filter(|paint| follows(*paint)));
            look.leave_out_what_cannot_be_read();
        }
        look.status_colors = look.status_colors_for_text();
        look
    }

    /// Give the dashboard's elements the look's fill or text where the picked
    /// one can't be told from what is on it or behind it.
    fn leave_out_what_cannot_be_read(&mut self) {
        let p = theme::palette_of(self);
        let on = |back: Color32, paint: Paint| {
            let color = styled::color(&p, Paint { alpha: 255, ..paint });
            mix(back, color, f32::from(paint.alpha) / 255.0)
        };
        let seen = |a: Color32, b: Color32| contrast_ratio(rgb(a), rgb(b)) >= SEEN;
        let elements = || Element::ALL.iter().copied().filter(|e| e.info().area == Area::Dashboard);
        // Fills first: whether a text can be read depends on them.
        for element in elements() {
            let style = self.elements.get(element);
            if let Some(fill) = style.fill.filter(|paint| !follows(*paint)) {
                let fill = on(p.bg0, fill);
                if !seen(style.text.map_or(p.text, |text| on(fill, text)), fill) {
                    self.elements.edit(element, |s| s.fill = None);
                }
            }
        }
        for element in elements() {
            if let Some(text) = self.elements.get(element).text.filter(|paint| !follows(*paint)) {
                // Two of them are written on another element.
                let (ground, stock) = match element {
                    Element::DashBarButton => (Element::DashBar, p.bg0),
                    Element::DashHeader => (Element::DashPanel, p.bg0),
                    Element::DashTile => (element, p.surface_hi),
                    _ => (element, p.surface_top),
                };
                let back = self.elements.get(ground).fill.map_or(stock, |fill| on(p.bg0, fill));
                if !seen(on(back, text), back) {
                    self.elements.edit(element, |s| s.text = None);
                }
            }
        }
    }

    /// The colors of states, darker or lighter where text in them would be
    /// hard to read on the panel, a group or a tile.
    fn status_colors_for_text(&self) -> StatusColors {
        let p = theme::palette_of(self);
        let backs = [p.bg0, p.surface, p.surface_hi].map(rgb);
        let strong = |own: Rgb, shown: Color32| {
            if backs.iter().all(|back| contrast_ratio(rgb(shown), *back) >= TEXT) {
                own
            } else {
                backs.iter().fold(rgb(shown), |color, back| ensure_contrast(color, *back, TEXT))
            }
        };
        let own = self.status_colors;
        StatusColors { ok: strong(own.ok, p.ok), warn: strong(own.warn, p.warn), bad: strong(own.bad, p.bad), info: strong(own.info, p.info) }
    }
}

/// `color` as text on `back`: darker or lighter if it is hard to read there.
pub fn legible(color: Color32, back: Color32) -> Color32 {
    c(ensure_contrast(rgb(color), rgb(back), TEXT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::Corners;

    const WHITE: Rgb = Rgb(255, 255, 255);

    #[test]
    fn the_dashboard_takes_the_colors_of_the_theme() {
        let of = |swatches, mode, colors| {
            let look = Look { swatches, mode, ..Look::default() }.in_headset(colors);
            (look.mode, look.night)
        };
        let own = Swatches { slate: Rgb(0x42, 0x6A, 0x9E), ..Swatches::COASTAL };
        for mode in [Mode::Light, Mode::Dark] {
            // Stock, light or dark: near-black as it always was.
            assert_eq!(of(Swatches::COASTAL, mode, DashboardColors::Theme), (Mode::Dark, true));
            assert_eq!(of(own, mode, DashboardColors::Theme), (mode, false));
            for swatches in [own, Swatches::COASTAL] {
                assert_eq!(of(swatches, mode, DashboardColors::Black), (Mode::Dark, true));
                assert_eq!(of(swatches, mode, DashboardColors::Dark), (Mode::Dark, false));
                assert_eq!(of(swatches, mode, DashboardColors::Light), (Mode::Light, false));
            }
        }
        assert_eq!(Look::default().in_headset(DashboardColors::Theme).status_colors, StatusColors::STANDARD, "as ever");
    }

    #[test]
    fn a_theme_s_hue_can_be_seen_on_the_dashboard() {
        // How far the color is from a gray: nearly black ones never are.
        let color = |color: Color32| {
            let Rgb(r, g, b) = rgb(color);
            r.max(g).max(b) - r.min(g).min(b)
        };
        let own = Swatches { slate: Rgb(0x42, 0x6A, 0x9E), ..Swatches::COASTAL };
        for mode in [Mode::Dark, Mode::Light] {
            let look = Look { mode, swatches: own, ..Look::default() };
            let shown = theme::palette_of(&look.in_headset(DashboardColors::Theme));
            assert!(color(shown.bg0) > color(theme::palette_of(&look).bg0), "more than in the app: {:?}", shown.bg0);
            if mode == Mode::Dark {
                assert!(color(shown.bg0) > 20 && shown.bg0.b() > shown.bg0.r(), "{:?} is blue", shown.bg0);
            }
        }
        let gray = Swatches { slate: Rgb(0x4C, 0x4C, 0x4C), ..Swatches::COASTAL };
        assert!(!Look { swatches: gray, ..Look::default() }.in_headset(DashboardColors::Theme).hued);
        assert!(!Look::default().in_headset(DashboardColors::Dark).hued, "the stock colors are as in the app");
    }

    #[test]
    fn the_rest_of_the_look_comes_along_to_the_dashboard() {
        let mut look = Look { mode: Mode::Light, corners: Corners::Sharp, accent: Some(Rgb(1, 2, 3)), ..Look::default() };
        let red = Paint::fixed(Rgb(0xA0, 0x20, 0x20));
        look.elements.edit(Element::DashBar, |s| (s.fill, s.corner) = (Some(red), Some(3.0)));
        // Black on white can be read anywhere.
        let (white, black) = (Paint::fixed(WHITE), Paint::fixed(Rgb(0, 0, 0)));
        look.elements.edit(Element::DashKey, |s| (s.fill, s.text) = (Some(white), Some(black)));
        let shown = look.in_headset(DashboardColors::Theme);
        assert_eq!((shown.mode, shown.corners, shown.accent), (Mode::Dark, look.corners, look.accent));
        for element in [Element::DashBar, Element::DashKey] {
            assert_eq!(shown.elements.get(element), look.elements.get(element));
        }
    }

    #[test]
    fn colors_picked_for_the_other_mode_do_not_hide_anything() {
        let mut look = Look { mode: Mode::Light, ..Look::default() };
        let (white, black) = (Paint::fixed(WHITE), Paint::fixed(Rgb(0, 0, 0)));
        for element in [Element::Background, Element::DashPanel, Element::DashBar, Element::DashButton] {
            look.elements.edit(element, |s| (s.fill, s.corner) = (Some(white), Some(2.0)));
        }
        for element in [Element::BodyText, Element::DashHeader, Element::DashBarButton, Element::DashTile] {
            look.elements.edit(element, |s| s.text = Some(black));
        }
        for colors in [DashboardColors::Theme, DashboardColors::Black, DashboardColors::Dark] {
            let shown = look.in_headset(colors);
            for element in Element::ALL {
                let style = shown.elements.get(*element);
                assert_eq!((style.fill, style.text), (None, None), "{element:?} with {colors:?}");
            }
            assert_eq!(shown.elements.get(Element::DashBar).corner, Some(2.0), "only what can't be read is left out");
        }
        // Where they were picked for they stay.
        assert_eq!(look.in_headset(DashboardColors::Light).elements, look.elements);
    }

    #[test]
    fn black_is_black_whatever_the_window_s_color() {
        let own = Swatches { slate: Rgb(0x42, 0x6A, 0x9E), ..Swatches::COASTAL };
        let mut look = Look { mode: Mode::Dark, swatches: own, ..Look::default() };
        look.elements.edit(Element::Background, |s| s.fill = Some(Paint::fixed(Rgb(0x50, 0x10, 0x60))));
        let back = |colors| rgb(theme::palette_of(&look.in_headset(colors)).bg0);
        assert_eq!(back(DashboardColors::Black), Rgb::hex(0x0E141B));
        assert_eq!(back(DashboardColors::Theme), Rgb(0x50, 0x10, 0x60));
    }
}
