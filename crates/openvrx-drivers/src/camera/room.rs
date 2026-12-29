//! A made-up room, a head that moves in it, and the pair of cameras on that
//! head, for tests: everything they are compared with is known exactly.

use std::f32::consts::TAU;

use glam::{Affine3A, Quat, Vec3};
use openvrx_core::camera::{Bend, CameraInfo, FrameLayout, Lens};
use openvrx_core::pose::Pose;

use super::clock::tests::Dice;

pub const S: u64 = 1_000_000_000;
/// The moment on the shared clock at which everything begins.
pub const START: u64 = 100 * S;

/// The lens of the cameras of a headset like those with Windows Mixed
/// Reality, as a driver describes it.
pub const NUMBERS: [f32; 4] = [0.19, 0.023, -0.19, 0.07];

/// A room of four by five metres that is 2.6 high, with boxes in it.
pub struct Room {
    /// Corners of the room, and of what stands in it.
    pub walls: [Vec3; 2],
    pub boxes: Vec<[Vec3; 2]>,
    /// Without small patterns, for cameras with few pixels.
    pub smooth: bool,
}

impl Room {
    pub fn new() -> Self {
        let boxes = vec![
            // A table in front, a cupboard to the left, a chair to the right.
            [Vec3::new(-0.5, 0.0, -1.7), Vec3::new(0.5, 0.75, -1.1)],
            [Vec3::new(-2.0, 0.0, -2.0), Vec3::new(-1.3, 1.9, -1.0)],
            [Vec3::new(0.9, 0.0, -1.0), Vec3::new(1.4, 0.9, -0.5)],
        ];
        Self { walls: [Vec3::new(-2.0, 0.0, -2.5), Vec3::new(2.0, 2.6, 2.5)], boxes, smooth: false }
    }

    /// The same without anything in it, so many times as large.
    pub fn empty(times: f32) -> Self {
        let Self { walls, .. } = Self::new();
        Self { walls: walls.map(|corner| corner * times), boxes: Vec::new(), smooth: false }
    }

    /// How far away what one sees from here in this direction is.
    pub fn far(&self, from: Vec3, d: Vec3) -> f32 {
        let one = d.recip();
        let to = |corner: Vec3| (corner - from) * one;
        let (low, high) = (to(self.walls[0]), to(self.walls[1]));
        let mut far = low.max(high).min_element();
        for corners in &self.boxes {
            let (low, high) = (to(corners[0]), to(corners[1]));
            let (near, end) = (low.min(high).max_element(), low.max(high).min_element());
            if near > 0.0 && near < end {
                far = far.min(near);
            }
        }
        far
    }

    /// How bright what one sees is, 0 to 255: large and small things.
    pub fn light(&self, from: Vec3, d: Vec3) -> f32 {
        let at = from + d * self.far(from, d);
        let wave = |across: Vec3, start: f32| (at.dot(across) + start).sin();
        let large = wave(Vec3::new(2.1, 1.3, -1.7), 0.3) + wave(Vec3::new(-3.7, 2.9, 4.3), 1.0);
        let small = wave(Vec3::new(11.0, 5.0, 7.0), 2.0) * wave(Vec3::new(-6.0, 13.0, 9.0), 0.0);
        let fine = if self.smooth { 0.0 } else { wave(Vec3::new(27.0, -19.0, 5.0), 1.0) * wave(Vec3::new(7.0, 23.0, -29.0), 0.5) };
        128.0 + 22.0 * large + 35.0 * small + 25.0 * fine
    }
}

/// How somebody looks around: turns from one place to another, with a rest
/// now and then, and a slow sway.  Never twice the same.
pub struct Head {
    /// When each move ends, in seconds, and where to: yaw, pitch and the step
    /// aside and ahead.
    moves: Vec<(f32, [f32; 4])>,
    /// How long each move takes at the start of its time.
    quick: f32,
}

impl Head {
    /// `lively`: 1 is somebody who looks around quickly, up to about 200
    /// degrees a second; a third of it, somebody who takes his time.
    pub fn new(seed: u64, lively: f32) -> Self {
        let mut dice = Dice(seed);
        let mut roll = |from: f32, to: f32| from + (to - from) * dice.roll() as f32;
        let quick = 0.5 / lively.clamp(0.4, 1.0);
        let (mut at, mut moves) = (0.0, vec![(0.0, [0.0; 4])]);
        for _ in 0..400 {
            // Never before the last move is over: no head jumps.
            at += quick + roll(0.0, 0.9);
            // Now and then somebody looks at one thing for a while.
            let rests = roll(0.0, 1.0) < 0.2;
            let last = moves[moves.len() - 1].1;
            let to = [roll(-0.9, 0.9) * lively, roll(-0.45, 0.25) * lively, roll(-0.3, 0.3), roll(-0.3, 0.3)];
            moves.push((at, if rests { last } else { to }));
        }
        Self { moves, quick }
    }

