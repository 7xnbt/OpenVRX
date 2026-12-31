//! Both eyes' images as one picture, for the VR View.
//!
//! An eye sees farther to its own side than towards the nose.  The picture is
//! what the left eye sees, and the right one adds what lies beyond the edge of
//! that.  The eyes are a few centimetres apart, so what is close is somewhere
//! else for each of them: for the lines to go on across the edge, how close
//! things are there is measured from the images, in rows from top to bottom,
//! and smoothed over time so that nothing jumps.

use glam::{Mat4, Quat, Vec3};
use openvrx_core::display::Fov;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11RenderTargetView, ID3D11ShaderResourceView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_FLOAT;

use super::lens::{edges, ViewConstants};
use super::shaders::Program;
use super::targets::Image;
use super::tools::{plain_view, target_view, texture, Depth, Mix, TextureRequest, Tools};
use crate::gpu::Gpu;

/// Rows along the edge.  As in the program.
pub const ROWS: usize = 32;
/// How many distances are tried for each.  As in the program.
const GUESSES: u32 = 26;
/// How wide the images go over into each other, as a part of one.
const SEAM: f32 = 0.05;
/// How long most of a change of the distances takes, in seconds.
const SETTLES_S: f32 = 0.12;

/// How the two eyes belong together.
#[derive(Debug, Clone, Copy)]
pub struct Eyes {
    /// What each one sees.
    pub fov: [Fov; 2],
    /// From the left one's directions to the right one's.
    pub right_from_left: Quat,
    /// Where the right one is, seen from the left one, in metres.
    pub place: Vec3,
    /// Where the left one's image ends on the right, and the right one's on the
    /// left, in 0..1 of its width and from top to bottom.
    pub ends: [[f32; ROWS]; 2],
}

/// Numbers to draw and to read.
type Plane = (ID3D11RenderTargetView, ID3D11ShaderResourceView);

/// What was measured last.
pub struct Closeness {
    differences: Plane,
    rows: [Plane; 2],
    newest: usize,
    at_ns: Option<u64>,
}

impl Closeness {
    /// Nothing yet.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let plane = |width: u32| -> Result<Plane> {
            let format = DXGI_FORMAT_R16_FLOAT;
            let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
            let texture = texture(gpu, TextureRequest { size: [width, ROWS as u32], format, samples: 1, bind })?;
            Ok((target_view(gpu, &texture, format, 1)?, plain_view(gpu, &texture, format)?))
        };
        Ok(Self { differences: plane(GUESSES)?, rows: [plane(1)?, plane(1)?], newest: 0, at_ns: None })
    }
}

/// `cbuffer View` of `view.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    view: ViewConstants,
    other_from_eye: [f32; 16],
    other_view: [f32; 4],
    other_place: [f32; 4],
    measured: [f32; 4],
    ends: [[f32; ROWS]; 2],
}

/// Show both `images`, which were drawn at `at_ns`, as a camera has them that is
/// turned against the left eye by `turn` and looks through `window`.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    tools: &Tools,
    images: [&Image; 2],
    eyes: &Eyes,
    closeness: &mut Closeness,
    at_ns: u64,
    turn: Quat,
    window: Fov,
    target: &ID3D11RenderTargetView,
    into: [f32; 4],
) -> Result<()> {
    let share = closeness.at_ns.map_or(1.0, |last| 1.0 - (-(at_ns.saturating_sub(last) as f32) / 1e9 / SETTLES_S).exp());
    tools.constants(&Constants {
        view: ViewConstants::new(images[0].size, eyes.fov[0], turn, window, into),
        other_from_eye: Mat4::from_quat(eyes.right_from_left).to_cols_array(),
        other_view: edges(eyes.fov[1]),
        other_place: eyes.place.extend(SEAM).to_array(),
        measured: [share, f32::from(u8::from(closeness.at_ns.is_none())), 0.0, 0.0],
        ends: eyes.ends,
    })?;
    let [left, right] = images.map(|image| Some(&image.view));
    let (before, now) = (&closeness.rows[closeness.newest], &closeness.rows[1 - closeness.newest]);
    let steps = [
        (Program::DifferencePs, &closeness.differences.0, GUESSES, [left, right, None]),
        (Program::ClosenessPs, &now.0, 1, [Some(&closeness.differences.1), None, Some(&before.1)]),
    ];
    for (program, target, width, images) in steps {
        tools.images([None; 3]);
        tools.target(Some(target), None, [0.0, 0.0, width as f32, ROWS as f32]);
        tools.programs(Program::FullVs, program, Mix::Replace, Depth::Ignored);
        tools.images(images);
        tools.draw(3);
    }
    tools.images([None; 3]);

    tools.target(Some(target), None, into);
    tools.programs(Program::FullVs, Program::JoinedPs, Mix::Replace, Depth::Ignored);
    tools.images([left, right, Some(&now.1)]);
    tools.draw(3);
    tools.images([None; 3]);
    (closeness.newest, closeness.at_ns) = (1 - closeness.newest, Some(at_ns));
    Ok(())
}
