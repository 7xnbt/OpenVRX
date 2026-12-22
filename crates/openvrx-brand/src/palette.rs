//! The colors an interface is drawn with, worked out from a [`Look`].

use egui::Color32;

use crate::color::{contrast_ratio, ensure_contrast, Mode, Rgb, Swatches};
use crate::look::Look;

/// Convert a brand color.
pub const fn c(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

/// Convert back to a brand color (alpha dropped).
pub fn rgb(c: Color32) -> Rgb {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Rgb(r, g, b)
}

/// Gamma-space blend of two colors (alpha included).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// The color at `alpha` opacity (`0..1`).
pub fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha.clamp(0.0, 1.0))
}

/// Semantic tone of a status element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Plain, no status.
    Neutral,
    /// The accent.
    Accent,
    /// Healthy.
    Ok,
    /// Needs attention.
    Warn,
    /// Failed.
    Bad,
    /// Informational.
    Info,
}

/// Every color the UI uses, resolved for a look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// The swatches these colors were built from.
    pub swatches: Swatches,
    /// Light or dark.
    pub mode: Mode,
    /// Window background.
    pub bg0: Color32,
    /// Sidebars and title areas.
    pub bg1: Color32,
    /// Cards.
    pub surface: Color32,
    /// Raised elements, hovered rows.
    pub surface_hi: Color32,
    /// Inputs, buttons, tracks.
    pub surface_top: Color32,
    /// Recessed wells.
    pub well: Color32,
    /// Hairlines.
    pub stroke: Color32,
    /// Interactive borders.
    pub stroke_hi: Color32,
    /// Body text.
    pub text: Color32,
    /// Titles and values.
    pub text_strong: Color32,
    /// Secondary text.
    pub text_dim: Color32,
    /// Tertiary text.
    pub text_faint: Color32,
    /// Accent fill (buttons, toggles, selection markers).
    pub accent: Color32,
    /// Hovered accent fill.
    pub accent_bright: Color32,
    /// Pressed accent fill.
    pub accent_deep: Color32,
    /// Text on accent fills.
    pub accent_ink: Color32,
    /// Accent tinted into the card surface (selection backgrounds).
    pub accent_soft: Color32,
    /// Accent used as text (links), readable on `surface`.
    pub accent_text: Color32,
    /// Second accent (warm), for highlights.
    pub warm: Color32,
    /// Healthy.
    pub ok: Color32,
    /// Attention.
    pub warn: Color32,
    /// Failure.
    pub bad: Color32,
    /// Information.
    pub info: Color32,
    /// Headset role color.
    pub hmd: Color32,
    /// Left hand role color.
    pub left: Color32,
    /// Right hand role color.
    pub right: Color32,
    /// Tracker role color.
    pub tracker: Color32,
    /// Base station role color.
    pub station: Color32,
    /// Shadow color.
    pub shadow: Color32,
}

/// Least contrast of text with what is behind it.
const READABLE: f32 = 4.6;
/// Least contrast of the status colors, which mark things and color short,
/// heavy text.
const MARK: f32 = 3.0;
/// Least contrast of larger colored things: buttons, device colors.
const VISIBLE: f32 = 2.2;

impl Palette {
    /// The stock look's palette for `swatches` in `mode`.
    pub fn new(swatches: Swatches, mode: Mode) -> Self {
        Palette::of(&Look { swatches, mode, ..Look::default() })
    }

    /// The palette of a look.
    ///
    /// Colors the user picked are darkened or lightened where they would be
    /// hard to see, so any choice stays usable in light and dark.
    pub fn of(look: &Look) -> Self {
        let palette = Self::from_swatches(look);
        if look.night && look.mode == Mode::Dark {
            palette.at_night(look)
        } else if let Some(hue) = hue(&look.swatches).filter(|_| look.hued) {
            palette.with_hue(hue, look.mode)
        } else {
            palette
        }
    }

