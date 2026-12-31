//! Painting a skin.
//!
//! Backgrounds are painted as one textured, rounded rectangle: gradients are
//! rendered on the CPU into a small texture (again about 30 times a second
//! while their colors move), so the rounded corners and the border stay exact
//! at any size.

use std::time::Duration;

use egui::epaint::RectShape;
use egui::{pos2, vec2, Color32, ColorImage, CornerRadius, Painter, Rect, Stroke, StrokeKind, TextureHandle, TextureOptions};
use openvrx_brand::gradient::from_linear;
use openvrx_brand::logo::LogoPose;
use openvrx_brand::mark::{self, LogoColors};

use super::pictures::{self, State};
use super::{Background, Border, FillKind, ImageFit, LogoSkin, Rgba8, Skin};

/// Moving colors are drawn again this often.
const FRAME: Duration = Duration::from_millis(33);
/// Width of a gradient's texture.
const GRADIENT_W: usize = 128;

/// What is kept of one painted background from frame to frame.
pub struct BackgroundCache {
    gradient: Option<(u64, TextureHandle, f64)>,
    picture: Option<State>,
    /// Longest side of a picture in pixels.
    detail: u32,
}

impl Default for BackgroundCache {
    fn default() -> Self {
        BackgroundCache { gradient: None, picture: None, detail: 2048 }
    }
}

impl BackgroundCache {
    /// For a preview, where a small copy of a picture does.
    pub fn small() -> Self {
        BackgroundCache { detail: 256, ..BackgroundCache::default() }
    }

    /// Look for the picture of `bg`, if it has one.  Its colors decide those of
    /// the text on it, also of what is drawn for the first time.
    pub fn find_picture(&mut self, ctx: &egui::Context, bg: &Background) {
        self.picture = (bg.kind == FillKind::Image).then(|| match &bg.image {
            Some(path) => pictures::get(ctx, path, bg.fit == ImageFit::Tile, self.detail),
            None => State::Loading,
        });
    }

    /// Average linear color of the background picture, while it is shown.
    pub fn picture_average(&self) -> Option<[f32; 3]> {
        match &self.picture {
            Some(State::Ready(picture)) => Some(picture.average),
            _ => None,
        }
    }

    /// Why the background picture isn't shown, if it can't be.
    pub fn picture_error(&self) -> Option<&str> {
        match &self.picture {
            Some(State::Failed(why)) => Some(why),
            _ => None,
        }
    }
}

fn hash_of(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(value)
}

/// Render a gradient into an image of `w`×`h` texels for a rect of
/// `aspect` (width / height).
fn render_gradient(bg: &Background, w: usize, h: usize, aspect: f32, phase: f32) -> ColorImage {
    let g = &bg.gradient;
    let mut pixels = Vec::with_capacity(w * h);
    let (sin, cos) = g.angle.to_radians().sin_cos();
    // Work in a space where the rect is `aspect` wide and 1 high so angles
    // and circles look right.
    let half = [aspect * 0.5, 0.5];
    let extent = half[0] * cos.abs() + half[1] * sin.abs();
    let c = [bg.center[0] * aspect, bg.center[1]];
    let corners = [[0.0, 0.0], [aspect, 0.0], [0.0, 1.0], [aspect, 1.0]];
    let max_r = corners.iter().map(|k| ((k[0] - c[0]).powi(2) + (k[1] - c[1]).powi(2)).sqrt()).fold(0.0f32, f32::max).max(1e-3);
    for j in 0..h {
        for i in 0..w {
            let x = (i as f32 + 0.5) / w as f32 * aspect;
            let y = (j as f32 + 0.5) / h as f32;
            let u = match bg.kind {
                FillKind::Radial => ((x - c[0]).powi(2) + (y - c[1]).powi(2)).sqrt() / max_r,
                _ => 0.5 + ((x - half[0]) * cos + (y - half[1]) * sin) / (2.0 * extent.max(1e-3)),
            };
            pixels.push(from_linear(g.sample(g.flow(u, phase))));
        }
    }
    ColorImage { size: [w, h], pixels }
}

