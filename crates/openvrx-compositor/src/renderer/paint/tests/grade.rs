//! The user's colours: what the card makes of them against the same done by the
//! processor, and that nothing at all happens without them.

use glam::Quat;
use openvrx_config::{ColorConfig, ColorLook};
use openvrx_core::display::{DistortionGrid, DistortionPoint};
use openvrx_ipc::shared::Placement;

use super::bench::{byte, light, Bench, Pixels, FOV, SIDE};
use crate::renderer::backend::{hand_over, RGBA8_SRGB, TO_DRAW};
use crate::renderer::paint::grade::Grade;
use crate::renderer::paint::targets::Image;
use crate::renderer::paint::tools::{target_view, texture, TextureRequest};
use crate::renderer::paint::Painter;

const NATURAL: ColorConfig = ColorConfig::NEUTRAL;

/// The ready-made looks, the ends of every slider, and all of them at once.
fn colors() -> Vec<ColorConfig> {
    let mut all: Vec<ColorConfig> = ColorLook::ALL.into_iter().map(ColorLook::config).filter(|color| !color.is_neutral()).collect();
    all.extend([0.5, 1.5].map(|brightness| ColorConfig { brightness, ..NATURAL }));
    all.extend([0.6, 1.4].map(|contrast| ColorConfig { contrast, ..NATURAL }));
    all.extend([0.0, 2.0].map(|saturation| ColorConfig { saturation, ..NATURAL }));
    all.extend([-1.0, 1.0].map(|warmth| ColorConfig { warmth, ..NATURAL }));
    all.extend([0.7, 1.4].map(|gamma| ColorConfig { gamma, ..NATURAL }));
    all.extend([-1.0, 1.0].map(|tint| ColorConfig { tint, ..NATURAL }));
    all.push(ColorConfig { brightness: 1.5, contrast: 1.4, saturation: 2.0, warmth: 1.0, gamma: 1.4, tint: 1.0 });
    all.push(ColorConfig { brightness: 0.5, contrast: 0.6, saturation: 0.3, warmth: -1.0, gamma: 0.7, tint: -1.0 });
    all
}

/// A picture with every shade of grey, black and white, and many colours.
fn many_colors(bench: &mut Bench) {
    let side = SIDE;
    let image = bench.encoded([side, side], |x, y| {
        let shade = |v: u32| (v * 255 / (side - 1)) as u8;
        let [r, g, b] = match y {
            0..20 => [shade(x); 3],
            20..40 => [shade(x), 0, 0],
            40..60 => [0, shade(x), 255],
            _ => [shade(x), shade(y), ((x * 7 + y * 13) % 256) as u8],
        };
        [r, g, b, 255]
    });
    bench.picture.world = vec![Bench::view(image, Placement::default())];
}

/// Everything that shows an eye's image, on a target as large as that.
fn ways(bench: &Bench) -> Vec<(&'static str, Pixels)> {
    let size = [SIDE, SIDE];
    let whole = [0.0, 0.0, SIDE as f32, SIDE as f32];
    let eye = bench.canvas.eye(0);
    let on = |draw: &dyn Fn(&Painter, &crate::renderer::backend::TargetView)| {
        let image = texture(&bench.gpu, TextureRequest { size, format: RGBA8_SRGB, samples: 1, bind: TO_DRAW }).expect("a texture");
        draw(&bench.painter, &target_view(&bench.gpu, &image, RGBA8_SRGB, 1).expect("a view"));
        bench.read(&image)
    };
    let panel = bench.show([SIDE * 2, SIDE]);
    let left = Pixels { size, data: panel.data.chunks_exact(SIDE as usize * 2).flat_map(|row| row[..SIDE as usize].to_vec()).collect() };
    let shown = vec![
        ("the lens", left),
        ("a copy", on(&|painter, target| painter.copy_as_shown(eye, [0.0, 0.0, 1.0, 1.0], target, whole).expect("drawing works"))),
        ("a camera", on(&|painter, target| painter.turned(eye, FOV, Quat::IDENTITY, FOV, target, whole).expect("drawing works"))),
    ];
    bench.complaints();
    shown
}

