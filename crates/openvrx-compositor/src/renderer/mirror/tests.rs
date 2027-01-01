//! The picture for the VR View, drawn and read back.

use glam::Vec3;
use openvrx_core::display::Fov;
use openvrx_ipc::shared::{Placement, MIRROR_BOTH, MIRROR_UPRIGHT, MIRROR_WHOLE};

use super::super::paint::tests::bench::{display, Bench, Pixels};
use super::*;

mod grade;
mod headsets;

const STEADY: MirrorRequest = MirrorRequest {
    view: MIRROR_BOTH,
    width: 128,
    height: 64,
    fps: 90,
    flags: MIRROR_STEADY,
    zoom: 1.0,
    margin: 0.12,
    dead_zone: 1.0,
    speed_inside: 1.0,
    speed_outside: 8.0,
    latency_ms: 0,
};

#[test]
fn no_more_pixels_come_back_than_there_are() {
    let ask = |eyes: usize, width: u32, height: u32| {
        let request = MirrorRequest { width, height, ..MirrorRequest::default() };
        let shape = width as f32 / eyes as f32 / height as f32;
        // Of an eye with square pixels the window shows the middle.
        let pixels = 1512.0 * (shape / (1512.0 / 1680.0)).min(1.0);
        supplied(&request, eyes, shape, pixels)
    };
    // A maximized window shows the middle of the eye.
    assert_eq!(ask(1, 1920, 1080), [1512, 851]);
    assert_eq!(ask(1, 800, 600), [800, 600], "a small one gets what it shows");
    assert_eq!(ask(1, 1000, 5000), [320, 1600], "the shared memory has no more room, and the shape stays");
    assert_eq!(ask(2, 1920, 1080), [1920, 1080], "side by side both fit");
    assert_eq!(ask(2, 3840, 2160), [2560, 1440], "a large monitor gets what the memory holds");
    assert_eq!(supplied(&MirrorRequest::default(), 1, f32::NAN, 0.0)[1], 1);
}

#[test]
fn a_whole_eye_keeps_its_shape_in_every_window() {
    let request = MirrorRequest { width: 1000, height: 400, ..MirrorRequest::default() };
    assert_eq!(supplied(&request, 1, 0.9, 2000.0), [360, 400]);
    assert_eq!(supplied(&MirrorRequest { width: 300, ..request }, 2, 0.9, 2000.0), [300, 167]);
}

/// The VR View on a bench.
struct Viewer {
    bench: Bench,
    view: View,
}

impl Viewer {
    /// The headset shows a program with fine vertical bars, light grey and dark
    /// grey, everywhere: nothing in the picture is black but a border.
    fn new() -> Self {
        Self::of(display())
    }

    /// The same with another headset.
    fn of(mut display: DisplayGeometry) -> Self {
        for (eye, cant) in display.eyes.iter_mut().zip([0.08f32, -0.08]) {
            eye.eye_to_head = Placement::new(Vec3::ZERO, Quat::from_rotation_y(cant)).rows();
        }
        Self { bench: Bench::with(display), view: View::default() }
    }

    /// The head looks there at this time; return what the VR View gets.
    fn look(&mut self, request: MirrorRequest, head: Quat, at_ns: u64) -> Option<Pixels> {
        let bench = &mut self.bench;
        let program = bench.encoded([64, 64], |x, _| if x / 8 % 2 == 0 { [200, 200, 200, 255] } else { [90, 90, 90, 255] });
        let eyes = super::super::plan::eyes_of(&bench.canvas.geometry, &Placement::new(Vec3::ZERO, head));
        // Each eye's picture was drawn for its pose, so it fills the image.
        bench.picture.world = [0, 1].map(|eye| super::super::picture::Drawn { eye: Some(eye), ..Bench::view(program.clone(), eyes[eye].pose) }).into();
        bench.picture.eyes = Some(eyes);
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
        let before = self.view.ring.as_ref().map(|ring| ring.next);
        self.view.draw(&bench.painter, &bench.canvas, request, head, false, at_ns).expect("the view is drawn");
        let ring = self.view.ring.as_mut().expect("pictures of a size");
        if ring.next == before.unwrap_or(0) {
            return None;
        }
        // As if it had arrived.
        ring.slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
        let pixels = bench.read(&ring.small.texture);
        bench.complaints();
        Some(pixels)
    }
}

