//! The user's colours in the VR View and in the textures programs open.

use openvrx_config::ColorConfig;

use super::super::super::paint::grade::Grade;
use super::super::super::paint::tests::bench::{byte, close, light};
use super::super::super::paint::tools::{texture, TextureRequest};
use super::*;
use crate::renderer::backend::TO_DRAW;

/// Far from neutral, so that the colours twice are others than once.
const COLOR: ColorConfig = ColorConfig { brightness: 1.2, contrast: 1.3, saturation: 0.6, warmth: 0.8, gamma: 1.2, tint: -0.5 };

/// The two greys of the picture as the headset shows them.
fn shown_greys(grade: &Grade) -> [[u8; 3]; 2] {
    [200, 90].map(|grey| grade.applied_to([light(grey); 3]).map(byte))
}

/// How many pixels have one of these colours.
fn share(pixels: &Pixels, colors: [[u8; 3]; 2]) -> f32 {
    let is = |pixel: &[u8; 4], color: &[u8; 3]| pixel.iter().zip(color).all(|(a, b)| a.abs_diff(*b) <= 1);
    pixels.data.iter().filter(|pixel| colors.iter().any(|color| is(pixel, color))).count() as f32 / pixels.data.len() as f32
}

#[test]
fn every_kind_of_view_has_the_colors_once_and_follows_them_at_once() {
    let grade = Grade::of(&COLOR).expect("not as it is");
    let (plain, graded) = ([[200; 3], [90; 3]], shown_greys(&grade));
    assert!(graded.iter().zip(plain).all(|(a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 8)), "{graded:?}");
    let mut viewer = Viewer::new();
    let mut at_ns = 1_000_000_000;
    for view in [MIRROR_BOTH, MIRROR_LEFT, MIRROR_RIGHT] {
        for flags in [0, MIRROR_SYMMETRIC, MIRROR_STEADY, MIRROR_STEADY | MIRROR_WHOLE, MIRROR_COMBINED, MIRROR_STEADY | MIRROR_COMBINED] {
            // Late ones wait in no more texels than are shown.
            for (latency_ms, [width, height]) in [(0, [512, 256]), (40, [512, 256]), (40, [160, 80])] {
                if latency_ms != 0 && flags & MIRROR_STEADY == 0 {
                    continue;
                }
                let request = MirrorRequest { view, flags, latency_ms, width, height, ..STEADY };
                // Those of another size are shown too.
                viewer.view.waiting = Waiting::default();
                let mut look = |grade: Option<Grade>| {
                    viewer.bench.picture.grade = grade;
                    // Nothing may be built again for other colours: this mark is
                    // gone with what it is on.
                    viewer.view.ring.iter_mut().for_each(|ring| ring.oldest = 1);
                    let mut next = || {
                        at_ns += 20_000_000;
                        viewer.look(request, Quat::IDENTITY, at_ns)
                    };
                    let shown = (0..10).find_map(|_| next()).expect("a picture");
                    // By now one that was kept with these colours is shown.
                    let later = (0..5).filter_map(|_| next()).last().expect("another picture");
                    assert!(later.data == shown.data, "view {view}, flags {flags}, {latency_ms} ms, {width} wide: it stays like this");
                    (shown, viewer.view.ring.as_ref().is_some_and(|ring| ring.oldest == 1))
                };
                let (before, _) = look(None);
                let ((with, kept), (after, kept_too)) = (look(Some(grade)), look(None));
                let what = format!("view {view}, flags {flags}, {latency_ms} ms, {width} wide");
                assert!(kept && kept_too, "{what}");
                assert!(before.data == after.data, "{what}: nothing of it stays");
                // All but where a bar ends within a pixel.
                let [plainly, as_wanted] = [share(&before, plain), share(&with, graded)];
                assert!(plainly > 0.6 && (as_wanted - plainly).abs() < 0.02, "{what}: {plainly} and {as_wanted}");
                assert!(share(&with, plain) < 0.02, "{what}");
            }
        }
    }
}

#[test]
fn what_was_learnt_about_the_images_stays() {
    let mut viewer = Viewer::new();
    let request = MirrorRequest { flags: MIRROR_STEADY | MIRROR_COMBINED, ..STEADY };
    viewer.look(request, Quat::IDENTITY, 1_000_000_000);
    let ends = |viewer: &Viewer| {
        let joined = viewer.view.eyes.as_ref().and_then(|known| known.joined.as_ref()).expect("both eyes in one");
        (std::ptr::from_ref(joined), joined.ends.goal)
    };
    let before = ends(&viewer);
    for (n, contrast) in (1..).zip([1.1, 1.2, 1.3, 1.0]) {
        viewer.bench.picture.grade = Grade::of(&ColorConfig { contrast, saturation: 0.0, ..ColorConfig::NEUTRAL });
        viewer.look(request, Quat::IDENTITY, 1_000_000_000 + n * 20_000_000);
        assert_eq!(ends(&viewer), before);
    }
}

#[test]
fn textures_of_programs_show_what_the_headset_does() {
    let mut bench = Bench::new();
    let plain = [200, 120, 60];
    bench.picture.world = vec![Bench::view(bench.plain([200, 120, 60, 255]), Placement::default())];
    let grade = Grade::of(&COLOR).expect("not as it is");
    let graded = grade.applied_to(plain.map(light)).map(byte);
    // As large as the eye's image, and of another size.
    for size in [bench.canvas.eye(0).size, [90, 70]] {
        let request = TextureRequest { size, format: RGBA8_IMAGE, samples: 1, bind: TO_DRAW };
        let opened = texture(&bench.gpu, request).expect("a texture");
        let target = MirrorTarget::new(&bench.gpu, &opened, size).expect("it can be drawn to");
        for (grade, expected, off) in [(None, plain, 0), (Some(grade), graded, 1), (None, plain, 0)] {
            bench.picture.grade = grade;
            bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
            target.update(&bench.painter, bench.canvas.eye(0)).expect("it is brought up to date");
            close(bench.read(&opened).at(30, 30), expected, off);
        }
    }
    bench.complaints();
}
