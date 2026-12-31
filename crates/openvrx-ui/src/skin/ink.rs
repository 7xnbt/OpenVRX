//! Colors that can be read on a skin's background, which can be anything.

use egui::Color32;
use openvrx_assets::tint::Ground;
use openvrx_brand::color::{Mode, Rgb};
use openvrx_brand::look::Look;
use openvrx_brand::theme::{c, mix, rgb, with_alpha, Palette};

use super::{BackgroundCache, FillKind, Rgba8, Skin};

/// Colors of the text and lines on a skin's background.
#[derive(Clone, Copy)]
pub struct Ink {
    pub text: Color32,
    pub dim: Color32,
    /// The background as one color, and whether it counts as dark.
    pub back: Color32,
    pub on_dark: bool,
}

impl Ink {
    /// The colors for `skin` as it was last painted with `background`.
    /// `dark_mode` as in [`super::paint_background`].
    pub fn new(skin: &Skin, background: &BackgroundCache, look: &Look) -> Ink {
        Ink::over(DESKTOP, skin, background, look)
    }

    /// The same for a skin inside a window, in front of the linear color
    /// `behind`.
    pub fn over(behind: [f32; 3], skin: &Skin, background: &BackgroundCache, look: &Look) -> Ink {
        let average = skin.average_over(behind, background.picture_average(), look.mode == Mode::Dark);
        let on_dark = Skin::is_dark(luminance(average));
        let back = c(Rgb::from_linear(average));
        let text = match skin.text {
            Some(text) => text.color32(),
            None if on_dark => c(look.swatches.ice),
            None => c(look.swatches.slate.shade(0.72)),
        };
        Ink { text, dim: mix(text, back, 0.35), back, on_dark }
    }

    /// The colors for text on one opaque color, such as a sidebar the user
    /// gave a color of its own.
    pub fn solid(color: Color32, look: &Look) -> Ink {
        let on_dark = Skin::is_dark(luminance(rgb(color).to_linear()));
        let text = if on_dark { c(look.swatches.ice) } else { c(look.swatches.slate.shade(0.72)) };
        Ink { text, dim: mix(text, color, 0.35), back: color, on_dark }
    }

    /// The background for the device icons on it.
    pub fn ground(&self) -> Ground {
        Ground { back: self.back, on_dark: self.on_dark }
    }

    /// `color`, changed as far as it has to be to read well here.
    pub fn readable(&self, color: Color32) -> Color32 {
        self.ground().readable(color)
    }

    /// A palette for controls on this background.  Its fills are see-through,
    /// because the background can be a gradient or a picture.
    pub fn palette(&self, look: &Look) -> Palette {
        let mode = if self.on_dark { Mode::Dark } else { Mode::Light };
        let p = Palette::of(&Look { mode, ..look.clone() });
        let over = |amount: f32| with_alpha(self.text, amount);
        Palette {
            bg0: self.back,
            bg1: self.back,
            surface: self.back,
            surface_hi: over(0.10),
            surface_top: self.back,
            well: over(0.08),
            stroke: over(0.16),
            stroke_hi: over(0.28),
            text: self.text,
            text_strong: self.text,
            text_dim: self.dim,
            text_faint: mix(self.text, self.back, 0.5),
            accent: self.readable(p.accent),
            accent_soft: with_alpha(self.readable(p.accent), 0.22),
            accent_text: self.readable(p.accent_text),
            ok: self.readable(p.ok),
            warn: self.readable(p.warn),
            bad: self.readable(p.bad),
            info: self.readable(p.info),
            ..p
        }
    }
}

/// What a see-through window is taken to be in front of: mid-gray.
pub(super) const DESKTOP: [f32; 3] = [0.2; 3];

/// Linear luminance of a linear color.
fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

impl Skin {
    /// The background as one linear color: a gradient's average, or a
    /// picture's under its veil.  Where it is see-through, it counts as in
    /// front of a mid-gray desktop.  `picture` is the average of the picture,
    /// when it is shown.
    #[cfg(test)]
    pub fn background_average(&self, picture: Option<[f32; 3]>, dark_mode: bool) -> [f32; 3] {
        self.average_over(DESKTOP, picture, dark_mode)
    }