fn darkest(pixels: &Pixels) -> u8 {
    pixels.data.iter().map(|pixel| pixel[1]).min().unwrap()
}

#[test]
fn a_steadied_picture_shows_no_border_and_no_other_colours() {
    let mut viewer = Viewer::new();
    let usual = [MIRROR_STEADY, MIRROR_STEADY | MIRROR_SYMMETRIC, MIRROR_STEADY | MIRROR_UPRIGHT, MIRROR_STEADY | MIRROR_WHOLE, MIRROR_SYMMETRIC];
    for flags in usual.into_iter().chain(usual.map(|flags| flags | MIRROR_COMBINED)).chain([MIRROR_COMBINED]) {
        for view in [MIRROR_BOTH, MIRROR_LEFT, MIRROR_RIGHT] {
            viewer.view.steady.forget();
            for n in 0..12u64 {
                let t = n as f32 / 11.0;
                let head = Quat::from_rotation_y(t * 0.5) * Quat::from_rotation_x(t * 0.2) * Quat::from_rotation_z(t * 0.4);
                let shown = viewer.look(MirrorRequest { view, flags, ..STEADY }, head, 1_000_000_000 + n * 20_000_000).expect("a picture each time");
                assert!((89..=91).contains(&darkest(&shown)), "flags {flags}, view {view}, picture {n}: {}", darkest(&shown));
                assert!(shown.data.iter().all(|pixel| pixel[1] <= 201 && pixel[3] == 255));
            }
        }
    }
}

/// Eyes that see farther to their own side, as those of a headset do, `apart`
/// metres from each other.
fn wide(apart: f32) -> DisplayGeometry {
    let mut display = display();
    display.recommended_size = [340, 400];
    for (eye, side) in display.eyes.iter_mut().zip([-1.0f32, 1.0]) {
        eye.fov = if side < 0.0 { Fov { left: -1.0, right: 0.7, up: 1.0, down: -1.0 } } else { Fov { left: -0.7, right: 1.0, up: 1.0, down: -1.0 } };
        eye.eye_to_head = Placement::new(Vec3::new(side * apart / 2.0, 0.0, 0.0), Quat::IDENTITY).rows();
    }
    display
}

/// How far two pictures are from each other on average, over the columns of
/// this part of their width.
fn apart(a: &Pixels, b: &Pixels, columns: std::ops::Range<f32>) -> f32 {
    assert_eq!(a.size, b.size);
    let [width, height] = a.size;
    let (from, to) = ((columns.start * width as f32) as u32, (columns.end * width as f32) as u32);
    let off = (0..height).flat_map(|y| (from..to).map(move |x| (x, y))).map(|(x, y)| f32::from(a.at(x, y)[1].abs_diff(b.at(x, y)[1])));
    off.sum::<f32>() / ((to - from) * height) as f32
}

