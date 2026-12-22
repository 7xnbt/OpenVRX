//! Brand colors.
//!
//! Everything derives from six base swatches (the "Coastal" palette by
//! default): the light and dark UI palettes, the app icon and the status
//! icon gradient.  Users can replace the swatches; derived text colors are
//! pushed until they meet WCAG contrast, so a custom palette stays readable.
//!
//! Free of any UI toolkit so the icon rasterizer, the SVG exporter and build
//! scripts can share it with the egui theme.

/// An sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

fn to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

impl Rgb {
    /// From `0xRRGGBB`.
    pub const fn hex(v: u32) -> Rgb {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// `#RRGGBB`.
    pub fn to_hex_string(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    /// Parse `#RRGGBB` or `RRGGBB`.
    pub fn parse_hex(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        // A number may have a sign, a color may not.
        if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(s, 16).ok().map(Rgb::hex)
    }

    /// Gamma-encoded channels in `0..1`.
    pub fn to_f32(self) -> [f32; 3] {
        [self.0 as f32 / 255.0, self.1 as f32 / 255.0, self.2 as f32 / 255.0]
    }

    /// Linear-light channels in `0..1`.
    pub fn to_linear(self) -> [f32; 3] {
        [to_linear(self.0), to_linear(self.1), to_linear(self.2)]
    }

    /// From linear-light channels.
    pub fn from_linear(c: [f32; 3]) -> Rgb {
        Rgb(from_linear(c[0]), from_linear(c[1]), from_linear(c[2]))
    }

    /// Blend toward `other` in linear light (physically correct mixing).
    pub fn lerp(self, other: Rgb, t: f32) -> Rgb {
        let (a, b) = (self.to_linear(), other.to_linear());
        let t = t.clamp(0.0, 1.0);
        Rgb::from_linear([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t])
    }

    /// Blend toward `other` in gamma space (perceptually even for tints).
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        Rgb(l(self.0, other.0), l(self.1, other.1), l(self.2, other.2))
    }

    /// Darken toward black by `t`.
    pub fn shade(self, t: f32) -> Rgb {
        self.mix(Rgb(0, 0, 0), t)
    }

    /// Lighten toward white by `t`.
    pub fn tint(self, t: f32) -> Rgb {
        self.mix(Rgb(255, 255, 255), t)
    }

    /// WCAG relative luminance.
    pub fn luminance(self) -> f32 {
        let [r, g, b] = self.to_linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
}

/// WCAG relative luminance of `c`.
pub fn relative_luminance(c: Rgb) -> f32 {
    c.luminance()
}

/// WCAG contrast ratio between two colors (1..21).
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f32 {
    let (la, lb) = (a.luminance(), b.luminance());
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Move `fg` toward black (on light backgrounds) or white (on dark ones)
/// until it reaches `ratio` against `bg`, keeping its hue as long as possible.
pub fn ensure_contrast(fg: Rgb, bg: Rgb, ratio: f32) -> Rgb {
    if contrast_ratio(fg, bg) >= ratio {
        return fg;
    }
    let toward_dark = bg.luminance() > 0.18;
    let mut c = fg;
    for step in 1..=50 {
        let t = step as f32 / 50.0;
        c = if toward_dark { fg.shade(t) } else { fg.tint(t) };
        if contrast_ratio(c, bg) >= ratio {
            break;
        }
    }
    c
}

/// The default palette.
pub mod coastal {
    use super::Rgb;
    /// Warm sand.
    pub const SAND: Rgb = Rgb::hex(0xE8D0A9);
    /// Driftwood taupe.
    pub const TAUPE: Rgb = Rgb::hex(0xB7AFA3);
    /// Sea-glass sage.
    pub const SAGE: Rgb = Rgb::hex(0xC1DAD6);
    /// Ice white.
    pub const ICE: Rgb = Rgb::hex(0xF5FAFA);
    /// Sky blue.
    pub const SKY: Rgb = Rgb::hex(0xACD1E9);
    /// Slate teal.
    pub const SLATE: Rgb = Rgb::hex(0x6D929B);
}

impl serde::Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex_string())
    }
}

impl<'de> serde::Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Rgb::parse_hex(&text).ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not a #RRGGBB color")))
    }
}

