//! Colors with an opacity, and gradients of them that can move: what the
//! status window's background, the logo and the device icons are filled with.

use egui::Color32;
use serde::{Deserialize, Serialize};

use crate::color::{Rgb, Swatches};

/// A color with alpha, stored as `#RRGGBB` or `#RRGGBBAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba8(pub [u8; 4]);

impl Rgba8 {
    /// Opaque color from a palette swatch.
    pub const fn rgb(c: Rgb) -> Rgba8 {
        Rgba8([c.0, c.1, c.2, 255])
    }

    /// Same color with alpha `a` (0..1).
    pub fn alpha(self, a: f32) -> Rgba8 {
        Rgba8([self.0[0], self.0[1], self.0[2], (a.clamp(0.0, 1.0) * 255.0).round() as u8])
    }

    /// As an egui color.
    pub fn color32(self) -> Color32 {
        Color32::from_rgba_unmultiplied(self.0[0], self.0[1], self.0[2], self.0[3])
    }

    /// The RGB part.
    pub fn rgb_part(self) -> Rgb {
        Rgb(self.0[0], self.0[1], self.0[2])
    }

    /// `#RRGGBB` when opaque, else `#RRGGBBAA`.
    pub fn to_hex(self) -> String {
        let [r, g, b, a] = self.0;
        if a == 255 {
            format!("#{r:02X}{g:02X}{b:02X}")
        } else {
            format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
        }
    }

    /// Parse `#RRGGBB` / `#RRGGBBAA` (the `#` is optional).
    pub fn parse(text: &str) -> Option<Rgba8> {
        let t = text.trim().trim_start_matches('#');
        let byte = |i: usize| u8::from_str_radix(t.get(i..i + 2)?, 16).ok();
        match t.len() {
            6 => Some(Rgba8([byte(0)?, byte(2)?, byte(4)?, 255])),
            8 => Some(Rgba8([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
            _ => None,
        }
    }

    /// Linear-light channels in `0..1`, and the opacity.
    pub fn linear(self) -> [f32; 4] {
        let l = |c: u8| {
            let c = c as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        [l(self.0[0]), l(self.0[1]), l(self.0[2]), self.0[3] as f32 / 255.0]
    }
}

/// From linear-light channels in `0..1` and an opacity.
pub fn from_linear(c: [f32; 4]) -> Color32 {
    let g = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0).round() as u8
    };
    Color32::from_rgba_unmultiplied(g(c[0]), g(c[1]), g(c[2]), (c[3].clamp(0.0, 1.0) * 255.0).round() as u8)
}

impl Serialize for Rgba8 {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgba8 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Rgba8::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not a #RRGGBB or #RRGGBBAA color")))
    }
}

/// Up to four colors with an angle and optional motion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gradient {
    /// Color stops, evenly spaced (1 to 4).
    pub stops: Vec<Rgba8>,
    /// Direction in degrees: 0 = left to right, 90 = top to bottom.
    pub angle: f32,
    /// Let the colors flow along the gradient.
    pub animate: bool,
    /// Flow speed (1 = one cycle every 8 seconds).
    pub speed: f32,
}

impl Default for Gradient {
    fn default() -> Self {
        Gradient { stops: vec![Rgba8::rgb(Swatches::COASTAL.ice), Rgba8::rgb(Swatches::COASTAL.sage)], angle: 120.0, animate: false, speed: 1.0 }
    }
}

impl Gradient {
    /// Put what a hand-edited file may have wrong into its range.
    pub fn sanitize(&mut self) {
        if self.stops.is_empty() {
            self.stops = Gradient::default().stops;
        }
        self.stops.truncate(4);
        self.angle = if self.angle.is_finite() { self.angle.rem_euclid(360.0) } else { 0.0 };
        self.speed = if self.speed.is_finite() { self.speed.clamp(0.05, 4.0) } else { 1.0 };
    }

    /// Color at `s` in `0..1`, interpolated in linear light.
    pub fn sample(&self, s: f32) -> [f32; 4] {
        let n = self.stops.len();
        if n == 0 {
            return [0.0, 0.0, 0.0, 0.0];
        }
        if n == 1 {
            return self.stops[0].linear();
        }
        let x = s.clamp(0.0, 1.0) * (n - 1) as f32;
        let i = (x.floor() as usize).min(n - 2);
        let f = x - i as f32;
        let (a, b) = (self.stops[i].linear(), self.stops[i + 1].linear());
        [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f, a[3] + (b[3] - a[3]) * f]
    }

