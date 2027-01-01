//! What every way of painting has to do alike.

use egui::{pos2, vec2, Color32, Rect, TextureOptions};

use super::system::testing::Shared;
use super::{Adapter, Canvas, Gpu, Painter};

fn canvas_with(gpu: &Gpu, width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Canvas {
    let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect();
    Canvas::with_pixels(gpu, width, height, &pixels).unwrap()
}

#[test]
fn opaque_colours_reach_the_compositor_unchanged() {
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let colors = [[0, 0, 0, 255], [255, 255, 255, 255], [109, 146, 155, 255], [10, 200, 3, 255]];
    let canvas = canvas_with(&gpu, 4, 4, |x, _| colors[x as usize]);
    let (texture, target) = Shared::new(&gpu, 4, 4, 1);
    gpu.publish(&canvas, &target);
    let pixels = texture.read(&gpu, 0);
    for (x, wanted) in [[0, 0, 0, 255], [255, 255, 255, 255], [109, 146, 155, 255], [10, 200, 3, 255]].iter().enumerate() {
        let got = &pixels[x * 4..x * 4 + 4];
        assert!(got.iter().zip(wanted).all(|(a, b)| a.abs_diff(*b) <= 1), "{got:?} instead of {wanted:?}");
    }
}

#[test]
fn translucent_colours_are_multiplied_by_alpha_in_linear_light() {
    let gpu = Gpu::new(Adapter::Software).unwrap();
    // White at half opacity, as egui writes it, and nothing at all.
    let canvas = canvas_with(&gpu, 2, 1, |x, _| if x == 0 { [128, 128, 128, 128] } else { [0; 4] });
    let (texture, target) = Shared::new(&gpu, 2, 1, 1);
    gpu.publish(&canvas, &target);
    let pixels = texture.read(&gpu, 0);
    // Half the light of white is 188 in sRGB.
    assert!(pixels[0].abs_diff(188) <= 1 && pixels[3] == 128, "{pixels:?}");
    assert_eq!(pixels[4..8], [0; 4]);
}

#[test]
fn smaller_levels_average_light() {
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let canvas = canvas_with(&gpu, 8, 8, |x, y| if (x + y) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] });
    let (texture, target) = Shared::new(&gpu, 8, 8, 3);
    gpu.publish(&canvas, &target);
    for level in [1, 2] {
        let pixels = texture.read(&gpu, level);
        assert_eq!(pixels.len(), 4 * (8 >> level) * (8 >> level));
        // A fine chequerboard looks like half the light, not like 128.
        assert!(pixels.chunks(4).all(|p| p[0].abs_diff(188) <= 2 && p[3] == 255), "{pixels:?}");
    }
}

/// Draw one frame of a user interface.
fn draw(gpu: &Gpu, painter: &mut Painter, ctx: &egui::Context, size: [u32; 2], ui: impl FnMut(&egui::Context)) -> Vec<u8> {
    let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(size[0] as f32, size[1] as f32));
    let output = ctx.run(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, ui);
    let shapes = ctx.tessellate(output.shapes, 1.0);
    let canvas = Canvas::new(gpu, size[0], size[1]).unwrap();
    painter.update(gpu, &output.textures_delta).unwrap();
    painter.paint(gpu, &canvas, &shapes, 1.0).unwrap();
    painter.forget(&output.textures_delta.free);
    canvas.read(gpu).unwrap()
}

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * width + x) * 4) as usize;
    pixels[at..at + 4].try_into().unwrap()
}

#[test]
fn shapes_clipping_and_pictures_come_out_right() {
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut painter = Painter::new(&gpu).unwrap();
    let ctx = egui::Context::default();
    let red_and_green = egui::ColorImage { size: [2, 1], pixels: vec![Color32::RED, Color32::GREEN] };
    let picture = ctx.load_texture("test", red_and_green, TextureOptions::NEAREST);
    let pixels = draw(&gpu, &mut painter, &ctx, [64, 32], |ctx| {
        let painter = ctx.debug_painter();
        painter.rect_filled(Rect::from_min_max(pos2(4.0, 4.0), pos2(12.0, 12.0)), 0.0, Color32::from_rgb(109, 146, 155));
        let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(0.0, 0.0), pos2(20.0, 20.0)));
        clipped.rect_filled(Rect::from_min_max(pos2(16.0, 16.0), pos2(30.0, 30.0)), 0.0, Color32::BLUE);
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(picture.id(), Rect::from_min_max(pos2(32.0, 0.0), pos2(64.0, 16.0)), whole, Color32::WHITE);
    });
    assert_eq!(pixel(&pixels, 64, 8, 8), [109, 146, 155, 255]);
    assert_eq!(pixel(&pixels, 64, 2, 8), [0; 4]);
    assert_eq!(pixel(&pixels, 64, 18, 18), [0, 0, 255, 255]);
    assert_eq!(pixel(&pixels, 64, 24, 24), [0; 4], "clipped");
    assert_eq!(pixel(&pixels, 64, 34, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 64, 62, 8), [0, 255, 0, 255]);
}

#[test]
fn text_appears_and_so_do_letters_that_come_later() {
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut painter = Painter::new(&gpu).unwrap();
    let ctx = egui::Context::default();
    let ink = |pixels: &[u8]| pixels.chunks(4).filter(|p| p[3] > 200).count();
    let mut write = |text: &str| {
        let pixels = draw(&gpu, &mut painter, &ctx, [200, 40], |ctx| {
            ctx.debug_painter().text(pos2(4.0, 4.0), egui::Align2::LEFT_TOP, text, egui::FontId::proportional(20.0), Color32::WHITE);
        });
        ink(&pixels)
    };
    assert_eq!(write(""), 0);
    let (first, second) = (write("OpenVRX"), write("dashboard"));
    // Letters that weren't in egui's font texture before are uploaded as
    // a part of it.
    assert!(first > 100 && second > 100, "{first} {second}");
}

#[test]
fn a_picture_can_be_given_for_every_level() {
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let (texture, target) = Shared::new(&gpu, 4, 2, 3);
    let levels = [[9_u8, 8, 7, 255].repeat(8), [60, 50, 40, 128].repeat(2), [1, 2, 3, 4].to_vec()];
    gpu.fill(&target, &levels).unwrap();
    for (level, wanted) in (0..).zip(&levels) {
        assert_eq!(&texture.read(&gpu, level), wanted, "level {level}");
    }
}