    /// The background as one linear color where it is in front of `behind`.
    fn average_over(&self, behind: [f32; 3], picture: Option<[f32; 3]>, dark_mode: bool) -> [f32; 3] {
        let bg = &self.background;
        let first = || bg.gradient.stops.first().copied().unwrap_or(Rgba8([255; 4])).linear();
        let [r, g, b, a] = match (bg.kind, picture) {
            (FillKind::Image, Some(picture)) => {
                let veil = if dark_mode { 0.0 } else { 1.0 };
                let [r, g, b] = picture.map(|c| c * (1.0 - bg.dim) + veil * bg.dim);
                [r, g, b, 1.0]
            }
            // Without its picture only the first color is there.
            (FillKind::Image | FillKind::Solid, _) => first(),
            _ => bg.gradient.average(),
        };
        let over = |color: f32, behind: f32| color * a + behind * (1.0 - a);
        [over(r, behind[0]), over(g, behind[1]), over(b, behind[2])]
    }

    /// Whether a background of luminance `lum` counts as dark.
    fn is_dark(lum: f32) -> bool {
        lum <= 0.3
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::color::{contrast_ratio, Swatches};
    use openvrx_brand::look::Corners;

    use super::*;
    use crate::skin::{Background, Basis, Gradient};

    fn look(mode: Mode) -> Look {
        Look { mode, ..Look::default() }
    }

    fn ink(skin: &Skin, mode: Mode) -> Ink {
        Ink::new(skin, &BackgroundCache::default(), &look(mode))
    }

    #[test]
    fn text_reads_well_on_every_stock_background() {
        for dark in [false, true] {
            let basis = Basis { swatches: Swatches::COASTAL, dark, corners: Corners::Soft };
            for (name, skin) in Skin::presets(&basis) {
                for mode in [Mode::Light, Mode::Dark] {
                    let ink = ink(&skin, mode);
                    let p = ink.palette(&look(mode));
                    let contrast = |color: Color32| contrast_ratio(rgb(color), rgb(ink.back));
                    for (what, color, least) in [
                        ("text", p.text, 4.5),
                        ("dim text", p.text_dim, 3.0),
                        ("accent", p.accent_text, 3.9),
                        ("ok", p.ok, 3.9),
                        ("warning", p.warn, 3.9),
                        ("error", p.bad, 3.9),
                    ] {
                        assert!(contrast(color) >= least, "{what} on {name} in {mode:?}: {:.2}", contrast(color));
                    }
                }
            }
        }
    }

    #[test]
    fn dark_backgrounds_get_light_text() {
        assert!(!ink(&Skin::default(), Mode::Light).on_dark);
        let night = Skin::stock(&Basis { swatches: Swatches::COASTAL, dark: true, corners: Corners::Soft });
        // Whatever the rest of the interface looks like.
        for mode in [Mode::Light, Mode::Dark] {
            assert!(ink(&night, mode).on_dark);
        }
        let own = Skin { text: Some(Rgba8([1, 2, 3, 255])), ..night };
        assert_eq!(ink(&own, Mode::Dark).text, Color32::from_rgb(1, 2, 3));
    }

    #[test]
    fn a_solid_background_is_its_first_color_only() {
        let stops = vec![Rgba8([255; 4]), Rgba8([0, 0, 0, 255])];
        let background = Background { kind: FillKind::Solid, gradient: Gradient { stops, ..Gradient::default() }, ..Background::default() };
        let skin = Skin { background, ..Skin::default() };
        assert_eq!(skin.background_average(None, false), [1.0; 3]);
    }

    #[test]
    fn pictures_count_as_they_are_seen() {
        let background = Background { kind: FillKind::Image, dim: 0.25, ..Background::default() };
        let skin = Skin { background, ..Skin::default() };
        let dark = |picture, dark_mode| Skin::is_dark(luminance(skin.background_average(picture, dark_mode)));
        // A bright picture under a light veil counts as light; a dark one
        // under a dark veil as dark.
        assert!(!dark(Some([0.8; 3]), false));
        assert!(dark(Some([0.05; 3]), true));
        // While there is no picture, the first color shows: the light "ice".
        assert!(!dark(None, true));
    }
}
