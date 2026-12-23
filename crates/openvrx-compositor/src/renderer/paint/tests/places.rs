//! The surroundings: plain colours, pictures of all directions, and the six
//! squares of a cube.

use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Quat, Vec3};
use openvrx_ipc::shared::Placement;

use super::bench::{byte, close, facing, light, Bench};
use crate::renderer::picture::{Backdrop, PlaceColors, Sampled, Surroundings};

/// Colours of a day, which are easy to tell apart.
fn colors() -> PlaceColors {
    let color = |r, g, b| [light(r), light(g), light(b)];
    PlaceColors {
        horizon: color(0xAC, 0xD1, 0xE9),
        ground: color(0xE8, 0xD0, 0xA9),
        grid: color(0x6D, 0x92, 0x9B),
    }
}

fn place(backdrop: Backdrop) -> Surroundings {
    Surroundings { backdrop, origin: Placement::new(Vec3::new(0.0, -1.7, 0.0), Quat::IDENTITY), brightness: 1.0 }
}

fn surrounded(backdrop: Backdrop) -> Bench {
    let mut bench = Bench::new();
    bench.picture.world_weight = 0.0;
    bench.picture.surroundings = Some(place(backdrop));
    bench
}

#[test]
fn nothing_but_a_colour_is_exactly_that_colour() {
    let mut bench = surrounded(Backdrop::Plain([245u8, 250, 250].map(light)));
    let [eye, _] = bench.draw();
    assert_eq!((eye.at(0, 0), eye.at(100, 199)), ([245, 250, 250], [245, 250, 250]));
    bench.picture.surroundings.as_mut().expect("surroundings").brightness = 0.5;
    close(bench.draw()[0].at(3, 3), [byte(light(245) * 0.5), byte(light(250) * 0.5), byte(light(250) * 0.5)], 1);
}

#[test]
fn without_a_picture_there_are_the_chosen_colours_and_nothing_else() {
    let mut bench = surrounded(Backdrop::Floor { colors: colors(), grid: false });
    // The horizon's colour everywhere above it, whichever way one looks.
    for (yaw, pitch) in [(0.0, 0.9), (0.9, 1.4), (3.0, 0.9), (4.5, 1.1)] {
        bench.look(facing(yaw, pitch));
        let [eye, _] = bench.draw();
        for (x, y) in [(3, 3), (100, 100), (196, 3)] {
            close(eye.at(x, y), [0xAC, 0xD1, 0xE9], 2);
        }
    }
    // The ground's at one's feet.
    bench.look(facing(0.9, -FRAC_PI_2));
    close(bench.draw()[0].at(100, 100), [0xE8, 0xD0, 0xA9], 4);
    // They blend where they meet: the reds are 60 apart, and even in these
    // rows, which are half a degree each, it takes several of them.
    bench.look(facing(0.9, 0.0));
    let [eye, _] = bench.draw();
    for y in 1..200 {
        close(eye.at(100, y), eye.at(100, y - 1), 20);
    }
}

#[test]
fn the_grid_is_on_the_rooms_floor() {
    // Looking straight down from two heights, somewhere in the tracking
    // space: the lines, a metre apart, are where they would be on a floor
    // that is really there.
    for height in [1.0f32, 1.8] {
        let seen = |grid| {
            let mut bench = surrounded(Backdrop::Floor { colors: colors(), grid });
            bench.picture.surroundings.as_mut().expect("surroundings").origin = Placement::new(Vec3::new(5.0, -height, 2.0), Quat::IDENTITY);
            bench.look(Placement::new(Vec3::new(5.0, 0.0, 2.0), Quat::from_rotation_x(-FRAC_PI_2)));
            bench.draw().into_iter().next().expect("the left eye")
        };
        let (with, bare) = (seen(true), seen(false));
        let darker = |x: u32| f32::from(bare.at(x, 80)[0]) - f32::from(with.at(x, 80)[0]);
        let around = |x: f32| (x as u32 - 2..x as u32 + 2).map(darker).sum::<f32>();
        assert!(around(100.0) > 15.0, "{}", around(100.0));
        if height > 1.0 {
            assert!(around((100.0 + 100.0 / height).round()) > 10.0, "{}", around((100.0 + 100.0 / height).round()));
        }
        assert_eq!(around((100.0 + 50.0 / height).round()), 0.0);
    }
}

