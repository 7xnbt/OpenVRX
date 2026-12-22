//! Painting the logo in egui.
//!
//! The headset, lens windows and gear are rasterized once per pixel size
//! into white coverage masks.  Each frame they are drawn as small textured
//! grid meshes whose vertex colors carry the fill, so any gradient (moving
//! or not) costs nothing extra, and the gear can turn and pop by moving its
//! vertices instead of re-rasterizing.

use std::sync::Arc;

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, ColorImage, Context, Id, Painter, Pos2, Rect, Shape, TextureHandle, TextureOptions, Vec2};

use crate::color::IconColors;
use crate::logo::{LogoPose, LogoShape};
use crate::raster::{gear_mask_extent, render, render_mask, IconStyle, LogoPart};

/// The logo's mask textures for one pixel size.
pub struct LogoTextures {
    shape: LogoShape,
    visor: TextureHandle,
    lenses: TextureHandle,
    gear: TextureHandle,
}

fn mask_texture(ctx: &Context, name: String, size: u32, shape: &LogoShape, part: LogoPart) -> TextureHandle {
    let img = render_mask(size, shape, part);
    let color = ColorImage::from_rgba_unmultiplied([size as usize, size as usize], &img.rgba);
    ctx.load_texture(name, color, TextureOptions::LINEAR)
}

/// Mask textures for a logo drawn `side_px` physical pixels wide, cached.
pub fn logo_textures(ctx: &Context, side_px: f32) -> Arc<LogoTextures> {
    let px = side_px.round().clamp(8.0, 512.0) as u32;
    // Small logos get a mask of their exact size, which keeps them sharp.
    let px = if px > 64 { px.next_multiple_of(16) } else { px };
    let shape = LogoShape::for_size(side_px);
    let small = shape == LogoShape::SMALL;
    let id = Id::new(("openvrx-logo-masks", px, small));
    if let Some(t) = ctx.data(|d| d.get_temp::<Arc<LogoTextures>>(id)) {
        return t;
    }
    let gear_px = ((px as f32 * 2.0 * gear_mask_extent(&shape)).ceil() as u32).max(16);
    let t = Arc::new(LogoTextures {
        shape,
        visor: mask_texture(ctx, format!("openvrx-logo-visor-{px}"), px, &shape, LogoPart::Visor),
        lenses: mask_texture(ctx, format!("openvrx-logo-lenses-{px}"), px, &shape, LogoPart::Lenses),
        gear: mask_texture(ctx, format!("openvrx-logo-gear-{px}"), gear_px, &shape, LogoPart::Gear),
    });
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// How to color the logo.  Fills take a position in the logo's unit square
/// (`0..1`, `y` down) so gradients can span the whole logo.
pub struct LogoColors<'a> {
    /// Headset fill.
    pub visor: &'a dyn Fn([f32; 2]) -> Color32,
    /// Gear fill.
    pub gear: &'a dyn Fn([f32; 2]) -> Color32,
    /// Lens glow; its alpha is scaled by the pose's `lens_glow`.
    pub lens: Color32,
}

