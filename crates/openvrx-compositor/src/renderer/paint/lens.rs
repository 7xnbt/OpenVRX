//! What happens to a finished eye image: the correction for the lenses, and
//! copies in other sizes.

use glam::{Mat4, Quat};
use openvrx_core::display::{DisplayGeometry, Fov};

use super::grade::{program, Grade};
use super::shaders::Program;
use super::targets::Image;
use super::tools::{Depth, Edges, Mesh, Mix, Tools};
use crate::gpu::Gpu;
use crate::lens;
use crate::renderer::backend::{Result, TargetView};

/// `cbuffer Final` of `lens.hlsl`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    from: [f32; 4],
    into: [f32; 4],
    paint: [f32; 4],
    texels: [f32; 4],
}

/// The meshes of a headset's lenses.
pub struct Lenses {
    correction: [Option<Mesh>; 2],
    /// The part of the images they don't show.
    pub hidden: [Option<Mesh>; 2],
}

impl Lenses {
    /// Build them.  May be called from any thread.
    pub fn new(gpu: &Gpu, geometry: &DisplayGeometry) -> Result<Self> {
        let correction = |eye: usize| {
            let mesh = lens::mesh(&geometry.eyes[eye].distortion);
            Mesh::new(gpu, &mesh.vertices, Some(&mesh.indices))
        };
        let hidden = |eye: usize| {
            // The triangles are meant for the images of programs, which are
            // others than the panel's when only its eyes are turned.
            let corners = if geometry.straight_cameras { &[][..] } else { &geometry.eyes[eye].hidden_area[..] };
            // Whole triangles only, and no wild numbers of a driver.
            let usable = corners.len() % 3 == 0 && corners.iter().flatten().all(|v| v.is_finite());
            Mesh::new(gpu, if usable { corners } else { &[][..] }, None)
        };
        Ok(Self { correction: [correction(0)?, correction(1)?], hidden: [hidden(0)?, hidden(1)?] })
    }
}

/// Draw the eye images onto the panel, corrected for the lenses.  `size` is
/// that of the target, which shows the whole panel.
#[allow(clippy::too_many_arguments)]
pub fn correct(
    tools: &Tools,
    lenses: &Lenses,
    geometry: &DisplayGeometry,
    eyes: &[Image; 2],
    grade: Option<&Grade>,
    target: &TargetView,
    size: [u32; 2],
) -> Result<()> {
    let pixel = program(tools, grade, [Program::LensPs, Program::LensGradedPs])?;
    tools.target(Some(target), None, [0.0, 0.0, size[0] as f32, size[1] as f32]);
    tools.clear(target, [0.0, 0.0, 0.0, 1.0]);
    tools.beyond(Edges::Black);
    for (eye, image) in eyes.iter().enumerate() {
        let Some(mesh) = &lenses.correction[eye] else { continue };
        tools.target(Some(target), None, lens::viewport(geometry, eye, size));
        tools.programs(Program::LensVs, pixel, Mix::Replace, Depth::Ignored);
        tools.image(&image.view);
        tools.mesh(mesh);
    }
    tools.no_image();
    tools.beyond(Edges::Same);
    Ok(())
}

/// Show the part `from` (u0, v0, width, height) of an image in the rectangle
/// `into` (x, y, width, height) of a target, in whatever size that is.
pub fn copy(tools: &Tools, image: &Image, from: [f32; 4], grade: Option<&Grade>, target: &TargetView, into: [f32; 4]) -> Result<()> {
    let pixel = program(tools, grade, [Program::CopyPs, Program::CopyGradedPs])?;
    tools.target(Some(target), None, into);
    tools.constants(&Constants {
        from,
        into: [into[0], into[1], 1.0 / into[2].max(1.0), 1.0 / into[3].max(1.0)],
        texels: [image.size[0] as f32, image.size[1] as f32, 0.0, 0.0],
        ..Default::default()
    })?;
    tools.programs(Program::FullVs, pixel, Mix::Replace, Depth::Ignored);
    tools.image(&image.view);
    tools.draw(3);
    tools.no_image();
    Ok(())
}

/// The first part of `cbuffer View` of `view.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ViewConstants {
    eye_from_camera: [f32; 16],
    window: [f32; 4],
    view: [f32; 4],
    into: [f32; 4],
    texels: [f32; 4],
}

/// The edges of a view as the programs take them.
pub(super) fn edges(fov: Fov) -> [f32; 4] {
    [fov.left, fov.up, fov.width(), fov.height()]
}

impl ViewConstants {
    /// See [`turned`].
    pub(super) fn new(size: [u32; 2], seen: Fov, turn: Quat, window: Fov, into: [f32; 4]) -> Self {
        Self {
            eye_from_camera: Mat4::from_quat(turn).to_cols_array(),
            window: edges(window),
            view: edges(seen),
            into: [into[0], into[1], 1.0 / into[2].max(1.0), 1.0 / into[3].max(1.0)],
            texels: [size[0] as f32, size[1] as f32, 0.0, 0.0],
        }
    }
}

/// Show an eye image, which has the view `seen`, as a camera has it that is
/// turned against the eye by `turn` and looks through `window`.
#[allow(clippy::too_many_arguments)]
pub fn turned(
    tools: &Tools,
    image: &Image,
    seen: Fov,
    turn: Quat,
    window: Fov,
    grade: Option<&Grade>,
    target: &TargetView,
    into: [f32; 4],
) -> Result<()> {
    let pixel = program(tools, grade, [Program::CameraViewPs, Program::CameraViewGradedPs])?;
    tools.target(Some(target), None, into);
    tools.constants(&ViewConstants::new(image.size, seen, turn, window, into))?;
    tools.programs(Program::FullVs, pixel, Mix::Replace, Depth::Ignored);
    tools.image(&image.view);
    tools.draw(3);
    tools.no_image();
    Ok(())
}

/// Lay an image of the same size over the current target, with a weight.
pub fn blend(tools: &Tools, image: &Image, weight: f32) -> Result<()> {
    tools.constants(&Constants { paint: [0.0, 0.0, 0.0, weight], ..Default::default() })?;
    tools.programs(Program::FullVs, Program::BlendPs, Mix::Over, Depth::Flat);
    tools.image(&image.view);
    tools.draw(3);
    tools.no_image();
    Ok(())
}

/// Lay a colour, already multiplied by its alpha, over the current target.
pub fn tint(tools: &Tools, color: [f32; 4]) -> Result<()> {
    tools.constants(&Constants { paint: color, ..Default::default() })?;
    tools.programs(Program::FullVs, Program::ColorPs, Mix::Over, Depth::Flat);
    tools.draw(3);
    Ok(())
}
