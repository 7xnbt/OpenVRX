//! What moved between two frames moves on.

use openvrx_ipc::shared::Placement;

use super::bench::{close, facing, light, Bench, Pixels, FOV, SIDE};
use crate::reprojection;
use crate::renderer::picture::{Motion, Sampled};

/// Time between two frames, that is two refreshes.
const APART_NS: u64 = 22_000_000;
/// Side of the thing that moves, in pixels.
const THING: f32 = 36.0;

/// Soft spots of light, another in every cell of 12 pixels.
fn spots(x: f32, y: f32, seed: u32) -> f32 {
    let cell = |x: i32, y: i32| {
        let n = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
        let n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
        ((n ^ (n >> 12)) % 1000) as f32 / 1000.0
    };
    let (x, y) = (x / 12.0, y / 12.0);
    let (left, up) = (x.floor(), y.floor());
    let soft = |t: f32| t * t * (3.0 - 2.0 * t);
    let (across, down) = (soft(x - left), soft(y - up));
    let row = |y: i32| cell(left as i32, y) * (1.0 - across) + cell(left as i32 + 1, y) * across;
    row(up as i32) * (1.0 - down) + row(up as i32 + 1) * down
}

/// A dim wall with something bright and red in front, whose middle is at `at`.
fn room(x: f32, y: f32, at: [f32; 2]) -> [u8; 4] {
    let (dx, dy) = (x - at[0], y - at[1]);
    if dx.abs().max(dy.abs()) < THING / 2.0 {
        let c = 150.0 + 105.0 * spots(dx + 100.0, dy + 100.0, 7);
        [c as u8, 30, 30, 255]
    } else {
        let c = (20.0 + 90.0 * spots(x, y, 1)) as u8;
        [c / 4, c, c, 255]
    }
}

struct Show {
    bench: Bench,
    frame: u64,
    drawn_for: Placement,
}

impl Show {
    fn new() -> Self {
        Self { bench: Bench::new(), frame: 0, drawn_for: Placement::default() }
    }

    /// A program's new frame, which is in time.
    fn frame(&mut self, image: Sampled, drawn_for: Placement) -> [Pixels; 2] {
        self.frame += 1;
        self.drawn_for = drawn_for;
        self.bench.picture.world = vec![Bench::view(image, drawn_for)];
        self.after(0.0, 1.0)
    }

    fn room(&mut self, at: [f32; 2]) -> [Pixels; 2] {
        let image = self.bench.encoded([SIDE, SIDE], |x, y| room(x as f32 + 0.5, y as f32 + 0.5, at));
        self.frame(image, Placement::default())
    }

    /// The last frame again, this many frames later.
    fn after(&mut self, frames: f32, strength: f32) -> [Pixels; 2] {
        let drawn_ns = self.frame * APART_NS;
        let lights_up_ns = drawn_ns + (APART_NS as f32 * frames) as u64;
        self.bench.picture.motion = Some(Motion { session: 1, frame: self.frame, drawn_ns, drawn_for: [self.drawn_for; 2], lights_up_ns, strength });
        self.bench.draw()
    }
}

impl Show {
    /// Trust in the movements, 0 to 1, and the part of the differences they
    /// didn't explain.
    fn trust(&self) -> [f32; 2] {
        let half = |low: u8, high: u8| {
            let bits = u16::from_le_bytes([low, high]);
            f32::from(1024 + (bits & 1023)) / 1024.0 * 2f32.powi(i32::from(bits >> 10 & 31) - 15)
        };
        let [a, b, c, d] = self.bench.read(&self.bench.painter.trust().expect("it was used")).all(0, 0);
        [half(a, b), half(c, d)]
    }
}

/// The middle of the red thing.
fn thing(pixels: &Pixels) -> [f32; 2] {
    let (mut sum, mut at) = (0.0, [0.0; 2]);
    for (y, x) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (y, x))) {
        let [r, g, _] = pixels.at(x, y);
        let red = (light(r) - light(g) * 1.5).max(0.0);
        if red > 0.1 {
            sum += 1.0;
            at = [at[0] + x as f32 + 0.5, at[1] + y as f32 + 0.5];
        }
    }
    at.map(|v| v / sum)
}