/// Paint the logo into the largest square that fits `rect`.
pub fn paint_logo(painter: &Painter, rect: Rect, pose: &LogoPose, colors: &LogoColors<'_>, opacity: f32) {
    let side = rect.width().min(rect.height());
    if side <= 1.0 || opacity <= 0.0 {
        return;
    }
    let ppp = painter.ctx().pixels_per_point();
    let tex = logo_textures(painter.ctx(), side * ppp);
    let origin = rect.center() - Vec2::splat(side * 0.5);
    let to_screen = |u: [f32; 2]| Pos2::new(origin.x + u[0] * side, origin.y + u[1] * side);
    let fade = |c: Color32| c.gamma_multiply(opacity.clamp(0.0, 1.0));
    let dy = pose.visor_offset;

    // Lens glow first so the visor's anti-aliased rims sit on top of it.
    let glow = pose.lens_glow.clamp(0.0, 1.0);
    if glow > 0.0 && colors.lens.a() > 0 {
        let lens = fade(colors.lens.gamma_multiply(glow));
        painter.add(grid_mesh(&tex.lenses, 1, |u| (to_screen([u[0], u[1] + dy]), lens)));
    }

    painter.add(grid_mesh(&tex.visor, 12, |u| {
        let p = [u[0], u[1] + dy];
        (to_screen(p), fade((colors.visor)(p)))
    }));

    let k = pose.gear_scale.max(0.0);
    if k > 1e-3 {
        let s = tex.shape;
        let e = gear_mask_extent(&s);
        let (sin, cos) = pose.gear_angle.sin_cos();
        painter.add(grid_mesh(&tex.gear, 6, |u| {
            // Mask space (-e..e around the gear centre), rotated and scaled.
            let lx = (u[0] * 2.0 - 1.0) * e * k;
            let ly = (u[1] * 2.0 - 1.0) * e * k;
            let p = [s.gear_center[0] + lx * cos - ly * sin, s.gear_center[1] + lx * sin + ly * cos];
            (to_screen(p), fade((colors.gear)(p)))
        }));
    }
}

/// A `n`×`n` textured grid; `at(uv)` gives each vertex's position and color.
fn grid_mesh(tex: &TextureHandle, n: u32, at: impl Fn([f32; 2]) -> (Pos2, Color32)) -> Shape {
    let n = n.max(1);
    let mut mesh = Mesh::with_texture(tex.id());
    for j in 0..=n {
        for i in 0..=n {
            let uv = [i as f32 / n as f32, j as f32 / n as f32];
            let (pos, color) = at(uv);
            mesh.vertices.push(Vertex { pos, uv: Pos2::new(uv[0], uv[1]), color });
        }
    }
    let row = n + 1;
    for j in 0..n {
        for i in 0..n {
            let a = j * row + i;
            mesh.add_triangle(a, a + 1, a + row);
            mesh.add_triangle(a + 1, a + row + 1, a + row);
        }
    }
    Shape::mesh(mesh)
}

/// Solid fills.
pub fn paint_logo_flat(painter: &Painter, rect: Rect, pose: &LogoPose, visor: Color32, gear: Color32, lens: Color32) {
    let v = move |_: [f32; 2]| visor;
    let g = move |_: [f32; 2]| gear;
    paint_logo(painter, rect, pose, &LogoColors { visor: &v, gear: &g, lens }, 1.0);
}

fn colors_key(c: &IconColors) -> [u8; 12] {
    let mut k = [0u8; 12];
    for (i, rgb) in [c.tile_a, c.tile_b, c.glyph, c.gear].iter().enumerate() {
        k[i * 3..i * 3 + 3].copy_from_slice(&[rgb.0, rgb.1, rgb.2]);
    }
    k
}

/// The full app icon (tile + logo) as a texture rendered at the exact pixel
/// size it will be shown at, cached per size and colors.
pub fn app_icon_texture(ctx: &Context, side_points: f32, colors: &IconColors) -> TextureHandle {
    let px = (side_points * ctx.pixels_per_point()).round().clamp(16.0, 1024.0) as u32;
    let id = Id::new(("openvrx-app-icon", px, colors_key(colors)));
    if let Some(tex) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return tex;
    }
    let img = render(px, &IconStyle::app_icon(px, *colors));
    let color = ColorImage::from_rgba_unmultiplied([px as usize, px as usize], &img.rgba);
    let tex = ctx.load_texture(format!("openvrx-app-icon-{px}"), color, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// Window/taskbar icon data.
pub fn window_icon(size: u32, colors: &IconColors) -> egui::IconData {
    let img = render(size, &IconStyle::app_icon(size, *colors));
    egui::IconData { rgba: img.rgba, width: size, height: size }
}