#[test]
fn both_eyes_combined_are_what_one_wide_eye_would_see() {
    // Blocks of any brightness on a wall and on a floor or table before it.
    let block = |x: u32, y: u32| {
        let n = (x / 6).wrapping_mul(7919) ^ (y / 6).wrapping_mul(104_729);
        let grey = 40 + (n.wrapping_mul(2_654_435_761) >> 24) as u8 % 180;
        [grey, grey, grey, 255]
    };
    for (wall, table) in [(1.2f32, 0.8f32), (3.0, 1.5), (30.0, 30.0)] {
        let scene = |bench: &mut Bench| {
            let blocks = bench.encoded([256, 256], block);
            let at = |distance: f32, up: f32, high: f32| Bench::panel(blocks.clone(), [0.0, up * distance, -distance], [3.0 * distance, high * distance]);
            bench.picture.overlays = vec![at(wall, 0.0, 3.0), at(table, -1.0, 1.0)];
        };
        // One eye where the left one is, which sees everything.
        let mut truth = {
            let mut display = display();
            display.recommended_size = [400, 400];
            Bench::with(display)
        };
        scene(&mut truth);
        truth.look(Placement::new(Vec3::new(-0.032, 0.0, 0.0), Quat::IDENTITY));
        let truth = &truth.draw()[0];

        let mut viewer = Viewer { bench: Bench::with(wide(0.064)), view: View::default() };
        scene(&mut viewer.bench);
        let bench = &mut viewer.bench;
        bench.picture.eyes = Some(super::super::plan::eyes_of(&bench.canvas.geometry, &Placement::default()));
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
        let request = MirrorRequest { width: 400, height: 400, flags: MIRROR_COMBINED | MIRROR_WHOLE, ..STEADY };
        let mut shown = None;
        for n in 0..8u64 {
            viewer.view.draw(&bench.painter, &bench.canvas, request, Quat::IDENTITY, false, 1_000_000_000 + n * 33_000_000).expect("the view is drawn");
            let ring = viewer.view.ring.as_mut().expect("pictures of a size");
            ring.slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
            shown = Some(bench.read(&ring.small.texture));
        }
        bench.complaints();
        let shown = shown.unwrap();
        assert_eq!(shown.size, [400, 400]);
        if let Some(folder) = std::env::var_os("OVX_VIEW_PICTURES") {
            for (name, pixels) in [("truth", truth), ("combined", &shown)] {
                let bytes: Vec<u8> = pixels.data.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
                let file = std::path::Path::new(&folder).join(format!("{wall}-{name}.png"));
                image::save_buffer(file, &bytes, 400, 400, image::ColorType::Rgba8).expect("a picture is saved");
            }
        }
        // The left eye's part, the seam, and what the right eye adds.
        let off = [0.0..0.8, 0.8..0.86, 0.86..0.99].map(|columns| apart(&shown, truth, columns));
        assert!(off[0] < 0.5 && off[1] < 2.0 && off[2] < 4.0, "wall at {wall}, table at {table}: {off:?}");
    }
}

#[test]
fn both_eyes_combined_are_one_picture_that_fills_the_window() {
    let mut viewer = Viewer { bench: Bench::with(wide(0.064)), view: View::default() };
    let request = MirrorRequest { width: 320, height: 160, flags: MIRROR_STEADY | MIRROR_COMBINED, ..STEADY };
    let mut size = |request: MirrorRequest, at_ns: u64| {
        viewer.view.ring = None;
        viewer.look(request, Quat::IDENTITY, at_ns).expect("a picture").size
    };
    assert_eq!(size(request, 1_000_000_000), [320, 160]);
    assert_eq!(size(MirrorRequest { flags: MIRROR_WHOLE | MIRROR_COMBINED, ..request }, 2_000_000_000), [160, 160], "as wide as both eyes see");
    // For one eye it says nothing.
    assert_eq!(size(MirrorRequest { view: MIRROR_LEFT, flags: MIRROR_WHOLE | MIRROR_COMBINED, ..request }, 3_000_000_000), [136, 160]);
    assert!(viewer.view.closeness.is_none(), "and what only it needs is let go");
}

