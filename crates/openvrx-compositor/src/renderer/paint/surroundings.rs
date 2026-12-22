//! What is around the user while no application draws: sky, ground and dunes,
//! or a picture of all directions.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Mat4, Quat, Vec3};
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;
use windows::core::Result;

use super::layers;
use super::shaders::Program;
use super::tools::{Depth, Edges, Mesh, Mix, Tools};
use crate::gpu::Gpu;
use crate::renderer::picture::{Backdrop, Drawn, EyeView, Look, PlaceColors, Shape, Surroundings};

/// `cbuffer Place` of `surroundings.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    place_from_eye: [f32; 16],
    clip_from_place: [f32; 16],
    zenith: [f32; 4],
    horizon: [f32; 4],
    haze: [f32; 4],
    sun_direction: [f32; 4],
    sun_color: [f32; 4],
    sky_light: [f32; 4],
    ground: [f32; 4],
    ground_dark: [f32; 4],
    grid: [f32; 4],
}

/// Part of the light that is left after a metre of air is `exp(-HAZE)`.
const HAZE: f32 = 0.012;
/// Late morning: high enough to be friendly, low enough to shape the dunes.
const SUN_ELEVATION: f32 = 0.98;
/// A little to the left of straight ahead.
const SUN_AZIMUTH: f32 = -0.2;

/// Direction to the sun, in the standing space.
pub fn sun() -> Vec3 {
    Vec3::new(SUN_AZIMUTH.sin() * SUN_ELEVATION.cos(), SUN_ELEVATION.sin(), -SUN_AZIMUTH.cos() * SUN_ELEVATION.cos())
}

/// The sun's light.
pub const SUN_COLOR: [f32; 3] = [1.64, 1.54, 1.40];

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn four(c: [f32; 3], w: f32) -> [f32; 4] {
    [c[0], c[1], c[2], w]
}

/// Light that falls on things from above and from below.
pub fn ambient(colors: &PlaceColors) -> ([f32; 3], [f32; 3]) {
    (mix(colors.sky, colors.horizon, 0.5), colors.ground.map(|c| c * 0.45))
}

/// A corner of the dunes.
#[repr(C)]
#[derive(Clone, Copy)]
struct DuneVertex {
    position: [f32; 3],
    normal: [f32; 3],
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Height of the dunes in a direction, `r` metres away.  They begin beyond
/// the place where the user can walk and close to a ring.
fn dune_height(theta: f32, r: f32) -> f32 {
    // Waves around the ring, each with a phase of its own.  Whole numbers of
    // them, so that the ring has no seam.
    const WAVES: [(f32, f32, f32); 4] = [(3.0, 4.31, 1.27), (7.0, 0.84, 5.02), (13.0, 2.95, 3.38), (23.0, 5.77, 0.46)];
    let (mut n, mut strength) = (0.0, 0.55);
    for (count, phase, phase_r) in WAVES {
        n += strength * (theta * count + phase + (r * 0.11 + phase_r).sin() * 0.8).sin();
        strength *= 0.55;
    }
    let n = n * 0.5 + 0.5;
    smooth(16.0, 30.0, r) * (1.0 - 0.35 * smooth(70.0, 95.0, r)) * (1.2 + 6.5 * n * n)
}

/// The dunes as a mesh, from the outside in: so a dune that lets the one
/// behind it shine through at its foot is drawn after that.
fn dune_mesh() -> (Vec<DuneVertex>, Vec<u32>) {
    const SEGMENTS: u32 = 240;
    const RINGS: u32 = 30;
    const NEAR: f32 = 14.0;
    const FAR: f32 = 100.0;
    let at = |segment: u32, ring: f32| {
        let theta = (segment % SEGMENTS) as f32 / SEGMENTS as f32 * TAU;
        let t = ring / RINGS as f32;
        let r = NEAR + (FAR - NEAR) * t * t;
        Vec3::new(theta.cos() * r, dune_height(theta, r), theta.sin() * r)
    };
    let mut vertices = Vec::with_capacity(((SEGMENTS + 1) * (RINGS + 1)) as usize);
    for ring in 0..=RINGS {
        for segment in 0..=SEGMENTS {
            let across = at(segment + 1, ring as f32) - at(segment + SEGMENTS - 1, ring as f32);
            let outwards = at(segment, ring as f32 + 0.5) - at(segment, (ring as f32 - 0.5).max(0.0));
            let normal = across.cross(outwards).normalize_or(Vec3::Y);
            vertices.push(DuneVertex {
                position: at(segment, ring as f32).to_array(),
                normal: if normal.y < 0.0 { -normal } else { normal }.to_array(),
            });
        }
    }
    let row = SEGMENTS + 1;
    let indices = (0..RINGS)
        .rev()
        .flat_map(|ring| (0..SEGMENTS).map(move |segment| ring * row + segment))
        .flat_map(|a| [a, a + row, a + 1, a + 1, a + row, a + row + 1])
        .collect();
    (vertices, indices)
}

/// The place's geometry.
pub struct Dunes(Option<Mesh>);

impl Dunes {
    /// Put it on the graphics card.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let (vertices, indices) = dune_mesh();
        Ok(Self(Mesh::new(gpu, &vertices, Some(&indices))?))
    }
}