/// Paint the background of a rounded rect.  `now` drives moving colors;
/// `dark_mode` decides whether the veil over a picture is black or white.
pub fn paint_background(
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    bg: &Background,
    cache: &mut BackgroundCache,
    now: f64,
    dark_mode: bool,
) {
    cache.find_picture(painter.ctx(), bg);
    let solid = bg.gradient.stops.first().copied().unwrap_or(Rgba8([255; 4])).color32();
    match bg.kind {
        FillKind::Solid => {
            painter.rect_filled(rect, radius, solid);
        }
        FillKind::Linear | FillKind::Radial => paint_gradient(painter, rect, radius, bg, cache, now),
        FillKind::Image => match &cache.picture {
            Some(State::Ready(picture)) => {
                let size = picture.texture.size_vec2();
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let (at, uv) = match bg.fit {
                    ImageFit::Stretch => (rect, whole),
                    ImageFit::Cover => {
                        let scale = (rect.width() / size.x).max(rect.height() / size.y);
                        (rect, Rect::from_center_size(pos2(0.5, 0.5), (rect.size() / scale / size).min(vec2(1.0, 1.0))))
                    }
                    ImageFit::Contain => {
                        painter.rect_filled(rect, radius, solid);
                        let scale = (rect.width() / size.x).min(rect.height() / size.y);
                        (Rect::from_center_size(rect.center(), size * scale), whole)
                    }
                    ImageFit::Tile => (rect, Rect::from_min_size(pos2(0.0, 0.0), rect.size() * painter.ctx().pixels_per_point() / size)),
                };
                painter.add(RectShape::filled(at, radius, Color32::WHITE).with_texture(picture.texture.id(), uv));
                painter.rect_filled(rect, radius, picture_veil(bg, dark_mode));
            }
            _ => {
                painter.rect_filled(rect, radius, solid);
            }
        },
    }
}

/// What lies over a picture.
pub(super) fn picture_veil(bg: &Background, dark_mode: bool) -> Color32 {
    let veil = (bg.dim * 255.0) as u8;
    if dark_mode { Color32::from_black_alpha(veil) } else { Color32::from_white_alpha(veil) }
}

fn paint_gradient(painter: &Painter, rect: Rect, radius: CornerRadius, bg: &Background, cache: &mut BackgroundCache, now: f64) {
    let aspect = (rect.width() / rect.height().max(1.0)).clamp(0.1, 10.0);
    let w = GRADIENT_W;
    let h = ((w as f32 / aspect).round() as usize).clamp(8, 256);
    let phase = bg.gradient.phase(now);
    // With a rounded phase a still gradient is rendered once and a moving one
    // at most 30 times a second.
    let key = hash_of(&(
        bg.kind,
        bg.gradient.stops.iter().map(|s| s.0).collect::<Vec<_>>(),
        bg.gradient.angle.to_bits(),
        bg.gradient.animate,
        bg.center.map(f32::to_bits),
        h,
        (phase * 2048.0) as u32,
    ));
    let fresh = |(k, _, at): &(u64, TextureHandle, f64)| *k == key || (bg.gradient.animate && (0.0..FRAME.as_secs_f64()).contains(&(now - at)));
    if !cache.gradient.as_ref().is_some_and(fresh) {
        let image = render_gradient(bg, w, h, aspect, phase);
        match &mut cache.gradient {
            Some((k, texture, at)) => {
                texture.set(image, TextureOptions::LINEAR);
                (*k, *at) = (key, now);
            }
            None => cache.gradient = Some((key, painter.ctx().load_texture("skin-gradient", image, TextureOptions::LINEAR), now)),
        }
    }
    if let Some((_, texture, _)) = &cache.gradient {
        // From the center of the first texel to that of the last, so the
        // outermost row isn't smeared.
        let texel = vec2(0.5 / w as f32, 0.5 / h as f32);
        let uv = Rect::from_min_max(texel.to_pos2(), pos2(1.0, 1.0) - texel);
        painter.add(RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture.id(), uv));
    }
    if bg.gradient.animate {
        painter.ctx().request_repaint_after(FRAME);
    }
}

/// Paint the outline of a rounded rect.
pub fn paint_border(painter: &Painter, rect: Rect, radius: CornerRadius, border: &Border) {
    if border.enabled {
        painter.rect_stroke(rect, radius, Stroke::new(border.width, border.color.color32()), StrokeKind::Inside);
    }
}

/// A soft shadow under a rounded rect (painted before the background).
pub fn paint_shadow(painter: &Painter, rect: Rect, radius: CornerRadius, skin: &Skin) {
    if skin.shadow {
        let shadow = egui::epaint::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(70) };
        painter.add(shadow.as_shape(rect, radius));
    }
}

/// Paint the title-bar logo with the skin's gradients.
pub fn paint_logo(painter: &Painter, rect: Rect, logo: &LogoSkin, pose: &LogoPose, t: f64, opacity: f32) {
    let vp = logo.visor.phase(t);
    let gp = logo.gear.phase(t);
    let visor = |p: [f32; 2]| logo.visor.at_unit(p, vp);
    let gear = |p: [f32; 2]| logo.gear.at_unit(p, gp);
    mark::paint_logo(painter, rect, pose, &LogoColors { visor: &visor, gear: &gear, lens: logo.lens.color32() }, opacity);
    if logo.visor.animate || logo.gear.animate {
        painter.ctx().request_repaint_after(FRAME);
    }
}