#[test]
fn a_small_movement_of_the_head_stays_out_of_the_picture() {
    // Where the world is in the picture: the direction of what is seen in its
    // middle.  A bar moves with it.
    let bright = |pixels: &Pixels| -> f32 {
        let row = pixels.size[0] as usize * pixels.size[1] as usize / 2;
        let row = &pixels.data[row..row + pixels.size[0] as usize];
        row.iter().take(16).map(|pixel| f32::from(pixel[1])).sum::<f32>()
    };
    // The bars stand still in the room, so the program draws them from where it
    // stood: the same image, turned by the compositor.
    let shift = |flags: u32| {
        let mut viewer = Viewer::new();
        let request = MirrorRequest { view: MIRROR_LEFT, width: 64, height: 64, flags, ..STEADY };
        let mut seen = Vec::new();
        for (n, yaw) in [0.0f32, 0.0, 0.006].into_iter().enumerate() {
            let program = viewer.bench.encoded([64, 64], |x, _| if x / 8 % 2 == 0 { [200, 200, 200, 255] } else { [90, 90, 90, 255] });
            let head = Quat::from_rotation_y(yaw);
            let eyes = super::super::plan::eyes_of(&viewer.bench.canvas.geometry, &Placement::new(Vec3::ZERO, head));
            let drawn_for = super::super::plan::eyes_of(&viewer.bench.canvas.geometry, &Placement::default());
            let (bench, view) = (&mut viewer.bench, &mut viewer.view);
            bench.picture.world = vec![Bench::view(program, drawn_for[0].pose)];
            bench.picture.eyes = Some(eyes);
            bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
            view.draw(&bench.painter, &bench.canvas, request, head, false, 1_000_000_000 + n as u64 * 11_111_111).expect("the view is drawn");
            let ring = view.ring.as_mut().expect("pictures of a size");
            ring.slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
            seen.push(bright(&bench.read(&ring.small.texture)));
        }
        assert!((seen[0] - seen[1]).abs() < 1.0 && seen[0] > 16.0 * 85.0, "the same as long as nothing moves, and not black: {seen:?}");
        (seen[2] - seen[1]).abs()
    };
    let (without, with) = (shift(0), shift(MIRROR_STEADY));
    assert!(with < without * 0.15 && without > 5.0, "{with} with, {without} without");
}

#[test]
fn a_picture_that_waits_comes_as_much_later() {
    let mut viewer = Viewer::new();
    let request = MirrorRequest { latency_ms: 50, ..STEADY };
    let came: Vec<bool> = (0..12u64).map(|n| viewer.look(request, Quat::IDENTITY, 1_000_000_000 + n * 11_111_111).is_some()).collect();
    assert_eq!(came.iter().position(|came| *came), Some(5), "after 55 ms: {came:?}");
    assert!(came[5..].iter().all(|came| *came));
    assert!(viewer.view.waiting.kept.len() <= 6 && viewer.view.waiting.spare.len() <= 4, "memory is used again");
    let last = viewer.look(request, Quat::IDENTITY, 1_200_000_000).expect("a picture");
    assert!((89..=91).contains(&darkest(&last)));
    viewer.look(STEADY, Quat::IDENTITY, 1_300_000_000).expect("at once");
    assert!(viewer.view.waiting.kept.is_empty(), "nothing waits any more");
}

#[test]
fn as_many_pictures_come_as_were_asked_for() {
    let (block, mut viewer) = (zeroed(), Viewer::new());
    let block: &MirrorBlock = &block;
    for (hz, fps, wanted) in [(90, 60, 60), (90, 30, 30), (144, 60, 60), (144, 144, 144), (80, 240, 80), (120, 45, 45)] {
        viewer.view = View::default();
        let refresh_ns = 1_000_000_000 / hz;
        let mut count = 0;
        for n in 0..hz {
            let now_ns = 5_000_000_000 + n * refresh_ns;
            block.watch(MirrorRequest { fps, width: 16, height: 8, ..STEADY }, now_ns);
            let Some(request) = viewer.view.wanted(block, now_ns, refresh_ns) else { continue };
            viewer.view.draw(&viewer.bench.painter, &viewer.bench.canvas, request, Quat::IDENTITY, false, now_ns).expect("the view is drawn");
            viewer.view.ring.as_mut().expect("pictures").slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
            count += 1;
        }
        assert!((count as i32 - wanted).abs() <= 1, "{hz} Hz, {fps} asked for: {count}");
    }
    // Nobody looks any more: all of it is let go.
    assert!(viewer.view.wanted(block, 60_000_000_000, 11_111_111).is_none());
    assert!(viewer.view.ring.is_none() && viewer.view.eyes.is_none() && viewer.view.apart.is_none());
}