/// Mean difference between two pictures, but not within `except` pixels of a
/// place or of the edge.
fn differences(a: &Pixels, b: &Pixels, place: [f32; 2], except: f32) -> f32 {
    let (mut sum, mut count) = (0.0, 0.0);
    for (y, x) in (8..SIDE - 8).flat_map(|y| (8..SIDE - 8).map(move |x| (y, x))) {
        if (x as f32 - place[0]).abs().max((y as f32 - place[1]).abs()) > except {
            sum += f32::from(a.at(x, y)[1].abs_diff(b.at(x, y)[1]));
            count += 1.0;
        }
    }
    sum / count
}

#[test]
fn what_moves_moves_on_and_the_rest_stays() {
    // The software renderer takes its time, so one show has it all.
    for way in [[8.0, 0.0], [-5.0, 9.0], [15.0, -4.0], [1.5, 0.5]] {
        let mut show = Show::new();
        let start = [90.0, 105.0];
        let at = |frames: f32| [start[0] + way[0] * frames, start[1] + way[1] * frames];
        show.room(at(0.0));
        let [fresh, _] = show.room(at(1.0));
        let shown = thing(&fresh);
        println!("{way:?}: trust {:.2?}", show.trust());
        assert!((shown[0] - at(1.0)[0]).abs() < 0.6 && (shown[1] - at(1.0)[1]).abs() < 0.6, "a frame that is in time stays as it is");
        for (frames, strength) in [(0.5, 1.0), (1.0, 1.0), (1.0, 0.5), (5.0, 1.0)] {
            let wanted = at(1.0 + f32::min(frames, 1.0) * strength);
            for eye in show.after(frames, strength) {
                let found = thing(&eye);
                println!("{way:?} after {frames} frames at {strength}: {found:.1?} for {wanted:.1?}");
                assert!((found[0] - wanted[0]).abs() < 1.2 && (found[1] - wanted[1]).abs() < 1.2, "{found:?} instead of {wanted:?}");
                let around = THING / 2.0 + 14.0 + way[0].abs().max(way[1].abs());
                assert!(differences(&eye, &fresh, wanted, around) < 1.5, "the wall stays where it is");
            }
        }
    }
}

#[test]
fn turning_the_head_is_no_movement() {
    // The same wall, seen by a head that turns.
    let wall = |yaw: f32| {
        let turn = reprojection::turn(&Placement::default(), &facing(yaw, 0.0));
        move |x: u32, y: u32| {
            let uv = [(x as f32 + 0.5) / SIDE as f32, (y as f32 + 0.5) / SIDE as f32];
            let d = turn * reprojection::direction(FOV, uv);
            let c = (20.0 + 200.0 * spots(300.0 - 100.0 * d.x / d.z, 300.0 + 100.0 * d.y / d.z, 1)) as u8;
            [c, c, c, 255]
        }
    };
    // The picture is turned back by as much as the head turns on, or, if the
    // user doesn't want that, shown as it was drawn.
    for turned in [true, false] {
        let mut show = Show::new();
        for (yaw, seen) in [(0.0, 0.0), (0.08, 0.12)] {
            let image = show.bench.encoded([SIDE, SIDE], wall(yaw));
            show.bench.look(facing(seen, 0.0));
            show.drawn_for = facing(yaw, 0.0);
            show.frame += 1;
            show.bench.picture.world = vec![Bench::view(image, facing(if turned { yaw } else { seen }, 0.0))];
            show.after(0.0, 1.0);
        }
        let [moved, _] = show.after(1.0, 1.0);
        show.bench.picture.motion = None;
        let [still, _] = show.bench.draw();
        let off = differences(&moved, &still, [0.0; 2], 0.0);
        assert!(off < 1.0, "{off}, turned: {turned}");
    }
}

