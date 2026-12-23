//! The headset's camera: around the viewer, or on a screen.

use glam::Mat4;
use openvrx_core::camera::{Bend, Lens};
use windows::core::Result;

use super::shaders::Program;
use super::tools::{Depth, Mix, Tools};
use crate::renderer::picture::{CameraPicture, CameraPlace, EyeView};
use crate::reprojection;

/// `LENS_*` of `camera.hlsl`.
const LENS_UNKNOWN: u32 = 0;
const LENS_STRAIGHT: u32 = 1;
const LENS_FISHEYE: u32 = 2;

/// `cbuffer Camera` of `camera.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    placement: [f32; 16],
    placement_last: [f32; 16],
    bounds: [f32; 4],
    lens: [f32; 4],
    bend: [f32; 4],
    edges: [f32; 4],
    sizes: [f32; 4],
    tone: [f32; 4],
    limit: f32,
    kind: u32,
    unused: [f32; 2],
}

/// Draw the camera's picture as `view` sees it.
pub fn draw(tools: &Tools, view: &EyeView, camera: &CameraPicture) -> Result<()> {
    let [width, height] = camera.image.size.map(|side| side as f32);
    let tone = &camera.tone;
    let mut constants = Constants {
        placement: Mat4::IDENTITY.to_cols_array(),
        placement_last: Mat4::IDENTITY.to_cols_array(),
        bounds: camera.part,
        lens: [0.0; 4],
        bend: [0.0; 4],
        edges: [0.0; 4],
        sizes: [0.0, 0.0, width, height],
        tone: [tone.gain, tone.lift, tone.saturation, tone.opacity.clamp(0.0, 1.0)],
        limit: 0.0,
        kind: LENS_UNKNOWN,
        unused: [0.0; 2],
    };
    let mut through = |lens: &Lens| {
        constants.lens = [lens.focal[0], lens.focal[1], lens.center[0], lens.center[1]];
        constants.limit = lens.limit();
        (constants.kind, constants.bend) = match lens.bend {
            Bend::Straight => (LENS_STRAIGHT, [0.0; 4]),
            Bend::Fisheye(numbers) => (LENS_FISHEYE, numbers),
        };
    };
    let (vertex, pixel, depth, count) = match &camera.place {
        CameraPlace::Around { lens, taken_at } => {
            through(lens);
            let turns = taken_at.map(|taken_at| Mat4::from_mat3(reprojection::turn(&taken_at, &view.pose)).to_cols_array());
            [constants.placement, constants.placement_last] = turns;
            (Program::FullVs, Program::CameraPs, Depth::Flat, 3)
        }
        CameraPlace::Screen { placement, size, lens } => {
            if let Some((lens, shows)) = lens {
                through(lens);
                constants.edges = [shows.left, shows.right, shows.up, shows.down];
            }
            constants.placement = placement.matrix().to_cols_array();
            (constants.sizes[0], constants.sizes[1]) = (size[0], size[1]);
            (Program::CameraScreenVs, Program::CameraScreenPs, Depth::Hides, 4)
        }
    };
    tools.constants(&constants)?;
    tools.programs(vertex, pixel, Mix::Over, depth);
    tools.image(&camera.image.view);
    tools.draw(count);
    Ok(())
}