/// Where the six squares of a cube are looked at from its middle: front,
/// back, left, right, top, bottom.  That order is OpenVR's
/// (`SetSkyboxOverride`).  It doesn't say which way up the last two are; here
/// they are upright for somebody who looks to the front and then up or down,
/// as Unity's skyboxes are.
pub fn cube_faces() -> [Quat; 6] {
    [
        Quat::IDENTITY,
        Quat::from_rotation_y(PI),
        Quat::from_rotation_y(FRAC_PI_2),
        Quat::from_rotation_y(-FRAC_PI_2),
        Quat::from_rotation_x(FRAC_PI_2),
        Quat::from_rotation_x(-FRAC_PI_2),
    ]
}

/// Draw the surroundings as an eye sees them.  They cover everything.
pub fn draw(tools: &Tools, dunes: &Dunes, eye: usize, view: &EyeView, clip_from_room: Mat4, place: &Surroundings) -> Result<()> {
    let place_from_eye = place.origin.inverse().then(&view.pose);
    let mut constants = Constants {
        place_from_eye: place_from_eye.matrix().to_cols_array(),
        clip_from_place: (clip_from_room * place.origin.matrix()).to_cols_array(),
        zenith: [0.0, 0.0, 0.0, place.brightness],
        horizon: [0.0; 4],
        haze: [0.0; 4],
        sun_direction: [0.0; 4],
        sun_color: [0.0; 4],
        sky_light: [0.0; 4],
        ground: [0.0; 4],
        ground_dark: [0.0; 4],
        grid: [0.0; 4],
    };
    let full = |program: Program, constants: &Constants| {
        tools.constants(constants)?;
        tools.programs(Program::FullVs, program, Mix::Replace, Depth::Flat);
        tools.draw(3);
        Ok(())
    };
    match &place.backdrop {
        Backdrop::Plain(color) => {
            constants.horizon = four(*color, 0.0);
            full(Program::EmptyPs, &constants)
        }
        Backdrop::Drawn { colors, grid, dunes: with_dunes } => {
            constants.zenith = four(colors.sky, place.brightness);
            constants.horizon = four(colors.horizon, HAZE);
            constants.haze = four(mix(colors.horizon, colors.ground, 0.4), place.seconds);
            constants.sun_direction = sun().extend(0.0).to_array();
            constants.sun_color = four(SUN_COLOR, 0.0);
            constants.sky_light = four(ambient(colors).0, 0.0);
            constants.ground = four(colors.ground, f32::from(u8::from(*grid)));
            constants.ground_dark = four(colors.ground.map(|c| c * 0.66), 0.0);
            constants.grid = four(colors.grid, 0.0);
            full(Program::DrawnPs, &constants)?;
            if let (true, Some(mesh)) = (with_dunes, &dunes.0) {
                tools.programs(Program::DunesVs, Program::DunesPs, Mix::Over, Depth::Solid);
                tools.mesh(mesh);
            }
            Ok(())
        }
        Backdrop::Panorama(eyes) => {
            tools.image(&eyes[eye].view);
            tools.beyond(Edges::Repeat);
            let drawn = full(Program::PanoramaPs, &constants);
            tools.beyond(Edges::Same);
            drawn
        }
        Backdrop::Cube(faces) => {
            for (image, turn) in faces.iter().zip(cube_faces()) {
                let drawn_for = place.origin.then(&Placement::new(Vec3::ZERO, turn));
                let shade = place.brightness;
                let face = Drawn {
                    eye: None,
                    image: image.clone(),
                    look: Look { scale: [shade, shade, shade, 1.0], opaque: true, hard: true, ..Look::default() },
                    // A quarter of the horizon: 45 degrees to each side.
                    shape: Shape::View { fov: Fov { left: -1.0, right: 1.0, up: 1.0, down: -1.0 }, drawn_for },
                };
                layers::draw(tools, view, &face, Depth::Flat)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dunes_leave_room_and_close_to_a_ring() {
        let (vertices, indices) = dune_mesh();
        assert!(indices.iter().all(|i| (*i as usize) < vertices.len()));
        for v in &vertices {
            let r = v.position[0].hypot(v.position[2]);
            assert!(r > 16.0 || v.position[1] < 0.05, "{} m high {r} m away", v.position[1]);
            assert!(v.position[1] < 9.0 && v.normal[1] > 0.0);
        }
        assert!((dune_height(0.0, 40.0) - dune_height(TAU, 40.0)).abs() < 1e-3);
    }

    #[test]
    fn the_faces_of_a_cube_are_where_openvr_puts_them() {
        let towards = cube_faces().map(|turn| (turn * Vec3::NEG_Z).round().to_array());
        let expected =
            [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]].map(|e: [f32; 3]| e);
        assert_eq!(towards, expected);
    }
}