    /// Flow phase at time `t` (0 when not animated).
    pub fn phase(&self, t: f64) -> f32 {
        if self.animate {
            ((t * self.speed as f64 / 8.0).rem_euclid(1.0)) as f32
        } else {
            0.0
        }
    }

    /// Map a position `u` (0..1 across the shape) to a gradient position,
    /// applying the flow: a mirrored wave so the motion never jumps.
    pub fn flow(&self, u: f32, phase: f32) -> f32 {
        if !self.animate {
            return u.clamp(0.0, 1.0);
        }
        let x = (u.clamp(0.0, 1.0) * 0.5 + phase).rem_euclid(1.0);
        1.0 - (1.0 - 2.0 * x).abs()
    }

    /// The color for a point `p` in a unit square (y down), for logo fills.
    pub fn at_unit(&self, p: [f32; 2], phase: f32) -> Color32 {
        from_linear(self.sample(self.flow(self.along()(p), phase)))
    }

    /// The colors along the gradient at time `t`, from one end to the other,
    /// for coloring many pixels quickly.
    pub fn ramp(&self, t: f64) -> Vec<Color32> {
        const LEN: usize = 128;
        let phase = self.phase(t);
        (0..LEN).map(|i| from_linear(self.sample(self.flow(i as f32 / (LEN - 1) as f32, phase)))).collect()
    }

    /// Gives how far along the gradient a point of a unit square (y down) is.
    pub fn along(&self) -> impl Fn([f32; 2]) -> f32 {
        let (s, c) = self.angle.to_radians().sin_cos();
        let length = (c.abs() + s.abs()).max(1e-3);
        move |p| 0.5 + ((p[0] - 0.5) * c + (p[1] - 0.5) * s) / length
    }

    /// Average color (for picking readable text).
    pub fn average(&self) -> [f32; 4] {
        let mut acc = [0.0; 4];
        for i in 0..16 {
            let c = self.sample(i as f32 / 15.0);
            for k in 0..4 {
                acc[k] += c[k] / 16.0;
            }
        }
        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip() {
        assert_eq!(Rgba8::parse("#E8D0A9"), Some(Rgba8([0xE8, 0xD0, 0xA9, 255])));
        assert_eq!(Rgba8::parse("6d929b80"), Some(Rgba8([0x6D, 0x92, 0x9B, 0x80])));
        assert_eq!(Rgba8([1, 2, 3, 255]).to_hex(), "#010203");
        assert_eq!(Rgba8([1, 2, 3, 4]).to_hex(), "#01020304");
        assert!(Rgba8::parse("#12345").is_none());
    }

    #[test]
    fn gradient_ends_and_flow() {
        let g = Gradient { stops: vec![Rgba8([0, 0, 0, 255]), Rgba8([255, 255, 255, 255])], angle: 0.0, animate: false, speed: 1.0 };
        assert!(g.sample(0.0)[0] < 1e-4 && g.sample(1.0)[0] > 0.999);
        assert_eq!(g.flow(0.3, 0.0), 0.3);
        let moving = Gradient { animate: true, ..g };
        // The wave is continuous across the phase wrap.
        let a = moving.flow(0.7, 0.999);
        let b = moving.flow(0.7, 0.0);
        assert!((a - b).abs() < 0.01, "{a} vs {b}");
    }

    #[test]
    fn a_ramp_is_the_gradient_seen_along_its_direction() {
        let g = Gradient { stops: vec![Rgba8([255, 0, 0, 255]), Rgba8([0, 0, 255, 255])], angle: 90.0, animate: false, speed: 1.0 };
        let ramp = g.ramp(0.0);
        assert_eq!((ramp[0], ramp[ramp.len() - 1]), (Color32::from_rgb(255, 0, 0), Color32::from_rgb(0, 0, 255)));
        // Straight down: the top is the start, the bottom the end.
        let along = g.along();
        assert!(along([0.3, 0.0]).abs() < 1e-5 && (along([0.9, 1.0]) - 1.0).abs() < 1e-5);
        let moving = Gradient { animate: true, ..g };
        assert_ne!(moving.ramp(0.0), moving.ramp(1.0));
    }
}