    /// The same with surfaces that clearly have the hue `tone`.  What is
    /// written on them is made strong enough for that.
    fn with_hue(self, tone: Rgb, mode: Mode) -> Self {
        // Channels of a dark surface are at most this bright; a light one has
        // this much of the hue.
        let dark = |most: f32| tone.shade(1.0 - most / 255.0);
        let light = |part: f32| Rgb(255, 255, 255).mix(tone, part);
        let (bg0, bg1, surface, surface_hi, surface_top, well, stroke, stroke_hi) = match mode {
            Mode::Dark => (dark(42.0), dark(32.0), dark(56.0), dark(66.0), dark(88.0), dark(27.0), dark(76.0), dark(118.0)),
            Mode::Light => {
                (light(0.17), light(0.24), light(0.07), light(0.11), light(0.14), light(0.3), light(0.36), light(0.75).shade(0.12))
            }
        };
        let backs = [bg0, surface, surface_hi];
        let strong = |color: Color32, least: f32| c(backs.iter().fold(rgb(color), |color, back| ensure_contrast(color, *back, least)));
        Palette {
            bg0: c(bg0),
            bg1: c(bg1),
            surface: c(surface),
            surface_hi: c(surface_hi),
            surface_top: c(surface_top),
            well: c(well),
            stroke: c(stroke),
            stroke_hi: c(stroke_hi),
            text_dim: strong(self.text_dim, READABLE),
            text_faint: strong(self.text_faint, MARK),
            accent_soft: c(surface.mix(rgb(self.accent), 0.22)),
            accent_text: strong(self.accent_text, READABLE),
            ..self
        }
    }

    /// The same with neutral surfaces close to black.  The accent is the
    /// look's own if it has one or has swatches of its own, else a clear
    /// blue; the colors of states and of hands stay.
    fn at_night(self, look: &Look) -> Self {
        let surface = Rgb::hex(0x171D25);
        let ink = Rgb::hex(0x0E141B);
        let light = Rgb::hex(0xFFFFFF);
        let own = look.accent.or_else(|| (look.swatches != Swatches::default()).then_some(look.swatches.sky));
        let accent = own.map_or(Rgb::hex(0x1A9FFF), |a| ensure_contrast(a, surface, VISIBLE));
        Palette {
            bg0: c(ink),
            bg1: c(Rgb::hex(0x0A0F14)),
            surface: c(surface),
            surface_hi: c(Rgb::hex(0x23262E)),
            surface_top: c(Rgb::hex(0x343A45)),
            well: c(Rgb::hex(0x0A0E13)),
            stroke: c(Rgb::hex(0x232A33)),
            stroke_hi: c(Rgb::hex(0x3D4450)),
            text: c(Rgb::hex(0xDCDEDF)),
            text_strong: c(light),
            text_dim: c(Rgb::hex(0x8F969E)),
            text_faint: c(Rgb::hex(0x67707B)),
            accent: c(accent),
            accent_bright: c(accent.tint(0.18)),
            accent_deep: c(accent.shade(0.18)),
            accent_ink: c(ink_on(accent, light, ink, true)),
            accent_soft: c(surface.mix(accent, 0.22)),
            accent_text: c(ensure_contrast(accent, surface, READABLE)),
            shadow: Color32::from_black_alpha(150),
            ..self
        }
    }