#[test]
fn nothing_is_wanted_while_all_pictures_are_still_on_their_way() {
    let (block, mut viewer) = (zeroed(), Viewer::new());
    let mut wanted = |n: u64, arrived: bool| {
        let now_ns = 5_000_000_000 + n * 20_000_000;
        block.watch(STEADY, now_ns);
        if let Some(ring) = viewer.view.ring.as_mut().filter(|_| arrived) {
            ring.slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
        }
        let Some(request) = viewer.view.wanted(&block, now_ns, 11_111_111) else { return false };
        viewer.view.draw(&viewer.bench.painter, &viewer.bench.canvas, request, Quat::IDENTITY, false, now_ns).expect("the view is drawn");
        true
    };
    // For what is wanted the eyes may be drawn a second time, without the
    // boundary, so it mustn't be thrown away then.
    assert_eq!([0, 1, 2, 3, 4].map(|n| wanted(n, false)), [true, true, true, false, false]);
    assert!(wanted(5, true), "at once when there is room again");
}

/// Both eyes beside each other and combined, before one of the surroundings and
/// with a picture as a panel in front of it: `OVX_VIEW_PICTURES` names the
/// folder, `OVX_VIEW_PLACE` and `OVX_VIEW_PANEL` the two pictures.
#[test]
#[ignore = "only makes pictures"]
fn pictures_of_both_eyes() {
    use crate::renderer::paint::models;
    use crate::renderer::picture::{Backdrop, Surroundings};
    let of = |name: &str| std::path::PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is missing")));
    let mut display = wide(0.064);
    display.recommended_size = [1800, 1800];
    for (eye, side) in display.eyes.iter_mut().zip([-1.0f32, 1.0]) {
        let [out, nose] = [1.35, 0.95];
        let [left, right] = if side < 0.0 { [-out, nose] } else { [-nose, out] };
        eye.fov = Fov { left, right, up: 1.15, down: -1.15 };
    }
    let mut viewer = Viewer { bench: Bench::with(display), view: View::default() };
    let bench = &mut viewer.bench;
    let load = |name: &str| {
        let image = image::open(of(name)).expect("a picture").to_rgba8();
        openvrx_assets::Rgba { width: image.width(), height: image.height(), pixels: image.into_raw() }
    };
    let [place, panel] = ["OVX_VIEW_PLACE", "OVX_VIEW_PANEL"].map(load);
    let shape = panel.height as f32 / panel.width as f32;
    let [place, panel] = [place, panel].map(|image| models::picture(&bench.gpu, &image).expect("a texture"));
    bench.picture.world_weight = 0.0;
    let origin = Placement::new(Vec3::new(0.0, -1.6, 0.0), Quat::from_rotation_y(0.3));
    bench.picture.surroundings = Some(Surroundings { backdrop: Backdrop::Panorama([place.clone(), place]), origin, brightness: 1.0 });
    bench.picture.dashboard = vec![Bench::panel(panel, [0.0, -0.05, -1.25], [1.3, 1.3 * shape])];
    let head = Quat::from_rotation_y(-0.06) * Quat::from_rotation_x(-0.03);
    bench.picture.eyes = Some(super::super::plan::eyes_of(&bench.canvas.geometry, &Placement::new(Vec3::ZERO, head)));
    bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
    for (name, flags) in [("beside", MIRROR_STEADY), ("combined", MIRROR_STEADY | MIRROR_COMBINED)] {
        for n in 1..8u64 {
            let request = MirrorRequest { width: 1280, height: 720, flags, margin: 0.08, ..STEADY };
            viewer.view.draw(&bench.painter, &bench.canvas, request, head, false, n * 100_000_000).expect("the view is drawn");
            viewer.view.ring.as_mut().expect("pictures").slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
        }
        let pixels = bench.read(&viewer.view.ring.as_ref().expect("pictures").small.texture);
        let bytes: Vec<u8> = pixels.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let file = of("OVX_VIEW_PICTURES").join(format!("eyes-{name}.png"));
        image::save_buffer(file, &bytes, pixels.size[0], pixels.size[1], image::ColorType::Rgb8).expect("a picture is saved");
    }
}

