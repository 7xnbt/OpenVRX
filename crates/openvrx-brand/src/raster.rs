//! Software rasterizer for the app icon, the bare logo and the logo masks.
//!
//! Shapes are evaluated as signed distance fields and anti-aliased with a
//! one-pixel coverage ramp, so every size is rendered from the vector
//! geometry instead of being scaled from a bitmap.

use crate::color::{IconColors, Rgb};
use crate::logo::{LogoField, LogoPose, LogoShape, Point};

/// What to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconStyle {
    /// Colors.
    pub colors: IconColors,
    /// Draw the rounded tile behind the logo.
    pub tile: bool,
    /// Size of the logo's unit square relative to the tile (or the canvas
    /// when there is no tile).
    pub logo_scale: f32,
    /// Proportions.
    pub shape: LogoShape,
    /// Animated state.
    pub pose: LogoPose,
    /// Opacity of the logo (`0..1`).
    pub opacity: f32,
}

impl IconStyle {
    /// The application icon at `size` pixels: tile plus logo, switching to
    /// the bolder [`LogoShape::SMALL`] where fine detail would blur away.
    pub fn app_icon(size: u32, colors: IconColors) -> Self {
        IconStyle {
            colors,
            tile: true,
            logo_scale: if size <= 24 {
                0.98
            } else if size <= 40 {
                0.92
            } else {
                0.84
            },
            shape: LogoShape::for_size(size as f32),
            pose: LogoPose::LIT,
            opacity: 1.0,
        }
    }

    /// The logo alone on a transparent background, headset in `glyph`.
    pub fn logo(size: u32, colors: IconColors) -> Self {
        IconStyle { colors, tile: false, logo_scale: 1.0, shape: LogoShape::for_size(size as f32), pose: LogoPose::REST, opacity: 1.0 }
    }
}

/// A rendered image: straight (unpremultiplied) RGBA8, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl Image {
    /// A transparent image.
    pub fn new(width: u32, height: u32) -> Self {
        Image { width, height, rgba: vec![0; (width * height * 4) as usize] }
    }

    /// RGBA of one pixel.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

/// Render a square image of `size` pixels.
pub fn render(size: u32, style: &IconStyle) -> Image {
    let s = size as f32;
    let field = LogoField::new(&style.shape, &style.pose);
    let c = &style.colors;

    let inset = if style.tile && size >= 32 { (s * 0.035).round() } else { 0.0 };
    let tile_size = s - 2.0 * inset;
    let tile_radius = tile_size * 0.225;
    let center = [s * 0.5, s * 0.5];
    let unit = if style.tile { tile_size } else { s } * style.logo_scale;
    let origin = [center[0] - unit * 0.5, center[1] - unit * 0.5];
    let to_unit = |p: Point| [(p[0] - origin[0]) / unit, (p[1] - origin[1]) / unit];

    let detailed = size >= 48;
    let shadow_dy = unit * 0.018;
    let shadow_blur = (unit * 0.03).max(1.0);
    let highlight = (s / 128.0).max(1.0);

    let tile_a = c.tile_a.to_linear();
    let tile_b = c.tile_b.to_linear();
    let glyph_top = c.glyph.to_linear();
    let glyph_bottom = c.glyph.mix(c.tile_a, 0.28).to_linear();
    let gear_top = c.gear.tint(0.18).to_linear();
    let gear_bottom = c.gear.shade(0.1).to_linear();
    let lens_dark = c.tile_b.shade(0.35).to_linear();
    let lens_lit = c.tile_a.tint(0.35).to_linear();
    let glow = style.pose.lens_glow.clamp(0.0, 1.0);

    let mut img = Image::new(size, size);
    for y in 0..size {
        for x in 0..size {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let mut acc = [0.0f32; 4];
            let mut tile_cov = 1.0;

            if style.tile {
                let d = rounded_box(p, center, tile_size * 0.5, tile_radius);
                tile_cov = coverage(d);
                if tile_cov > 0.0 {
                    // Diagonal tile gradient, top-left to bottom-right.
                    let t = (((p[0] - inset) + (p[1] - inset)) / (2.0 * tile_size)).clamp(0.0, 1.0);
                    let mut col = lerp3(tile_a, tile_b, smooth(t));
                    // Soft light from the top-left.
                    let g = (1.0 - dist(p, [inset + tile_size * 0.2, inset + tile_size * 0.15]) / (tile_size * 0.75)).clamp(0.0, 1.0);
                    col = lerp3(col, [1.0; 3], g * g * 0.16);
                    over(&mut acc, col, tile_cov);
                    if detailed {
                        let ring = coverage((d + highlight).abs() - highlight * 0.5);
                        over(&mut acc, [1.0; 3], ring * 0.16 * (1.0 - t) * tile_cov);
                    }
                }
            }

            let q = to_unit(p);
            let op = style.opacity * tile_cov;

            if style.tile && detailed {
                let sq = to_unit([p[0], p[1] - shadow_dy]);
                let d = field.union(sq) * unit;
                let a = 0.32 * (1.0 - smoothstep(-shadow_blur, shadow_blur * 1.6, d));
                over(&mut acc, lens_dark, a * op);
            }

            if style.tile || glow > 0.0 {
                let d = field.lenses(q) * unit;
                let cov = coverage(d);
                if cov > 0.0 {
                    let lens = lerp3(lens_dark, lens_lit, glow * 0.6);
                    let a = if style.tile { 0.55 + 0.35 * glow } else { glow * 0.85 };
                    over(&mut acc, lens, cov * a * op);
                }
            }

            let d = field.visor(q) * unit;
            let cov = coverage(d);
            if cov > 0.0 {
                let t = ((q[1] - 0.4) / 0.45).clamp(0.0, 1.0);
                over(&mut acc, lerp3(glyph_top, glyph_bottom, t), cov * op);
            }

            let d = field.gear(q) * unit;
            let cov = coverage(d);
            if cov > 0.0 {
                let t = ((q[1] - 0.12) / 0.38).clamp(0.0, 1.0);
                over(&mut acc, lerp3(gear_top, gear_bottom, t), cov * op);
            }

            store(&mut img, x, y, acc);
        }
    }
    img
}