fn directions(bench: &Bench) -> Sampled {
    // One colour per sixth of the horizon, darker below it.
    let hues = [[255, 0, 0], [255, 255, 0], [0, 255, 0], [0, 255, 255], [0, 0, 255], [255, 0, 255]];
    bench.encoded([240, 120], |x, y| {
        let [r, g, b]: [u8; 3] = hues[(x / 40) as usize];
        let shade = |c: u8| if y < 60 { c } else { c / 2 };
        [shade(r), shade(g), shade(b), 255]
    })
}

#[test]
fn a_panorama_has_its_middle_ahead_and_no_seam_behind() {
    let mut bench = surrounded(Backdrop::Plain([0.0; 3]));
    let image = directions(&bench);
    bench.picture.surroundings = Some(place(Backdrop::Panorama([image.clone(), image])));
    // The picture's middle is the edge between its third and fourth part.
    let ahead = bench.draw()[0].at(95, 60);
    close(ahead, [0, 255, 0], 2);
    close(bench.draw()[0].at(105, 60), [0, 255, 255], 2);
    close(bench.draw()[0].at(105, 140), [0, 128, 128], 2);
    // To the right, then behind, where its left and right edge meet.
    bench.look(facing(-FRAC_PI_2, 0.0));
    close(bench.draw()[0].at(100, 60), [0, 0, 255], 2);
    bench.look(facing(PI, 0.0));
    let [behind, _] = bench.draw();
    close(behind.at(95, 60), [255, 0, 255], 2);
    close(behind.at(105, 60), [255, 0, 0], 2);
}

#[test]
fn a_panorama_for_each_eye_is_seen_by_that_eye() {
    let mut bench = surrounded(Backdrop::Plain([0.0; 3]));
    let eyes = [bench.plain([200, 0, 0, 255]), bench.plain([0, 0, 200, 255])];
    bench.picture.surroundings = Some(place(Backdrop::Panorama(eyes)));
    let [left, right] = bench.draw();
    close(left.at(50, 50), [200, 0, 0], 1);
    close(right.at(50, 50), [0, 0, 200], 1);
}

/// A square whose upper left quarter is brighter than the rest.
fn square(bench: &Bench, color: [u8; 3]) -> Sampled {
    bench.encoded([64, 64], |x, y| {
        let part = |c: u8| if x < 32 && y < 32 { c } else { c / 2 };
        [part(color[0]), part(color[1]), part(color[2]), 255]
    })
}

#[test]
fn the_six_squares_of_a_cube_are_where_openvr_puts_them() {
    let mut bench = surrounded(Backdrop::Plain([0.0; 3]));
    // Front, back, left, right, top, bottom.
    let hues = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [0, 255, 255], [255, 0, 255]];
    bench.picture.surroundings = Some(place(Backdrop::Cube(hues.map(|c| square(&bench, c)))));
    let looks = [facing(0.0, 0.0), facing(PI, 0.0), facing(FRAC_PI_2, 0.0), facing(-FRAC_PI_2, 0.0), facing(0.0, FRAC_PI_2), facing(0.0, -FRAC_PI_2)];
    for (look, hue) in looks.into_iter().zip(hues) {
        bench.look(look);
        let [eye, _] = bench.draw();
        close(eye.at(50, 50), hue, 1);
        close(eye.at(150, 50), hue.map(|c: u8| c / 2), 1);
        close(eye.at(50, 150), hue.map(|c: u8| c / 2), 1);
    }
}

#[test]
fn the_squares_of_a_cube_meet_without_a_gap() {
    let mut bench = surrounded(Backdrop::Plain([0.0; 3]));
    let faces = [0; 6].map(|_| bench.plain([180, 180, 180, 255]));
    bench.picture.surroundings = Some(place(Backdrop::Cube(faces)));
    for (yaw, pitch) in [(0.7, 0.5), (FRAC_PI_2 / 2.0, 0.6), (2.5, -0.7), (-1.1, 1.2)] {
        bench.look(facing(yaw, pitch));
        let [eye, _] = bench.draw();
        for (x, y) in (0..200).flat_map(|x| (0..200).map(move |y| (x, y))) {
            close(eye.at(x, y), [180; 3], 1);
        }
    }
}