#[test]
fn the_card_does_what_the_processor_does() {
    let mut bench = Bench::new();
    many_colors(&mut bench);
    let [before, _] = bench.draw();
    for color in colors() {
        let grade = Grade::of(&color).expect("not as it is");
        bench.picture.grade = Some(grade);
        let [images, _] = bench.draw();
        assert!(images.data == before.data, "the eye images keep their own colours");
        for (way, shown) in ways(&bench) {
            let (mut off, mut worst) = ([0.0f64; 3], (0, String::new()));
            for (from, found) in before.data.iter().zip(&shown.data) {
                let expected = grade.applied_to([light(from[0]), light(from[1]), light(from[2])]);
                for i in 0..3 {
                    // In steps of the target, which fall where the encoding says.
                    let exact = encoded(expected[i]);
                    let by = found[i].abs_diff(byte(expected[i]));
                    if by > worst.0 && !(by > 1 && cfg!(target_os = "linux") && is_near(&grade, from, i, found[i])) {
                        worst = (by, format!("{from:?} became {found:?} instead of {expected:?}"));
                    }
                    off[i] += f64::from(f32::from(found[i]) - exact);
                }
                if from[..3] == [0, 0, 0] {
                    assert_eq!(found[..3], [0, 0, 0], "black stays black: {way}, {color:?}");
                }
            }
            assert!(worst.0 <= 1, "{way}, {color:?}: {}", worst.1);
            let off = off.map(|sum| sum / before.data.len() as f64);
            assert!(off.iter().all(|off| off.abs() < 0.2), "{way}, {color:?}: {off:?} on average");
        }
    }
}

/// Mesa's software renderer undoes the encoding only so well that no byte
/// becomes another.  Whether a part of a colour is within a step of what up to
/// half a step more or less in the image gives.
fn is_near(grade: &Grade, from: &[u8; 4], part: usize, found: u8) -> bool {
    let end = |own: f32| {
        let shifted = std::array::from_fn(|i| {
            let by = if i == part { own } else { -own };
            let [below, here, above] = [-1i16, 0, 1].map(|step| light((i16::from(from[i]) + step).clamp(0, 255) as u8));
            here + if by < 0.0 { (here - below) * by } else { (above - here) * by }
        });
        encoded(grade.applied_to(shifted)[part])
    };
    (end(-0.5) - 1.0..=end(0.5) + 1.0).contains(&f32::from(found))
}

/// A light in steps of the encoding, without rounding.
fn encoded(c: f32) -> f32 {
    255.0 * if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

#[test]
fn without_colors_every_bit_stays() {
    let mut bench = Bench::new();
    many_colors(&mut bench);
    assert_eq!(Grade::of(&NATURAL), None);
    let [before, _] = bench.draw();
    for (way, shown) in ways(&bench) {
        assert!(shown.data == before.data, "{way}");
    }
    // Also after there were some.
    bench.picture.grade = Grade::of(&ColorLook::Vivid.config());
    assert!(ways(&bench).iter().all(|(_, shown)| shown.data != before.data));
    bench.picture.grade = None;
    for (way, shown) in ways(&bench) {
        assert!(shown.data == before.data, "{way}");
    }
}

#[test]
fn what_lies_outside_the_picture_stays_black() {
    let mut geometry = super::bench::display();
    // The lens of the left eye shows twice as much as there is.
    geometry.eyes[0].distortion = DistortionGrid::sample(8, 8, |[u, v]| DistortionPoint::identity([u * 2.0 - 0.5, v * 2.0 - 0.5]));
    let mut bench = Bench::with(geometry);
    bench.picture.world = vec![Bench::view(bench.plain([250, 250, 250, 255]), Placement::default())];
    bench.picture.grade = Grade::of(&ColorConfig { brightness: 1.5, gamma: 1.4, contrast: 0.6, warmth: -1.0, ..NATURAL });
    let shown = bench.show([SIDE * 2, SIDE]);
    for (x, y) in (0..40).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
        assert_eq!(shown.at(x, y), [0, 0, 0], "{x}, {y}");
    }
    assert!(shown.at(SIDE / 2, SIDE / 2)[2] > 200);
}

