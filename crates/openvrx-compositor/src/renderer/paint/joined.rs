//! Both eyes' images as one picture, for the VR View.
//!
//! An eye sees farther to its own side than towards the nose.  The picture is
//! what the left eye sees, and the right one adds what lies beyond the edge of
//! that, which is where its lens or the program leaves the rest black.  The eyes
//! are a few centimetres apart, so what is close is somewhere else for each of
//! them: for the lines to go on across the edge, how close things are there is
//! measured from the images, in rows from top to bottom, and smoothed over time
//! so that nothing jumps.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec2, Vec3};
use openvrx_core::display::Fov;

use super::grade::{program, Grade};
use super::lens::{edges, ViewConstants};
use super::shaders::Program;
use super::targets::Image;
use super::tools::{fill, fillable, plain_view, target_view, texture, Depth, Level, Mix, TextureRequest, Tools};
use crate::gpu::Gpu;
use crate::renderer::backend::{ImageView, Result, TargetView, Texture, R16F, RG16S, TO_DRAW_AND_LOOK};

/// Rows along the edge.  As in the program.
pub const ROWS: usize = 32;
/// Places across an image, and down, for which it is said how far inside of its
/// outline they are ([`Eyes::inside`]).
pub const SPOTS: usize = 64;
/// How far beyond the image they go on every side, as a part of it.  As in the
/// program.
pub const AROUND_IMAGE: f32 = 0.125;
/// How many distances are tried for each.  As in the program.
const GUESSES: u32 = 26;
/// How wide the images go over into each other, as a part of one.
const SEAM: f32 = 0.05;
/// How long most of a change of the distances takes, in seconds.
const SETTLES_S: f32 = 0.12;

/// How the two eyes belong together.
#[derive(Debug, Clone)]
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
    /// The points of both images from which all they show can be seen.
    pub middles: [Vec2; 2],
    /// How far inside of what the images show a place is, on the line to these
    /// points, for both and in rows; [`i16::MAX`] is all of an image's size.
    pub inside: Arc<[[i16; 2]]>,
}

/// Numbers to draw and to read.
type Plane = (TargetView, ImageView);

/// What was measured last.
pub struct Closeness {
    differences: Plane,
    rows: [Plane; 2],
    newest: usize,
    at_ns: Option<u64>,
    inside: (Texture, ImageView),
    /// What is in it.
    known: Option<Arc<[[i16; 2]]>>,
}

impl Closeness {
    /// Nothing yet.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let plane = |width: u32| -> Result<Plane> {
            let texture = texture(gpu, TextureRequest { size: [width, ROWS as u32], format: R16F, samples: 1, bind: TO_DRAW_AND_LOOK })?;
            Ok((target_view(gpu, &texture, R16F, 1)?, plain_view(gpu, &texture, R16F)?))
        };
        let inside = fillable(gpu, RG16S, [SPOTS as u32; 2])?;
        Ok(Self {
            differences: plane(GUESSES)?,
            rows: [plane(1)?, plane(1)?],
            newest: 0,
            at_ns: None,
            inside: (inside.clone(), plain_view(gpu, &inside, RG16S)?),
            known: None,
        })
    }

    /// Put on the card how far inside the places are, if that is news.
    fn learn(&mut self, tools: &Tools, inside: &Arc<[[i16; 2]]>) -> Result<()> {
        if inside.len() != SPOTS * SPOTS || self.known.as_ref().is_some_and(|known| Arc::ptr_eq(known, inside)) {
            return Ok(());
        }
        // SAFETY: whole numbers without gaps may be read as bytes.
        let pixels = unsafe { std::slice::from_raw_parts(inside.as_ptr().cast::<u8>(), size_of_val(&**inside)) };
        fill(&tools.gpu, &self.inside.0, Level { size: [SPOTS as u32; 2], pixels })?;
        self.known = Some(Arc::clone(inside));
        Ok(())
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
    middles: [f32; 4],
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
    grade: Option<&Grade>,
    target: &TargetView,
    into: [f32; 4],
) -> Result<()> {
    let share = closeness.at_ns.map_or(1.0, |last| 1.0 - (-(at_ns.saturating_sub(last) as f32) / 1e9 / SETTLES_S).exp());
    tools.constants(&Constants {
        view: ViewConstants::new(images[0].size, eyes.fov[0], turn, window, into),
        other_from_eye: Mat4::from_quat(eyes.right_from_left).to_cols_array(),
        other_view: edges(eyes.fov[1]),
        other_place: eyes.place.extend(SEAM).to_array(),
        measured: [share, f32::from(u8::from(closeness.at_ns.is_none())), 0.0, 0.0],
        middles: [eyes.middles[0].x, eyes.middles[0].y, eyes.middles[1].x, eyes.middles[1].y],
        ends: eyes.ends,
    })?;
    closeness.learn(tools, &eyes.inside)?;
    let [left, right] = images.map(|image| Some(&image.view));
    let (before, now) = (&closeness.rows[closeness.newest], &closeness.rows[1 - closeness.newest]);
    let steps = [
        (Program::DifferencePs, &closeness.differences.0, GUESSES, [left, right, None]),
        (Program::ClosenessPs, &now.0, 1, [Some(&closeness.differences.1), None, Some(&before.1)]),
    ];
    for (step, target, width, images) in steps {
        tools.images([None; 3]);
        tools.target(Some(target), None, [0.0, 0.0, width as f32, ROWS as f32]);
        tools.programs(Program::FullVs, step, Mix::Replace, Depth::Ignored);
        tools.images(images);
        tools.draw(3);
    }
    tools.images([None; 3]);

    let pixel = program(tools, grade, [Program::JoinedPs, Program::JoinedGradedPs])?;
    tools.target(Some(target), None, into);
    tools.programs(Program::FullVs, pixel, Mix::Replace, Depth::Ignored);
    tools.images([left, right, Some(&now.1)]);
    tools.fourth_image(Some(&closeness.inside.1));
    tools.draw(3);
    tools.fourth_image(None);
    tools.images([None; 3]);
    (closeness.newest, closeness.at_ns) = (1 - closeness.newest, Some(at_ns));
    Ok(())
}
