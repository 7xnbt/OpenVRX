//! What is around the user while no application draws: a picture of all
//! directions, or plain colours.

use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Quat, Vec3};
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;

use super::layers;
use super::shaders::Program;
use super::tools::{Depth, Edges, Mix, Tools};
use crate::renderer::backend::Result;
use crate::renderer::picture::{Backdrop, Drawn, EyeView, Look, Shape, Surroundings};

/// `cbuffer Place` of `surroundings.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    place_from_eye: [f32; 16],
    horizon: [f32; 4],
    ground: [f32; 4],
    grid: [f32; 4],
    dome: [f32; 4],
}

/// Part of the ground's colour that is left after a metre is `exp(-HAZE)`;
/// the rest is the horizon's, so that they meet without an edge.
const HAZE: f32 = 0.012;

fn four(c: [f32; 3], w: f32) -> [f32; 4] {
    [c[0], c[1], c[2], w]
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
pub fn draw(tools: &Tools, eye: usize, view: &EyeView, place: &Surroundings) -> Result<()> {
    let place_from_eye = place.origin.inverse().then(&view.pose);
    let mut constants = Constants {
        place_from_eye: place_from_eye.matrix().to_cols_array(),
        horizon: [0.0, 0.0, 0.0, place.brightness],
        ground: [0.0; 4],
        grid: [0.0; 4],
        dome: [0.0; 4],
    };
    let full = |program: Program, constants: &Constants| {
        tools.constants(constants)?;
        tools.programs(Program::FullVs, program, Mix::Replace, Depth::Flat);
        tools.draw(3);
        Ok(())
    };
    match &place.backdrop {
        Backdrop::Plain(color) => {
            constants.horizon = four(*color, place.brightness);
            full(Program::EmptyPs, &constants)
        }
        Backdrop::Floor { colors, grid } => {
            constants.horizon = four(colors.horizon, place.brightness);
            constants.ground = four(colors.ground, HAZE);
            constants.grid = four(colors.grid, f32::from(u8::from(*grid)));
            full(Program::GroundPs, &constants)
        }
        Backdrop::Panorama(eyes) => {
            tools.image(&eyes[eye].view);
            tools.beyond(Edges::Repeat);
            let drawn = full(Program::PanoramaPs, &constants);
            tools.beyond(Edges::Same);
            drawn
        }
        Backdrop::Dome(image, dome) => {
            constants.dome = [dome.radius, dome.camera_height, 0.0, 0.0];
            tools.image(&image.view);
            tools.beyond(Edges::Repeat);
            let drawn = full(Program::DomePs, &constants);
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
                layers::draw(tools, view, &face, None, Depth::Flat)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_faces_of_a_cube_are_where_openvr_puts_them() {
        let towards = cube_faces().map(|turn| (turn * Vec3::NEG_Z).round().to_array());
        let expected =
            [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]].map(|e: [f32; 3]| e);
        assert_eq!(towards, expected);
    }
}
