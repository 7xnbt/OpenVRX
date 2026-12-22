//! Enlarging status icons.
//!
//! Drivers ship icons 32 to 64 pixels high.  Stretching those makes soft,
//! blurry edges, so they are enlarged in two steps: a Lanczos-3 filter that
//! keeps curves smooth, then a warp that pulls every soft edge together
//! until it is about a pixel wide again.  Moving pixels instead of raising
//! the contrast keeps thin lines, badges and colors as they were drawn and
//! adds no halos.

use crate::Rgba;

/// An image of four premultiplied channels.
struct Planes {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Planes {
    fn from_rgba(src: &Rgba) -> Planes {
        let px = src
            .pixels
            .chunks_exact(4)
            .map(|p| {
                let a = p[3] as f32 / 255.0;
                [p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a, a]
            })
            .collect();
        Planes { w: src.width as usize, h: src.height as usize, px }
    }

    fn into_rgba(self) -> Rgba {
        let mut pixels = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            let a = p[3].clamp(0.0, 1.0);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            if byte(a) == 0 {
                pixels.extend([0, 0, 0, 0]);
            } else {
                pixels.extend([byte(p[0] / a), byte(p[1] / a), byte(p[2] / a), byte(a)]);
            }
        }
        Rgba { width: self.w as u32, height: self.h as u32, pixels }
    }

    /// The pixel at a position, the edge repeated outside the image.
    fn at(&self, x: i64, y: i64) -> [f32; 4] {
        let x = x.clamp(0, self.w as i64 - 1) as usize;
        let y = y.clamp(0, self.h as i64 - 1) as usize;
        self.px[y * self.w + x]
    }

    fn bilinear(&self, x: f32, y: f32) -> [f32; 4] {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (a, b) = (self.at(x0, y0), self.at(x0 + 1, y0));
        let (c, d) = (self.at(x0, y0 + 1), self.at(x0 + 1, y0 + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

fn lanczos3(x: f32) -> f32 {
    if x == 0.0 {
        return 1.0;
    }
    if x.abs() >= 3.0 {
        return 0.0;
    }
    let p = std::f32::consts::PI * x;
    3.0 * p.sin() * (p / 3.0).sin() / (p * p)
}

/// Enlarge along x by a whole factor and swap the axes, so that doing it
/// twice enlarges both.
fn stretch(src: &Planes, factor: usize) -> Planes {
    // The same few weights repeat for every source pixel.
    let kernels: Vec<(i64, [f32; 6])> = (0..factor)
        .map(|i| {
            let center = (i as f32 + 0.5) / factor as f32 - 0.5;
            let first = center.floor() as i64 - 2;
            let mut w: [f32; 6] = std::array::from_fn(|k| lanczos3(center - (first + k as i64) as f32));
            let sum: f32 = w.iter().sum();
            w.iter_mut().for_each(|w| *w /= sum);
            (first, w)
        })
        .collect();
    let (w, h) = (src.h, src.w * factor);
    let mut px = vec![[0.0f32; 4]; w * h];
    for y in 0..src.h {
        for x in 0..src.w {
            for (i, (first, weights)) in kernels.iter().enumerate() {
                let mut sum = [0.0f32; 4];
                // Between the two nearest pixels the result stays in their
                // range: no ringing next to hard edges.
                let (mut lo, mut hi) = ([f32::MAX; 4], [f32::MIN; 4]);
                for (k, weight) in weights.iter().enumerate() {
                    let p = src.at(x as i64 + first + k as i64, y as i64);
                    for c in 0..4 {
                        sum[c] += p[c] * weight;
                        if k == 2 || k == 3 {
                            lo[c] = lo[c].min(p[c]);
                            hi[c] = hi[c].max(p[c]);
                        }
                    }
                }
                for c in 0..4 {
                    sum[c] = sum[c].clamp(lo[c], hi[c]);
                }
                px[(x * factor + i) * w + y] = sum;
            }
        }
    }
    Planes { w, h, px }
}

fn box_blur(values: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    // Rows, written transposed, so two calls blur both ways.
    for y in 0..h {
        let row = &values[y * w..(y + 1) * w];
        for x in 0..w {
            let (a, b) = (x.saturating_sub(radius), (x + radius).min(w - 1));
            out[x * h + y] = row[a..=b].iter().sum::<f32>() / (b - a + 1) as f32;
        }
    }
    out
}

/// Pull the soft edges of an image enlarged by `factor` together.
fn sharpen(src: &Planes, factor: usize) -> Planes {
    let (w, h) = (src.w, src.h);
    let mut edges = vec![0.0f32; w * h];
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let (l, r) = (src.at(x - 1, y), src.at(x + 1, y));
            let (u, d) = (src.at(x, y - 1), src.at(x, y + 1));
            let strength: f32 = (0..4).map(|c| (r[c] - l[c]).abs().hypot((d[c] - u[c]).abs())).fold(0.0, f32::max);
            // Scaled so that a full black-to-white edge counts as 1 at any
            // factor, then limited, so strong edges don't move further.
            edges[y as usize * w + x as usize] = (strength * factor as f32 * 0.5).min(1.0);
        }
    }
    let radius = (factor / 2).max(1);
    for _ in 0..2 {
        edges = box_blur(&box_blur(&edges, w, h, radius), h, w, radius);
    }
    let edge = |x: i64, y: i64| edges[y.clamp(0, h as i64 - 1) as usize * w + x.clamp(0, w as i64 - 1) as usize];
    // Away from an edge's middle: at most two thirds of a source pixel.
    let reach = factor as f32 * 0.66;
    let gain = factor as f32 * factor as f32 * 0.9;
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let dx = (edge(x + 1, y) - edge(x - 1, y)) * 0.5;
            let dy = (edge(x, y + 1) - edge(x, y - 1)) * 0.5;
            let length = dx.hypot(dy);
            let step = if length > 1e-5 { (length * gain).min(reach) / length } else { 0.0 };
            px.push(src.bilinear(x as f32 - dx * step, y as f32 - dy * step));
        }
    }
    Planes { w, h, px }
}

