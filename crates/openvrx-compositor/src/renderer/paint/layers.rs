//! Images of programs: views, panels and spheres.

use std::f32::consts::TAU;

use glam::Mat4;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;

use super::shaders::Program;
use super::tools::{Depth, Mix, Tools};
use crate::renderer::picture::{Drawn, EyeView, Shape};
use crate::reprojection;

const HOW_OPAQUE: u32 = 1;
const HOW_STRAIGHT: u32 = 2;
const HOW_ENCODED: u32 = 4;
const HOW_HARD: u32 = 8;
const HOW_MOVED: u32 = 16;

/// Angle of a bent panel that one flat strip stands for.  On a panel one
/// metre away that is off by a third of a millimetre at most.
const STRIP_ANGLE: f32 = 0.05;

/// `cbuffer Layer` of `layers.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    placement: [f32; 16],
    bounds: [f32; 4],
    angles: [f32; 4],
    shape: [f32; 4],
    scale: [f32; 4],
    bias: [f32; 4],
    texels: [f32; 4],
    how: [u32; 4],
}

/// Number of flat strips that stand for a panel of this width and bend.
fn strips(width: f32, bend: f32) -> u32 {
    if bend <= 0.0 {
        return 1;
    }
    ((width * bend).min(TAU) / STRIP_ANGLE).ceil().max(1.0) as u32
}

/// Draw an image as `view` sees it.  `shift` says where the places of a whole
/// view have moved from since it was drawn ([`super::motion`]).
pub fn draw(tools: &Tools, view: &EyeView, layer: &Drawn, shift: Option<&ID3D11ShaderResourceView>, depth: Depth) -> Result<()> {
    let look = &layer.look;
    let flag = |set: bool, flag: u32| if set { flag } else { 0 };
    let mut constants = Constants {
        placement: Mat4::IDENTITY.to_cols_array(),
        bounds: look.bounds,
        angles: [0.0; 4],
        shape: [0.0; 4],
        scale: look.scale,
        bias: look.bias,
        texels: [layer.image.size[0] as f32, layer.image.size[1] as f32, look.opacity.clamp(0.0, 1.0), layer.image.mips as f32],
        how: [
            flag(look.opaque, HOW_OPAQUE)
                | flag(look.straight, HOW_STRAIGHT)
                | flag(layer.image.encoded, HOW_ENCODED)
                | flag(look.hard, HOW_HARD)
                | flag(shift.is_some(), HOW_MOVED),
            0,
            0,
            0,
        ],
    };
    let (vertex, pixel, count) = match layer.shape {
        Shape::View { fov, drawn_for } => {
            constants.placement = Mat4::from_mat3(reprojection::turn(&drawn_for, &view.pose)).to_cols_array();
            constants.angles = [fov.left, fov.right, fov.up, fov.down];
            (Program::FullVs, Program::ViewPs, 3)
        }
        Shape::Panel { placement, size, bend, tilt } => {
            let strips = strips(size[0], bend);
            constants.placement = placement.matrix().to_cols_array();
            constants.angles = [tilt.sin(), tilt.cos(), 0.0, 0.0];
            constants.shape = [size[0], size[1], bend.max(0.0), strips as f32];
            (Program::PanelVs, Program::PanelPs, (strips + 1) * 2)
        }
        Shape::Sphere { placement, radius, across, upper, lower } => {
            constants.placement = placement.inverse().then(&view.pose).matrix().to_cols_array();
            constants.angles = [across, upper, lower, radius];
            (Program::FullVs, Program::GlobePs, 3)
        }
    };
    tools.constants(&constants)?;
    tools.programs(vertex, pixel, Mix::Over, depth);
    tools.image(&layer.image.view);
    if shift.is_some() {
        tools.shift(shift);
    }
    tools.draw(count);
    if shift.is_some() {
        tools.shift(None);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bent_panels_are_cut_finely_enough() {
        assert_eq!(strips(2.0, 0.0), 1);
        // A quarter of a circle of one metre radius.
        assert_eq!(strips(TAU / 4.0, 1.0), 32);
        // A closed cylinder doesn't go round twice.
        assert_eq!(strips(100.0, 1.0), strips(TAU, 1.0));
    }
}