/// The six base colors everything else derives from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Swatches {
    /// Warm accent (gear, right hand).
    pub sand: Rgb,
    /// Neutral (borders, base stations).
    pub taupe: Rgb,
    /// Soft green-blue (surfaces, trackers).
    pub sage: Rgb,
    /// Lightest (backgrounds, glyph on the app icon).
    pub ice: Rgb,
    /// Light accent (highlights, left hand).
    pub sky: Rgb,
    /// Primary accent (buttons, selection, headset).
    pub slate: Rgb,
}

impl Swatches {
    /// The Coastal palette.
    pub const COASTAL: Swatches =
        Swatches { sand: coastal::SAND, taupe: coastal::TAUPE, sage: coastal::SAGE, ice: coastal::ICE, sky: coastal::SKY, slate: coastal::SLATE };

    /// Name/value pairs in palette order.
    pub fn named(&self) -> [(&'static str, Rgb); 6] {
        [("Sand", self.sand), ("Taupe", self.taupe), ("Sage", self.sage), ("Ice", self.ice), ("Sky", self.sky), ("Slate", self.slate)]
    }

    /// Mutable access in palette order.
    pub fn named_mut(&mut self) -> [(&'static str, &mut Rgb); 6] {
        [
            ("Sand", &mut self.sand),
            ("Taupe", &mut self.taupe),
            ("Sage", &mut self.sage),
            ("Ice", &mut self.ice),
            ("Sky", &mut self.sky),
            ("Slate", &mut self.slate),
        ]
    }
}

impl Default for Swatches {
    fn default() -> Self {
        Swatches::COASTAL
    }
}

/// Light or dark rendition of the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Ice backgrounds, slate text (the palette as given).
    #[default]
    Light,
    /// Deep slate backgrounds, ice text.
    Dark,
}

impl Mode {
    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            Mode::Light => "light",
            Mode::Dark => "dark",
        }
    }

    /// Parse a key.
    pub fn from_key(key: &str) -> Option<Mode> {
        match key {
            "light" => Some(Mode::Light),
            "dark" => Some(Mode::Dark),
            _ => None,
        }
    }
}

/// Fixed status hues, tuned to sit with the Coastal palette.
pub mod status {
    use super::Rgb;
    /// Healthy (sea green).
    pub const OK: Rgb = Rgb::hex(0x4FA585);
    /// Attention (amber sand).
    pub const WARN: Rgb = Rgb::hex(0xD69A3C);
    /// Failure (coral).
    pub const BAD: Rgb = Rgb::hex(0xD5615C);
    /// Information (deep sky).
    pub const INFO: Rgb = Rgb::hex(0x5C9CC8);
}

/// Colors of the app icon for a set of swatches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconColors {
    /// Tile gradient, top-left.
    pub tile_a: Rgb,
    /// Tile gradient, bottom-right.
    pub tile_b: Rgb,
    /// Headset glyph.
    pub glyph: Rgb,
    /// Gear.
    pub gear: Rgb,
}

impl IconColors {
    /// Icon colors derived from `s`.
    pub fn from_swatches(s: &Swatches) -> Self {
        IconColors { tile_a: s.slate.mix(s.sky, 0.4), tile_b: s.slate.shade(0.22), glyph: s.ice, gear: s.sand }
    }
}

impl Default for IconColors {
    fn default() -> Self {
        IconColors::from_swatches(&Swatches::COASTAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let c = Rgb::parse_hex("#6D929B").unwrap();
        assert_eq!(c, coastal::SLATE);
        assert_eq!(c.to_hex_string(), "#6D929B");
        assert!(Rgb::parse_hex("12345").is_none());
    }

    #[test]
    fn contrast_is_enforced_on_light_and_dark() {
        let bg = coastal::ICE;
        let fixed = ensure_contrast(coastal::SKY, bg, 4.5);
        assert!(contrast_ratio(fixed, bg) >= 4.5);
        let dark_bg = coastal::SLATE.shade(0.8);
        let fixed = ensure_contrast(coastal::SLATE, dark_bg, 4.5);
        assert!(contrast_ratio(fixed, dark_bg) >= 4.5);
    }

    #[test]
    fn blends_hit_their_endpoints() {
        assert_eq!(coastal::SAND.lerp(coastal::SKY, 0.0), coastal::SAND);
        assert_eq!(coastal::SAND.lerp(coastal::SKY, 1.0), coastal::SKY);
        assert_eq!(coastal::SAND.mix(coastal::SKY, 1.0), coastal::SKY);
        assert!(contrast_ratio(Rgb(0, 0, 0), Rgb(255, 255, 255)) > 20.9);
    }
}