/// What one picture costs in the largest size there is: the graphics card, the
/// compositor's thread that copies it out, and the window that takes it.
/// `OPENVRX_TEST_ON_CARD=1 cargo test --release ... what_a_picture_costs -- --ignored --nocapture`
#[test]
#[ignore = "measures the PC's graphics card"]
fn what_a_picture_costs() {
    use crate::renderer::backend::hand_over;
    use crate::renderer::progress::Progress;
    use std::time::{Duration, Instant};
    let mut display = display();
    display.recommended_size = [2016, 2240];
    let (block, mut viewer) = (zeroed(), Viewer::of(display));
    viewer.look(STEADY, Quat::IDENTITY, 1).expect("the eyes are drawn");
    let mut progress = Progress::new(&viewer.bench.gpu).expect("time stamps");
    let median = |mut took: Vec<Duration>| {
        took.sort();
        took[took.len() / 2]
    };
    let sizes = [[1280, 720], [1920, 1080], [2560, 1600]];
    for (flags, [width, height]) in [MIRROR_STEADY, MIRROR_STEADY | MIRROR_COMBINED].into_iter().flat_map(|flags| sizes.map(|size| (flags, size))) {
        let (mut card, mut out, mut taken) = (Vec::new(), Vec::new(), Vec::new());
        let bytes = vec![128u8; (width * height * 4) as usize];
        // Without a break, or the card slows down between them.
        for n in 1..400u64 {
            viewer.view.ring = None;
            progress.begin();
            let request = MirrorRequest { width, height, flags, ..STEADY };
            viewer.view.draw(&viewer.bench.painter, &viewer.bench.canvas, request, Quat::IDENTITY, false, n * 10_000_000).expect("the view is drawn");
            progress.end().expect("signalling works");
            hand_over(&viewer.bench.gpu).expect("the card has it");
            card.push(loop {
                if let Some((_, took)) = progress.measured() {
                    break took.unwrap_or_default();
                }
                std::hint::spin_loop();
            });
        }
        let card = card.split_off(200);
        for n in 1..20u64 {
            let start = Instant::now();
            assert!(block.publish(width, height, n, |pixels| pixels.copy_from_slice(&bytes)));
            out.push(start.elapsed());
            let start = Instant::now();
            let mut image = Vec::new();
            block.look(0, n, |_, rgba| image = rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2], 255]).collect()).expect("the picture");
            taken.push(start.elapsed());
            assert_eq!(image.len(), (width * height) as usize);
        }
        let got = viewer.view.ring.as_ref().map(|ring| ring.size);
        println!("flags {flags}, {width}x{height}, supplied {got:?}: card {:?}, out {:?}, taken {:?}", median(card), median(out), median(taken));
    }
    // While the picture goes over to other ends of the images, every one of
    // them has another window.
    let eyes = Eye::both(&viewer.bench.canvas.geometry);
    let fitted = |n: u32| {
        let start = Instant::now();
        let rims = [0, 1].map(|eye| eyes[eye].rim().map(|rim: f32| rim.min(0.5) * (1.0 - n as f32 * 1e-3)));
        let mut pair = Pair::new([0, 1].map(|eye| eyes[eye].ending(&rims[eye], [2016, 2240])));
        std::hint::black_box(pair.window(&STEADY, 16.0 / 9.0));
        start.elapsed()
    };
    println!("another window: {:?}", median((0..50).map(fitted).collect()));
}

/// An empty block, which is too large for the stack.
fn zeroed() -> Box<MirrorBlock> {
    // SAFETY: all of a block may be zero, and the layout is that of the box.
    unsafe {
        let memory = std::alloc::alloc_zeroed(std::alloc::Layout::new::<MirrorBlock>()).cast::<MirrorBlock>();
        assert!(!memory.is_null());
        Box::from_raw(memory)
    }
}