    fn from_swatches(look: &Look) -> Self {
        let (swatches, mode) = (look.swatches, look.mode);
        let (s, status, roles) = (swatches, look.status_colors, look.role_colors);
        match mode {
            Mode::Light => {
                let surface = Rgb(255, 255, 255).mix(s.ice, 0.35);
                let ink = s.slate.shade(0.66);
                let visible = |x: Rgb| ensure_contrast(x, surface, VISIBLE);
                let status_on = |x: Rgb| c(ensure_contrast(x, surface, MARK));
                let accent = look.accent.map_or(s.slate.shade(0.1), visible);
                Palette {
                    swatches,
                    mode,
                    bg0: c(s.ice),
                    bg1: c(s.ice.mix(s.sage, 0.18)),
                    surface: c(surface),
                    surface_hi: c(surface.mix(s.sage, 0.2)),
                    surface_top: c(Rgb(255, 255, 255).mix(s.sage, 0.16)),
                    well: c(s.ice.mix(s.taupe, 0.16)),
                    stroke: c(s.ice.mix(s.taupe, 0.32)),
                    stroke_hi: c(s.ice.mix(s.slate, 0.42)),
                    text: c(ink),
                    text_strong: c(s.slate.shade(0.78)),
                    text_dim: c(ensure_contrast(s.slate.shade(0.38), surface, READABLE)),
                    text_faint: c(ensure_contrast(s.taupe.shade(0.3), surface, MARK)),
                    accent: c(accent),
                    accent_bright: c(accent.shade(0.1)),
                    accent_deep: c(accent.shade(0.22)),
                    accent_ink: c(ink_on(accent, s.ice, ink, look.accent.is_some())),
                    accent_soft: c(look.accent.map_or(surface.mix(s.sky, 0.42), |a| surface.mix(a, 0.2))),
                    accent_text: c(ensure_contrast(look.accent.unwrap_or(s.slate), surface, READABLE)),
                    warm: c(s.sand.shade(0.18)),
                    ok: status_on(status.ok),
                    warn: status_on(status.warn),
                    bad: status_on(status.bad),
                    info: status_on(status.info),
                    hmd: c(roles.headset.map_or(s.slate, visible)),
                    left: c(visible(roles.left.unwrap_or(s.sky.shade(0.2)))),
                    right: c(visible(roles.right.unwrap_or(s.sand.shade(0.25)))),
                    tracker: c(visible(roles.tracker.unwrap_or(s.sage.shade(0.35)))),
                    station: c(visible(roles.station.unwrap_or(s.taupe.shade(0.15)))),
                    shadow: Color32::from_rgba_unmultiplied(ink.0, ink.1, ink.2, 46),
                }
            }
            Mode::Dark => {
                let surface = s.slate.shade(0.75);
                let visible = |x: Rgb| ensure_contrast(x, surface, VISIBLE);
                let status_on = |x: Rgb| c(ensure_contrast(x.tint(0.1), surface, MARK));
                let accent = look.accent.map_or(s.sky, visible);
                Palette {
                    swatches,
                    mode,
                    bg0: c(s.slate.shade(0.83)),
                    bg1: c(s.slate.shade(0.87)),
                    surface: c(surface),
                    surface_hi: c(s.slate.shade(0.69)),
                    surface_top: c(s.slate.shade(0.64)),
                    well: c(s.slate.shade(0.88)),
                    stroke: c(s.slate.shade(0.6)),
                    stroke_hi: c(s.slate.shade(0.42)),
                    text: c(s.ice.shade(0.06)),
                    text_strong: c(s.ice),
                    text_dim: c(ensure_contrast(s.sage.shade(0.22), surface, READABLE)),
                    text_faint: c(ensure_contrast(s.taupe.shade(0.35), surface, MARK)),
                    accent: c(accent),
                    accent_bright: c(accent.tint(0.15)),
                    accent_deep: c(accent.shade(0.15)),
                    accent_ink: c(ink_on(accent, s.ice, s.slate.shade(0.8), look.accent.is_some())),
                    accent_soft: c(surface.mix(look.accent.unwrap_or(s.sky), 0.2)),
                    accent_text: c(ensure_contrast(look.accent.unwrap_or(s.sky), surface, READABLE)),
                    warm: c(s.sand),
                    ok: status_on(status.ok),
                    warn: status_on(status.warn),
                    bad: status_on(status.bad),
                    info: status_on(status.info),
                    hmd: c(roles.headset.map_or(s.sky, visible)),
                    left: c(roles.left.map_or(s.sky.mix(s.ice, 0.2), visible)),
                    right: c(roles.right.map_or(s.sand, visible)),
                    tracker: c(roles.tracker.map_or(s.sage, visible)),
                    station: c(roles.station.map_or(s.taupe, visible)),
                    shadow: Color32::from_black_alpha(120),
                }
            }
        }
    }

    /// Foreground color of a tone.
    pub fn tone(&self, tone: Tone) -> Color32 {
        match tone {
            Tone::Neutral => self.text_dim,
            Tone::Accent => self.accent_text,
            Tone::Ok => self.ok,
            Tone::Warn => self.warn,
            Tone::Bad => self.bad,
            Tone::Info => self.info,
        }
    }

    /// `color` tinted into the card surface by `amount` (for soft badges).
    pub fn tint(&self, color: Color32, amount: f32) -> Color32 {
        mix(self.surface, color, amount)
    }

