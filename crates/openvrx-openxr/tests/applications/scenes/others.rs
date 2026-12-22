//! A program that somebody else wrote, as it is.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use openvrx_compositor::gpu::AdapterChoice;
use openvrx_ipc::shared::{ImageRef, LayerView, LAYER_PROJECTION};
use openvrx_sessions::testing::TestOptions;

use crate::host::{play, Setup};
use crate::world::{Motion, Room, World, HEADSET, LEFT, RIGHT};

/// The program and what to start it with: a list of texts in JSON.
const PROGRAM: &str = "OPENVRX_TEST_OPENXR_PROGRAM";

/// Where to save a small picture of what both eyes get, as a PPM file.
const PICTURE: &str = "OPENVRX_TEST_OPENXR_PICTURE";

/// Longer than this nobody waits for the program.
const PATIENCE: Duration = Duration::from_secs(50);

/// Somewhere to stand, so that the stage has a size.
const ROOM: Room = Room { center: [0.0; 3], yaw: 0.0, size: [3.0, 2.0], floor: 0.0, seat: [0.0, 1.7, 0.0], seat_yaw: 0.0 };

/// Width and height of the picture of an eye.
const SIZE: [u32; 2] = [108, 120];

/// The program gets the same surroundings as those of the other scenes: the
/// test's runtime, its own folder and the validation layer.  The compositor
/// uses the graphics card, as the program will.
#[test]
fn a_program_of_somebody_else_runs() {
    let runtime = TestOptions { adapter: AdapterChoice::First, ..Default::default() };
    play(Setup { runtime, ..Default::default() }, |world| {
        let Ok(line) = std::env::var(PROGRAM) else { world.skip(&format!("{PROGRAM} names no program")) };
        let line: Vec<String> = serde_json::from_str(&line).expect("a list of texts");
        let (program, arguments) = line.split_first().expect("the program's path");
        world.set_room(ROOM);
        for (device, position) in [(HEADSET, [0.0, 1.7, 0.0]), (LEFT, [-0.2, 1.2, -0.4]), (RIGHT, [0.2, 1.3, -0.4])] {
            world.set_motion(device, Motion::at(position));
        }
        let mut command = Command::new(program);
        // What it writes must not get between this process' questions.
        command.args(arguments).stdin(Stdio::null()).stdout(std::io::stderr());
        let mut child = command.spawn().expect("the program starts");
        let start = Instant::now();
        let (mut states, mut frames, mut last) = (Vec::new(), 0, 0);
        let status = loop {
            if let Some(status) = child.try_wait().expect("whether it still runs") {
                break status;
            }
            if start.elapsed() > PATIENCE {
                // It may just have ended by itself.
                let _ = child.kill();
                panic!("the program is still running after {} seconds", PATIENCE.as_secs());
            }
            for [name, _, state] in world.sessions() {
                if states.last() != Some(&state) {
                    eprintln!("after {:.1} s: {name} is {state}", start.elapsed().as_secs_f32());
                    states.push(state);
                }
            }
            if let Some(frame) = world.newest_frame().filter(|frame| frame.display_time_ns != last) {
                last = frame.display_time_ns;
                frames += 1;
                // The first ones may still be empty.
                let eyes = frame.layers().iter().find(|layer| layer.kind == LAYER_PROJECTION).map(|layer| layer.views);
                if let (30, Some(eyes), Some(file)) = (frames, eyes, std::env::var_os(PICTURE)) {
                    match picture(world, &eyes) {
                        Some(picture) => std::fs::write(file, picture).expect("the picture"),
                        None => eprintln!("the program ended before the picture was ready"),
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        eprintln!("the program ended with {status}; at least {frames} frames arrived from it");
        assert!(status.success() && !states.is_empty(), "it failed, or never opened a session");
    });
}

/// Both eyes next to each other, as they are meant to be seen.  It takes a
/// few seconds, and `None` means that the images were gone before.
fn picture(world: &World, eyes: &[LayerView; 2]) -> Option<Vec<u8>> {
    let sizes = eyes.map(|view| [0, 1].map(|axis| extent(world, view.image, axis)));
    let mut file = format!("P6\n{} {}\n255\n", 2 * SIZE[0], SIZE[1]).into_bytes();
    for row in 0..SIZE[1] {
        for (view, size) in eyes.iter().zip(sizes) {
            for column in 0..SIZE[0] {
                let [u0, v0, u1, v1] = view.bounds;
                let part = |from: f32, to: f32, i: u32, of: u32| from + (to - from) * (i as f32 + 0.5) / of as f32;
                let (u, v) = (part(u0, u1, column, SIZE[0]), part(v0, v1, row, SIZE[1]));
                let [x, y] = [u * size[0] as f32, v * size[1] as f32].map(|at| at as u32);
                file.extend(colour(&world.try_pixel(view.image, x, y)?));
            }
        }
    }
    Some(file)
}

/// Width or height of an image: where its pixels end.
fn extent(world: &World, image: ImageRef, axis: usize) -> u32 {
    let is_inside = |at: u32| world.try_pixel(image, if axis == 0 { at } else { 0 }, if axis == 1 { at } else { 0 }).is_some();
    let (mut inside, mut outside) = (0, 1 << 15);
    while outside - inside > 1 {
        let middle = (inside + outside) / 2;
        *(if is_inside(middle) { &mut inside } else { &mut outside }) = middle;
    }
    outside
}

/// Red, green and blue of a pixel: four half floats, or else four bytes.
fn colour(pixel: &[u8]) -> [u8; 3] {
    if pixel.len() != 8 {
        return [pixel[0], pixel[1], pixel[2]];
    }
    [0, 2, 4].map(|at| {
        let bits = u16::from_le_bytes([pixel[at], pixel[at + 1]]);
        let (exponent, fraction) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023) / 1024.0);
        // Too dark to be seen if it has no exponent.
        let linear = if bits >> 15 != 0 || exponent == 0 { 0.0 } else { (1.0 + fraction) * 2f32.powi(exponent - 15) };
        (linear.min(1.0).powf(1.0 / 2.2) * 255.0).round() as u8
    })
}