    fn posture(&self, at_ns: u64) -> (Quat, Vec3) {
        let t = (at_ns as i64 - START as i64) as f32 / 1e9;
        let next = self.moves.partition_point(|(end, _)| *end <= t).clamp(1, self.moves.len() - 1);
        let ((start, from), (_, to)) = (self.moves[next - 1], self.moves[next]);
        // As smooth as an arm or a head moves.
        let part = ((t - start) / self.quick).clamp(0.0, 1.0);
        let part = part * part * part * (10.0 + part * (6.0 * part - 15.0));
        let [yaw, pitch, aside, ahead] = [0, 1, 2, 3].map(|i| from[i] + (to[i] - from[i]) * part);
        let sway = 0.01 * (TAU * 0.4 * t).sin();
        let turn = Quat::from_rotation_y(yaw + sway) * Quat::from_rotation_x(pitch - 0.1 + sway * 0.7) * Quat::from_rotation_z(yaw * 0.08);
        // On a neck.
        (turn, Vec3::new(aside, 1.5, 0.5 + ahead) + turn * Vec3::new(0.0, 0.12, -0.1))
    }

    pub fn pose(&self, at_ns: u64) -> Pose {
        let (orientation, position) = self.posture(at_ns);
        let [(before, from), (after, to)] = [at_ns - 500_000, at_ns + 500_000].map(|ns| self.posture(ns));
        Pose {
            orientation,
            position,
            linear_velocity: (to - from) * 1000.0,
            angular_velocity: (after * before.inverse()).to_scaled_axis() * 1000.0,
            ..Pose::identity_valid()
        }
    }
}

/// Two cameras side by side that are farther apart than eyes and look
/// outwards and down.
pub struct Pair {
    pub info: CameraInfo,
    /// Of the whole picture.
    pub size: [u32; 2],
    /// So many pixels each way show the same, to be filmed quickly.
    block: usize,
    rays: [Vec<Vec3>; 2],
    /// How much of the light the sensor gets, and its noise (0 to 255).
    pub light: f32,
    pub noise: f32,
}

impl Pair {
    /// With pictures as large as real ones, or smaller by a whole number.
    pub fn new(smaller: u32, block: usize) -> Self {
        let size = [1280 / smaller, 480 / smaller];
        let lens = |focal: f32, center: [f32; 2]| {
            let [focal, x, y] = [focal, center[0], center[1]].map(|v| v / smaller as f32);
            Lens::from_pixels([focal; 2], [x, y], [size[0] / 2, size[1]], Bend::Fisheye(NUMBERS)).unwrap()
        };
        let place = |side: f32| {
            let turn = Quat::from_rotation_y(-side * 0.436) * Quat::from_rotation_x(-0.37) * Quat::from_rotation_z(side * 0.02);
            Affine3A::from_rotation_translation(turn, Vec3::new(side * 0.06, 0.0, -0.062))
        };
        let info = CameraInfo {
            layout: FrameLayout::LeftRight,
            lens: [Some(lens(269.0, [321.3, 233.0])), Some(lens(267.6, [319.7, 225.2]))],
            to_head: [Some(place(-1.0)), Some(place(1.0))],
        };
        let rays = [0, 1].map(|camera: usize| {
            let lens = info.lens[camera].unwrap();
            let (across, down) = (size[0] as usize / 2 / block, size[1] as usize / block);
            let middle = |at: usize| (at as f32 + 0.5) * block as f32;
            (0..across * down)
                .map(|at| {
                    let at = [middle(at % across) / (size[0] / 2) as f32, middle(at / across) / size[1] as f32];
                    // Outside of the lens it is dark.
                    lens.direction(at).unwrap_or(Vec3::ZERO)
                })
                .collect()
        });
        Self { info, size, block, rays, light: 1.0, noise: 6.0 }
    }

    /// What the cameras send of a room at this moment.
    pub fn film(&self, room: &Room, head: &Pose, dice: &mut Dice) -> Vec<u8> {
        let head = Affine3A::from_rotation_translation(head.orientation, head.position);
        let (across, down) = (self.size[0] as usize / 2 / self.block, self.size[1] as usize / self.block);
        let mut rgba = vec![255u8; self.size[0] as usize * self.size[1] as usize * 4];
        for (camera, rays) in self.rays.iter().enumerate() {
            let place = head * self.info.to_head[camera].unwrap();
            for (at, ray) in rays.iter().enumerate() {
                let seen = if *ray == Vec3::ZERO { 0.0 } else { room.light(place.translation.into(), place.transform_vector3(*ray)) };
                let light = (seen * self.light + (dice.roll() as f32 - 0.5) * 2.0 * self.noise).clamp(0.0, 255.0) as u8;
                let (x, y) = (at % across + camera * across, at / across);
                for row in 0..self.block {
                    let start = ((y * self.block + row) * self.size[0] as usize + x * self.block) * 4;
                    rgba[start..start + self.block * 4].chunks_exact_mut(4).for_each(|texel| texel[..3].fill(light));
                }
            }
            debug_assert_eq!(rays.len(), across * down);
        }
        rgba
    }
}