    /// Whether this is the light rendition.
    pub fn is_light(&self) -> bool {
        self.mode == Mode::Light
    }
}

impl Default for Palette {
    fn default() -> Self {
        Palette::of(&Look::default())
    }
}

/// The hue that swatches have in common, as its brightest color, or `None` if
/// they are grays.
pub(crate) fn hue(swatches: &Swatches) -> Option<Rgb> {
    // As bright as it can be.
    let full = |Rgb(r, g, b): Rgb| {
        let most = f32::from(r.max(g).max(b)).max(1.0);
        [r, g, b].map(|channel| f32::from(channel) / most)
    };
    let saturation = |color: [f32; 3]| 1.0 - color.into_iter().fold(1.0, f32::min);
    let slate = full(swatches.slate);
    if saturation(slate) < 0.05 {
        return None;
    }
    let sky = full(swatches.sky);
    let both = [0, 1, 2].map(|channel| (slate[channel] + sky[channel]) / 2.0);
    let own = saturation(both).max(0.01);
    // Pale swatches still show, and strong ones don't shout.
    let part = (own * 1.5).min(0.55) / own;
    let [r, g, b] = both.map(|channel| ((1.0 - (1.0 - channel) * part) * 255.0).round() as u8);
    Some(Rgb(r, g, b))
}

