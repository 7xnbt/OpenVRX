//! The headset's camera: around the viewer, or on a screen.

use glam::{Mat4, Vec3};
use openvrx_core::camera::{Bend, Lens};
use openvrx_ipc::shared::Placement;

use super::shaders::Program;
use super::tools::{Depth, Mix, Tools};
use crate::renderer::backend::Result;
use crate::renderer::picture::{CameraPicture, CameraPlace, EyeView};

/// `LENS_*` of `camera.hlsl`.
const LENS_UNKNOWN: u32 = 0;
const LENS_STRAIGHT: u32 = 1;
const LENS_FISHEYE: u32 = 2;
/// How far below the head the floor is when there is none, in metres.
const NO_FLOOR: f32 = 1e6;
/// How close to each other floor and wall become one, as a part of how far
/// away the wall is.
const SOFT: f32 = 0.4;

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
    eye: [f32; 4],
    ground: [f32; 4],
    limit: f32,
    kind: u32,
    by_rows: u32,
    unused: f32,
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
        eye: [0.0; 4],
        ground: [0.0; 4],
        limit: 0.0,
        kind: LENS_UNKNOWN,
        by_rows: 0,
        unused: 0.0,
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
        CameraPlace::Around { lens, taken_at, room } => {
            through(lens);
            let middle = room.map_or(Vec3::ZERO, |room| room.middle);
            // Everything is calculated from there: the tracking space's own
            // origin may be far away.
            let from_middle = |taken_at: Placement| {
                let there = Placement::new(taken_at.translation() - middle, taken_at.rotation());
                there.inverse().matrix().to_cols_array()
            };
            [constants.placement, constants.placement_last] = taken_at.map(from_middle);
            constants.by_rows = u32::from(taken_at[0] != taken_at[1]);
            if let Some(room) = room {
                let floor = room.floor.map(|height| height - middle.y);
                constants.eye = (view.pose.translation() - middle).extend(room.distance).to_array();
                constants.ground = [floor.unwrap_or(-NO_FLOOR), if floor.is_some() { 0.0 } else { -NO_FLOOR }, room.distance * SOFT, 0.0];
            }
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