#[test]
fn another_place_or_another_program_moves_nothing() {
    let mut show = Show::new();
    show.room([60.0, 60.0]);
    let elsewhere = show.bench.encoded([SIDE, SIDE], |x, y| {
        let c = (255.0 * spots(x as f32, y as f32, 99)) as u8;
        [c, c, c, 255]
    });
    let [fresh, _] = show.frame(elsewhere, Placement::default());
    let [later, _] = show.after(1.0, 1.0);
    let off = differences(&later, &fresh, [0.0; 2], 0.0);
    println!("another place: trust {:.2?}, {off} away", show.trust());
    assert!(off < 6.0, "nearly nothing is pulled anywhere: {off}");
    // Frames of another program, or after a pause.
    for (session, pause_ns) in [(2, 0), (2, 500_000_000)] {
        let image = show.bench.encoded([SIDE, SIDE], |x, y| room(x as f32, y as f32, [80.0 + 9.0 * session as f32, 90.0]));
        show.bench.picture.world = vec![Bench::view(image, Placement::default())];
        show.frame += 1;
        let drawn_ns = show.frame * APART_NS + pause_ns;
        let motion = |lights_up_ns| Some(Motion { session, frame: show.frame, drawn_ns, drawn_for: [Placement::default(); 2], lights_up_ns, strength: 1.0 });
        show.bench.picture.motion = motion(drawn_ns);
        let [fresh, _] = show.bench.draw();
        show.bench.picture.motion = motion(drawn_ns + APART_NS);
        let [later, _] = show.bench.draw();
        for (x, y) in [(100, 90), (80, 90), (20, 20), (150, 160)] {
            assert_eq!(later.at(x, y), fresh.at(x, y));
        }
        show.bench.picture.motion = None;
    }
}

#[test]
fn one_colour_and_a_part_of_an_image_are_no_trouble() {
    let mut show = Show::new();
    for _ in 0..2 {
        let image = show.bench.plain([40, 90, 200, 255]);
        show.frame(image, Placement::default());
    }
    let [later, _] = show.after(1.0, 1.0);
    close(later.at(100, 100), [40, 90, 200], 1);
    // Both eyes in one image, upside down, as some programs have them.
    for at in [80.0, 88.0] {
        let image = show.bench.encoded([SIDE * 2, SIDE], |x, y| room((x % SIDE) as f32 + 0.5, (SIDE - 1 - y) as f32 + 0.5, [at, 70.0]));
        let mut layer = Bench::view(image, Placement::default());
        layer.look.bounds = [0.5, 1.0, 1.0, 0.0];
        show.bench.picture.world = vec![layer];
        show.frame += 1;
        show.after(0.0, 1.0);
    }
    let found = thing(&show.after(1.0, 1.0)[0]);
    assert!((found[0] - 96.0).abs() < 1.2 && (found[1] - 70.0).abs() < 1.2, "{found:?}");
}

/// How long a graphics card takes for it, with images as large as a headset's.
/// `OPENVRX_TEST_ON_CARD=1 cargo test ... what_it_costs -- --ignored --nocapture`
#[test]
#[ignore = "measures the PC's graphics card"]
fn what_it_costs() {
    use crate::renderer::progress::Progress;
    let mut geometry = super::bench::display();
    geometry.recommended_size = [2016, 2240];
    let mut show = Show { bench: Bench::with(geometry), frame: 0, drawn_for: Placement::default() };
    let size = [2016, 2240];
    let images = [0.0, 60.0].map(|at| show.bench.encoded(size, |x, y| room(x as f32 / 8.0, y as f32 / 8.0, [90.0 + at / 8.0, 90.0])));
    let mut progress = Progress::new(&show.bench.gpu).expect("time stamps");
    for (what, smoothed, frames) in [("without", false, 0.0), ("a new frame", true, 0.0), ("a late one", true, 1.0)] {
        let mut took = Vec::new();
        for n in 0..60 {
            if frames == 0.0 {
                show.frame += 1;
            }
            show.bench.picture.world = vec![Bench::view(images[show.frame as usize % 2].clone(), Placement::default())];
            let drawn_ns = show.frame * APART_NS;
            let lights_up_ns = drawn_ns + (APART_NS as f32 * frames) as u64;
            show.bench.picture.motion = smoothed.then_some(Motion {
                session: 1,
                frame: show.frame,
                drawn_ns,
                drawn_for: [Placement::default(); 2],
                lights_up_ns,
                strength: 1.0,
            });
            progress.begin();
            show.bench.painter.draw(&show.bench.canvas, &show.bench.picture).expect("drawing works");
            progress.end().expect("signalling works");
            // SAFETY: plain COM call on this thread's context.
            unsafe { show.bench.gpu.context.Flush() };
            let time = loop {
                if let Some((_, time)) = progress.measured() {
                    break time;
                }
                std::thread::yield_now();
            };
            took.extend(time.filter(|_| n >= 10).map(|t| t.as_secs_f64() * 1000.0));
        }
        took.sort_by(f64::total_cmp);
        println!("{what}: {:.3} ms, at most {:.3}", took[took.len() / 2], took[took.len() - 1]);
    }
}