/// By the processor: a good curve for every setting there is.
#[test]
fn no_setting_gives_an_impossible_picture() {
    let steps = [0.0f32, 0.5, 1.0];
    let between = |range: &std::ops::RangeInclusive<f32>, t: f32| range.start() + (range.end() - range.start()) * t;
    use openvrx_config::color::*;
    let ranges = [BRIGHTNESS_RANGE, CONTRAST_RANGE, SATURATION_RANGE, WARMTH_RANGE, GAMMA_RANGE, TINT_RANGE];
    for n in 0..3usize.pow(6) {
        let step = |i: usize| steps[n / 3usize.pow(i as u32) % 3];
        let [brightness, contrast, saturation, warmth, gamma, tint] = std::array::from_fn(|i| between(&ranges[i], step(i)));
        let color = ColorConfig { brightness, contrast, saturation, warmth, gamma, tint };
        let Some(grade) = Grade::of(&color) else { continue };
        assert!(grade.applied_to([0.0; 3]).iter().all(|c| c.abs() < 1e-6), "black stays black: {color:?}");
        let mut last = [0.0f32; 3];
        for shade in 0..=255u8 {
            let found = grade.applied_to([light(shade); 3]);
            assert!(found.iter().all(|c| (0.0..=1.0).contains(c)), "{color:?}: {found:?}");
            // What is brighter stays brighter.
            let bright = |c: [f32; 3]| c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
            assert!(bright(found) >= bright(last) - 1e-6, "{color:?} at {shade}");
            last = found;
        }
        // At least one part of white is all of it, and no more.
        if brightness >= 1.0 && saturation >= 1.0 {
            assert!(last.iter().any(|c| *c > 0.97), "{color:?}: {last:?}");
        }
    }
}

/// What the sliders say: each does what it is called, and a middle grey tells.
#[test]
fn every_slider_does_what_it_is_called() {
    let of = |color: ColorConfig, c: [u8; 3]| Grade::of(&color).expect("not as it is").applied_to(c.map(light)).map(byte);
    let grey = [128; 3];
    let all = |c: [u8; 3], test: &dyn Fn(u8) -> bool| c.iter().all(|c| test(*c));
    assert!(all(of(ColorConfig { brightness: 1.2, ..NATURAL }, grey), &|c| c > 130));
    assert!(all(of(ColorConfig { brightness: 0.8, ..NATURAL }, grey), &|c| c < 120));
    // Contrast leaves the middle and moves what is beside it.
    let strong = ColorConfig { contrast: 1.4, ..NATURAL };
    assert!(all(of(strong, grey), &|c| c.abs_diff(128) <= 1));
    assert!(all(of(strong, [60; 3]), &|c| c < 50) && all(of(strong, [200; 3]), &|c| c > 210));
    assert_eq!((of(strong, [0; 3]), of(strong, [255; 3])), ([0; 3], [255; 3]));
    // Gamma is about the dark parts, and leaves white.
    let lifted = ColorConfig { gamma: 1.4, ..NATURAL };
    assert!(all(of(lifted, [40; 3]), &|c| c > 50) && of(lifted, [255; 3]) == [255; 3]);
    let [r, g, b] = of(ColorConfig { saturation: 0.0, ..NATURAL }, [200, 90, 40]);
    assert!(r == g && g == b);
    let [r, _, b] = of(ColorConfig { warmth: 0.5, ..NATURAL }, grey);
    assert!(r > 130 && b < 123, "{r} {b}");
    let [r, _, b] = of(ColorConfig { warmth: -0.5, ..NATURAL }, grey);
    assert!(r < 126 && b > 133, "{r} {b}");
    let [r, g, b] = of(ColorConfig { tint: 1.0, ..NATURAL }, grey);
    assert!(g < r && g < b);
    let [r, g, b] = of(ColorConfig { tint: -1.0, ..NATURAL }, grey);
    assert!(g > r && g > b);
    // A balance makes a grey neither brighter nor darker.
    for color in [ColorConfig { warmth: 1.0, ..NATURAL }, ColorConfig { warmth: -1.0, ..NATURAL }, ColorConfig { tint: 1.0, ..NATURAL }] {
        let [r, g, b] = of(color, [90; 3]).map(light);
        let bright = r * 0.2126 + g * 0.7152 + b * 0.0722;
        assert!((bright / light(90) - 1.0).abs() < 0.08, "{color:?}: {bright} instead of {}", light(90));
    }
}