/// `src` enlarged by a whole factor with crisp edges.
pub fn enlarge(src: &Rgba, factor: u32) -> Rgba {
    if factor < 2 || src.width == 0 || src.height == 0 {
        return src.clone();
    }
    let factor = factor.min(16) as usize;
    let big = stretch(&stretch(&Planes::from_rgba(src), factor), factor);
    sharpen(&big, factor).into_rgba()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disc with smooth edges, `size` pixels across its image.
    fn disc(size: u32) -> Rgba {
        let mut pixels = Vec::new();
        let (c, r) = (size as f32 * 0.5, size as f32 * 0.35);
        for y in 0..size {
            for x in 0..size {
                let d = (x as f32 + 0.5 - c).hypot(y as f32 + 0.5 - c) - r;
                let a = (0.5 - d).clamp(0.0, 1.0);
                pixels.extend([200, 120, 40, (a * 255.0).round() as u8]);
            }
        }
        Rgba { width: size, height: size, pixels }
    }

    fn difference(a: &Rgba, b: &Rgba) -> f32 {
        let sum: f32 = a.pixels.chunks_exact(4).zip(b.pixels.chunks_exact(4)).map(|(a, b)| (a[3] as f32 - b[3] as f32).abs() / 255.0).sum();
        sum / (a.width * a.height) as f32
    }

    #[test]
    fn edges_come_out_sharper_than_plain_stretching() {
        let (small, large) = (disc(32), disc(128));
        let ours = enlarge(&small, 4);
        assert_eq!((ours.width, ours.height), (128, 128));
        let plain = small.resized(128, 128);
        let (ours, plain) = (difference(&ours, &large), difference(&plain, &large));
        assert!(ours < plain * 0.6, "crisp {ours}, plain {plain}");
    }

    #[test]
    fn colors_and_flat_areas_stay() {
        let out = enlarge(&disc(24), 5);
        let center = (60 * 120 + 60) * 4;
        assert_eq!(&out.pixels[center..center + 4], [200, 120, 40, 255]);
        assert_eq!(&out.pixels[..4], [0, 0, 0, 0]);
        // Solid pixels anywhere keep the color they had.
        for p in out.pixels.chunks_exact(4).filter(|p| p[3] > 200) {
            assert!((p[0] as i32 - 200).abs() <= 2 && (p[1] as i32 - 120).abs() <= 2, "{p:?}");
        }
    }

    #[test]
    fn odd_sizes_work() {
        let one = Rgba { width: 1, height: 3, pixels: vec![255; 12] };
        let out = enlarge(&one, 3);
        assert_eq!((out.width, out.height), (3, 9));
        assert!(out.pixels.iter().all(|v| *v == 255));
        assert_eq!(enlarge(&one, 1), one);
    }
}