/// Text on an accent fill: whichever of `light` and `dark` reads better.  On
/// an accent the user picked neither may do; then it goes to black or white.
fn ink_on(accent: Rgb, light: Rgb, dark: Rgb, picked: bool) -> Rgb {
    let better = if contrast_ratio(light, accent) >= contrast_ratio(dark, accent) { light } else { dark };
    if picked {
        ensure_contrast(better, accent, 4.5)
    } else {
        better
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{RoleColors, StatusColors};

    #[test]
    fn at_night_text_can_be_read_whatever_the_accent() {
        for accent in [None, Some(Rgb::hex(0x101010)), Some(Rgb::hex(0xFFE000)), Some(Rgb::hex(0x7A1FFF))] {
            let look = Look { mode: Mode::Dark, night: true, accent, ..Look::default() };
            let p = Palette::of(&look);
            for (text, behind) in [(p.text, p.surface), (p.text_dim, p.surface), (p.text_dim, p.bg0), (p.accent_text, p.surface), (p.accent_ink, p.accent)] {
                assert!(contrast_ratio(rgb(text), rgb(behind)) >= 4.5, "{text:?} on {behind:?} with {accent:?}");
            }
            // Only dark looks have a night.
            let day = Look { mode: Mode::Light, ..look };
            assert_eq!(Palette::of(&day), Palette::of(&Look { night: false, ..day.clone() }));
        }
    }

    #[test]
    fn at_night_the_accent_is_the_theme_s_and_the_stock_one_stays_blue() {
        let night = |swatches| rgb(Palette::of(&Look { swatches, mode: Mode::Dark, night: true, ..Look::default() }).accent);
        assert_eq!(night(Swatches::COASTAL), Rgb::hex(0x1A9FFF));
        let sky = Rgb::hex(0xEFA37A);
        assert_eq!(night(Swatches { sky, ..Swatches::COASTAL }), sky);
    }

    /// The stock look may only change on purpose.
    #[test]
    fn the_stock_colors_are_these() {
        type Entry = (&'static str, fn(&Palette) -> Color32, u32);
        let check = |mode, expected: &[Entry]| {
            let p = Palette::new(Swatches::COASTAL, mode);
            assert_eq!(p, Palette::of(&Look { mode, ..Look::default() }));
            for (name, of, hex) in expected {
                assert_eq!(rgb(of(&p)), Rgb::hex(*hex), "{name} in {mode:?}");
            }
        };
        check(
            Mode::Light,
            &[
                ("bg0", |p| p.bg0, 0xF5FAFA),
                ("bg1", |p| p.bg1, 0xECF4F4),
                ("surface", |p| p.surface, 0xFCFDFD),
                ("surface_hi", |p| p.surface_hi, 0xF0F6F5),
                ("surface_top", |p| p.surface_top, 0xF5F9F8),
                ("well", |p| p.well, 0xEBEEEC),
                ("stroke", |p| p.stroke, 0xE1E2DE),
                ("stroke_hi", |p| p.stroke_hi, 0xBCCED2),
                ("text", |p| p.text, 0x253235),
                ("text_strong", |p| p.text_strong, 0x182022),
                ("text_dim", |p| p.text_dim, 0x445B60),
                ("text_faint", |p| p.text_faint, 0x807B72),
                ("accent", |p| p.accent, 0x62838C),
                ("accent_bright", |p| p.accent_bright, 0x58767E),
                ("accent_deep", |p| p.accent_deep, 0x4C666D),
                ("accent_ink", |p| p.accent_ink, 0xF5FAFA),
                ("accent_soft", |p| p.accent_soft, 0xDAEBF5),
                ("accent_text", |p| p.accent_text, 0x59787F),
                ("warm", |p| p.warm, 0xBEAB8B),
                ("ok", |p| p.ok, 0x4DA282),
                ("warn", |p| p.warn, 0xBC8835),
                ("bad", |p| p.bad, 0xD5615C),
                ("info", |p| p.info, 0x5A99C4),
                ("hmd", |p| p.hmd, 0x6D929B),
                ("left", |p| p.left, 0x8AA7BA),
                ("right", |p| p.right, 0xAE9C7F),
                ("tracker", |p| p.tracker, 0x7D8E8B),
                ("station", |p| p.station, 0x9C958B),
            ],
        );
        check(
            Mode::Dark,
            &[
                ("bg0", |p| p.bg0, 0x13191A),
                ("bg1", |p| p.bg1, 0x0E1314),
                ("surface", |p| p.surface, 0x1B2527),
                ("surface_hi", |p| p.surface_hi, 0x222D30),
                ("surface_top", |p| p.surface_top, 0x273538),
                ("well", |p| p.well, 0x0D1213),
                ("stroke", |p| p.stroke, 0x2C3A3E),
                ("stroke_hi", |p| p.stroke_hi, 0x3F555A),
                ("text", |p| p.text, 0xE6EBEB),
                ("text_strong", |p| p.text_strong, 0xF5FAFA),
                ("text_dim", |p| p.text_dim, 0x97AAA7),
                ("text_faint", |p| p.text_faint, 0x77726A),
                ("accent", |p| p.accent, 0xACD1E9),
                ("accent_bright", |p| p.accent_bright, 0xB8D8EC),
                ("accent_deep", |p| p.accent_deep, 0x92B2C6),
                ("accent_ink", |p| p.accent_ink, 0x161D1F),
                ("accent_soft", |p| p.accent_soft, 0x38474E),
                ("accent_text", |p| p.accent_text, 0xACD1E9),
                ("warm", |p| p.warm, 0xE8D0A9),
                ("ok", |p| p.ok, 0x61AE91),
                ("warn", |p| p.warn, 0xDAA450),
                ("bad", |p| p.bad, 0xD9716C),
                ("info", |p| p.info, 0x6CA6CE),
                ("hmd", |p| p.hmd, 0xACD1E9),
                ("left", |p| p.left, 0xBBD9EC),
                ("right", |p| p.right, 0xE8D0A9),
                ("tracker", |p| p.tracker, 0xC1DAD6),
                ("station", |p| p.station, 0xB7AFA3),
            ],
        );
    }

    /// Some of every kind of color: the corners and middles of the RGB cube.
    fn samples() -> impl Iterator<Item = Rgb> {
        const LEVELS: [u8; 5] = [0, 64, 128, 200, 255];
        LEVELS.into_iter().flat_map(|r| LEVELS.into_iter().flat_map(move |g| LEVELS.into_iter().map(move |b| Rgb(r, g, b))))
    }

    #[test]
    fn every_accent_stays_usable() {
        for mode in [Mode::Light, Mode::Dark] {
            for accent in samples() {
                let p = Palette::of(&Look { mode, accent: Some(accent), ..Look::default() });
                let contrast = |a: Color32, b: Color32| contrast_ratio(rgb(a), rgb(b));
                assert!(contrast(p.accent, p.surface) >= 2.19, "{accent:?} in {mode:?} can't be seen");
                assert!(contrast(p.accent_ink, p.accent) >= 4.4, "text on {accent:?} in {mode:?} can't be read");
                assert!(contrast(p.accent_text, p.surface) >= 4.5, "links in {accent:?} in {mode:?} can't be read");
                assert!(contrast(p.text_strong, p.accent_soft) >= 7.0, "selected text on {accent:?} in {mode:?} can't be read");
            }
        }
    }

    #[test]
    fn device_colors_are_the_ones_chosen() {
        let role_colors = RoleColors { left: Some(Rgb(200, 40, 40)), station: Some(Rgb(90, 90, 200)), ..RoleColors::default() };
        let stock = Palette::default();
        let p = Palette::of(&Look { role_colors, ..Look::default() });
        assert_eq!((rgb(p.left), rgb(p.station)), (Rgb(200, 40, 40), Rgb(90, 90, 200)));
        assert_eq!((p.right, p.tracker, p.hmd), (stock.right, stock.tracker, stock.hmd));
        // Nothing is invisible: white on white and black on black are moved.
        for (mode, hidden) in [(Mode::Light, Rgb(255, 255, 255)), (Mode::Dark, Rgb(0, 0, 0))] {
            let all = RoleColors { headset: Some(hidden), left: Some(hidden), right: Some(hidden), tracker: Some(hidden), station: Some(hidden) };
            let p = Palette::of(&Look { mode, role_colors: all, ..Look::default() });
            for color in [p.hmd, p.left, p.right, p.tracker, p.station] {
                assert!(contrast_ratio(rgb(color), rgb(p.surface)) >= 2.19);
            }
        }
    }

    /// The color as people see it who lack one kind of cone cells, in linear
    /// light.  The matrices are from Machado, Oliveira and Fernandes, "A
    /// physiologically-based model for simulation of color vision deficiency"
    /// (2009), for full severity; the first one is normal vision.
    const VISION: [(&str, [[f32; 3]; 3]); 4] = [
        ("normal", [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
        ("protanopia", [[0.152_286, 1.052_583, -0.204_868], [0.114_503, 0.786_281, 0.099_216], [-0.003_882, -0.048_116, 1.051_998]]),
        ("deuteranopia", [[0.367_322, 0.860_646, -0.227_968], [0.280_085, 0.672_501, 0.047_413], [-0.011_820, 0.042_940, 0.968_881]]),
        ("tritanopia", [[1.255_528, -0.076_749, -0.178_779], [-0.078_411, 0.930_809, 0.147_602], [0.004_733, 0.691_367, 0.303_900]]),
    ];

    /// CIE L*a*b* of a color seen through one of [`VISION`]'s matrices.
    fn seen(color: Color32, matrix: &[[f32; 3]; 3]) -> [f32; 3] {
        let light = rgb(color).to_linear();
        let [r, g, b] = matrix.map(|row| row.iter().zip(light).map(|(k, v)| k * v).sum::<f32>().clamp(0.0, 1.0));
        let f = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
        let x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.950_47);
        let y = f(0.2126 * r + 0.7152 * g + 0.0722 * b);
        let z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.088_83);
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    /// The smallest distance between two of a set's colors as they are
    /// shown, over light and dark and every kind of color vision.
    fn closest_pair(status_colors: StatusColors) -> f32 {
        let mut closest = f32::INFINITY;
        for mode in [Mode::Light, Mode::Dark] {
            let p = Palette::of(&Look { mode, status_colors, ..Look::default() });
            for (_, matrix) in &VISION {
                let colors = [p.ok, p.warn, p.bad, p.info].map(|color| seen(color, matrix));
                for (i, a) in colors.iter().enumerate() {
                    for b in &colors[i + 1..] {
                        closest = closest.min(a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt());
                    }
                }
            }
        }
        closest
    }

    #[test]
    fn the_safe_status_colors_can_be_told_apart_by_everybody() {
        // About 2 is the smallest difference one can see side by side; 25 is
        // clear for two dots in different windows.
        let safe = closest_pair(StatusColors::COLOR_BLIND_SAFE);
        assert!(safe > 25.0, "{safe}");
        // The reason there is a second set.
        let standard = closest_pair(StatusColors::STANDARD);
        assert!(standard < 10.0, "{standard}");
    }
}