/// How long a graphics card takes for it, on a panel and images as large as a
/// headset's.  `OPENVRX_TEST_ON_CARD=1 cargo test ... what_colors_cost --
/// --ignored --nocapture`
#[test]
#[ignore = "measures the PC's graphics card"]
fn what_colors_cost() {
    use crate::renderer::progress::Progress;
    let mut geometry = super::bench::display();
    geometry.recommended_size = [2016, 2240];
    let mut bench = Bench::with(geometry);
    many_colors(&mut bench);
    let size = [2880, 1600];
    let panel = texture(&bench.gpu, TextureRequest { size, format: RGBA8_SRGB, samples: 1, bind: TO_DRAW }).expect("a texture");
    let target = target_view(&bench.gpu, &panel, RGBA8_SRGB, 1).expect("a view");
    let copies = [0, 1].map(|_| Image::new(&bench.gpu, [2016, 2240]).expect("an image"));
    let mut progress = Progress::new(&bench.gpu).expect("time stamps");
    let grades = [None, Grade::of(&ColorLook::Vivid.config())];
    let mut took = vec![Vec::new(); 4];
    // In turn, so that both have the card in the same state.
    for n in 0..1600usize {
        let (grade, direct) = (n % 2, n / 2 % 2);
        bench.picture.grade = grades[grade];
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
        progress.begin();
        if direct == 0 {
            bench.painter.show(&bench.canvas, &target, size).expect("the lens pass works");
        } else {
            for (eye, copy) in copies.iter().enumerate() {
                let whole = [0.0, 0.0, 1.0, 1.0];
                bench.painter.copy_as_shown(bench.canvas.eye(eye), whole, &copy.target, copy.area()).expect("drawing works");
            }
        }
        progress.end().expect("signalling works");
        hand_over(&bench.gpu).expect("it goes to the card");
        let time = loop {
            if let Some((_, time)) = progress.measured() {
                break time;
            }
            std::hint::spin_loop();
        };
        took[direct * 2 + grade].extend(time.filter(|_| n >= 400).map(|time| time.as_secs_f64() * 1e6));
    }
    for (what, mut took) in ["panel, plain", "panel, colours", "two copies, plain", "two copies, colours"].into_iter().zip(took) {
        took.sort_by(f64::total_cmp);
        println!("{what}: {:.1} µs, nine of ten below {:.1}", took[took.len() / 2], took[took.len() * 9 / 10]);
    }
}

/// Every look on one picture: `OVX_LOOKS_FROM` names it, `OVX_LOOKS_INTO` the
/// folder for what comes out.
#[test]
#[ignore = "only makes pictures"]
fn pictures_of_every_look() {
    let of = |name: &str| std::path::PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is missing")));
    let image = image::open(of("OVX_LOOKS_FROM")).expect("a picture").to_rgba8();
    let size = [image.width(), image.height()];
    let mut geometry = super::bench::display();
    geometry.recommended_size = size;
    let mut bench = Bench::with(geometry);
    let texels: Vec<[u8; 4]> = image.pixels().map(|pixel| pixel.0).collect();
    let image = bench.encoded(size, |x, y| texels[(y * size[0] + x) as usize]);
    bench.picture.world = vec![Bench::view(image, Placement::default())];
    let ends = [
        ("brightness-low", ColorConfig { brightness: 0.5, ..NATURAL }),
        ("brightness-high", ColorConfig { brightness: 1.5, ..NATURAL }),
        ("contrast-low", ColorConfig { contrast: 0.6, ..NATURAL }),
        ("contrast-high", ColorConfig { contrast: 1.4, ..NATURAL }),
        ("saturation-high", ColorConfig { saturation: 2.0, ..NATURAL }),
        ("warmth-low", ColorConfig { warmth: -1.0, ..NATURAL }),
        ("warmth-high", ColorConfig { warmth: 1.0, ..NATURAL }),
        ("gamma-low", ColorConfig { gamma: 0.7, ..NATURAL }),
        ("gamma-high", ColorConfig { gamma: 1.4, ..NATURAL }),
        ("tint-low", ColorConfig { tint: -1.0, ..NATURAL }),
        ("tint-high", ColorConfig { tint: 1.0, ..NATURAL }),
    ];
    for (name, color) in ColorLook::ALL.into_iter().map(|look| (look.label(), look.config())).chain(ends) {
        bench.picture.grade = Grade::of(&color);
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
        let shown = Image::new(&bench.gpu, size).expect("an image");
        bench.painter.copy_as_shown(bench.canvas.eye(0), [0.0, 0.0, 1.0, 1.0], &shown.target, shown.area()).expect("drawing works");
        let bytes: Vec<u8> = bench.read(&shown.texture).data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let file = of("OVX_LOOKS_INTO").join(format!("{name}.png"));
        image::save_buffer(file, &bytes, size[0], size[1], image::ColorType::Rgb8).expect("it is saved");
    }
}