/// One part of the logo, for masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogoPart {
    /// The headset body.
    Visor,
    /// The lens windows.
    Lenses,
    /// The gear, centered in its own square (see [`gear_mask_extent`]).
    Gear,
}

/// Half side of the square (in logo units, around the gear centre) that a
/// [`LogoPart::Gear`] mask covers.
pub fn gear_mask_extent(shape: &LogoShape) -> f32 {
    shape.gear_outer() * 1.08
}

/// A white coverage mask of one logo part, `size` pixels square.
///
/// `Visor` and `Lenses` cover the logo's unit square.  `Gear` covers the
/// square of half side [`gear_mask_extent`] around the gear centre, at rest,
/// so it can be rotated and scaled freely by whoever draws it.
pub fn render_mask(size: u32, shape: &LogoShape, part: LogoPart) -> Image {
    let field = LogoField::new(shape, &LogoPose::REST);
    let s = size as f32;
    let mut img = Image::new(size, size);
    let (origin, unit) = match part {
        LogoPart::Gear => {
            let e = gear_mask_extent(shape);
            ([shape.gear_center[0] - e, shape.gear_center[1] - e], 2.0 * e)
        }
        _ => ([0.0, 0.0], 1.0),
    };
    let px = unit / s;
    for y in 0..size {
        for x in 0..size {
            let q = [origin[0] + (x as f32 + 0.5) * px, origin[1] + (y as f32 + 0.5) * px];
            let d = match part {
                LogoPart::Visor => field.visor(q),
                LogoPart::Lenses => field.lenses(q),
                LogoPart::Gear => field.gear(q),
            };
            let cov = coverage(d / px);
            if cov > 0.0 {
                let i = ((y * size + x) * 4) as usize;
                img.rgba[i..i + 4].copy_from_slice(&[255, 255, 255, to_u8(cov)]);
            }
        }
    }
    img
}

/// A tile of solid color with the logo's rounded-tile shape (used for
/// palette swatches in generated assets).
pub fn render_swatch(size: u32, color: Rgb) -> Image {
    let s = size as f32;
    let center = [s * 0.5, s * 0.5];
    let mut img = Image::new(size, size);
    let lin = color.to_linear();
    for y in 0..size {
        for x in 0..size {
            let d = rounded_box([x as f32 + 0.5, y as f32 + 0.5], center, s * 0.5, s * 0.2);
            let mut acc = [0.0; 4];
            over(&mut acc, lin, coverage(d));
            store(&mut img, x, y, acc);
        }
    }
    img
}

/// Write a premultiplied linear accumulator as straight sRGB.
fn store(img: &mut Image, x: u32, y: u32, acc: [f32; 4]) {
    let a = acc[3];
    if a <= 0.0 {
        return;
    }
    let rgb = Rgb::from_linear([acc[0] / a, acc[1] / a, acc[2] / a]);
    let i = ((y * img.width + x) * 4) as usize;
    img.rgba[i..i + 4].copy_from_slice(&[rgb.0, rgb.1, rgb.2, to_u8(a)]);
}

/// Composite `color` (linear) with `alpha` over the premultiplied accumulator.
fn over(acc: &mut [f32; 4], color: [f32; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    for c in 0..3 {
        acc[c] = color[c] * a + acc[c] * (1.0 - a);
    }
    acc[3] = a + acc[3] * (1.0 - a);
}

fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    smooth(((x - e0) / (e1 - e0)).clamp(0.0, 1.0))
}

fn rounded_box(p: Point, center: Point, half: f32, radius: f32) -> f32 {
    let qx = (p[0] - center[0]).abs() - (half - radius);
    let qy = (p[1] - center[1]).abs() - (half - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

fn dist(a: Point, b: Point) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::coastal;

    fn at(img: &Image, p: Point, unit: f32, origin: f32) -> [u8; 4] {
        img.pixel((origin + p[0] * unit) as u32, (origin + p[1] * unit) as u32)
    }

    #[test]
    fn app_icon_has_tile_glyph_gear_and_transparent_corners() {
        let colors = IconColors::default();
        for size in [16, 24, 32, 48, 256] {
            let style = IconStyle::app_icon(size, colors);
            let img = render(size, &style);
            assert_eq!(img.rgba.len(), (size * size * 4) as usize);
            assert_eq!(img.pixel(0, 0)[3], 0, "size {size}: corner must be transparent");
            if size >= 48 {
                let inset = (size as f32 * 0.035).round();
                let tile = size as f32 - 2.0 * inset;
                let unit = tile * style.logo_scale;
                let origin = (size as f32 - unit) * 0.5;
                let s = style.shape;
                // Visor above the lenses: light glyph.
                let v = at(&img, [s.visor_center[0], s.visor_center[1] - s.visor_half[1] * 0.75], unit, origin);
                assert!(v[3] == 255 && v[0] > 200 && v[1] > 200 && v[2] > 200, "size {size}: visor {v:?}");
                // Gear body: sand (red > blue).
                let g = at(&img, [s.gear_center[0] + s.gear_body * 0.75, s.gear_center[1]], unit, origin);
                assert!(g[3] == 255 && g[0] > g[2] + 20, "size {size}: gear {g:?}");
            }
        }
    }

    #[test]
    fn logo_on_transparent_background() {
        let colors = IconColors { glyph: coastal::SLATE, ..IconColors::default() };
        let size = 256;
        let img = render(size, &IconStyle::logo(size, colors));
        assert_eq!(img.pixel(2, 2)[3], 0);
        let s = LogoShape::STANDARD;
        let v = at(&img, [s.visor_center[0], s.visor_center[1] - s.visor_half[1] * 0.75], 256.0, 0.0);
        assert_eq!(v[3], 255);
        assert!((v[0] as i32 - coastal::SLATE.0 as i32).abs() < 30, "{v:?}");
        // Lens windows are see-through on the transparent logo at rest.
        let l = at(&img, [s.visor_center[0] - s.lens_dx, s.visor_center[1] - 0.008], 256.0, 0.0);
        assert_eq!(l[3], 0, "{l:?}");
    }

    #[test]
    fn masks_cover_their_parts() {
        let s = LogoShape::STANDARD;
        let visor = render_mask(128, &s, LogoPart::Visor);
        let p = [s.visor_center[0], s.visor_center[1] - s.visor_half[1] * 0.75];
        assert_eq!(at(&visor, p, 128.0, 0.0)[3], 255);
        assert_eq!(at(&visor, s.gear_center, 128.0, 0.0)[3], 0);
        let gear = render_mask(64, &s, LogoPart::Gear);
        // Centre of the gear mask is the hole; a point on the body is solid.
        assert_eq!(gear.pixel(32, 32)[3], 0);
        let e = gear_mask_extent(&s);
        let body_px = (32.0 + s.gear_body * 0.8 / (2.0 * e) * 64.0) as u32;
        assert_eq!(gear.pixel(body_px, 32)[3], 255);
    }
}
