//! What every drawing step needs of the graphics device: buffers, states,
//! samplers and the shader programs.
//!
//! The tools are the same everywhere; what they are made of is in `windows.rs`
//! and `linux.rs`.

use super::shaders::Program;
use crate::renderer::backend::{Bind, Format};

#[cfg_attr(windows, path = "tools/windows.rs")]
#[cfg_attr(target_os = "linux", path = "tools/linux.rs")]
mod system;

pub use system::*;

/// Largest set of constants of a draw call.
const MOST_CONSTANTS: usize = 512;

/// How what is drawn combines with what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mix {
    /// It replaces it.
    Replace,
    /// It lies over it, by its alpha.
    Over,
}

/// What a drawing step does with the distances of things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// Nothing, and the part of the view no lens shows is drawn too.
    Ignored,
    /// Nothing.
    Flat,
    /// It is drawn over everything, and hides what is drawn later behind it.
    Hides,
    /// It is hidden by what is in front of it, and hides what is behind it.
    Solid,
}

/// How a program's vertices are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// None: the vertex program makes them up.
    None,
    /// Place on the floor, along the edge, height and side.
    Boundary,
    /// Position, normal, place in the texture and colour.
    Model,
    /// [`crate::lens::LensVertex`].
    Lens,
    /// A position in the image.
    Hidden,
}

const VERTEX_PROGRAMS: [(Program, Layout); 8] = [
    (Program::FullVs, Layout::None),
    (Program::PanelVs, Layout::None),
    (Program::CameraScreenVs, Layout::None),
    (Program::MovedVs, Layout::None),
    (Program::BoundaryVs, Layout::Boundary),
    (Program::ModelVs, Layout::Model),
    (Program::LensVs, Layout::Lens),
    (Program::HiddenVs, Layout::Hidden),
];

const PIXEL_PROGRAMS: [Program; 33] = [
    Program::CameraPs,
    Program::CameraScreenPs,
    Program::ViewPs,
    Program::PanelPs,
    Program::GlobePs,
    Program::GroundPs,
    Program::EmptyPs,
    Program::PanoramaPs,
    Program::DomePs,
    Program::WallPs,
    Program::LinePs,
    Program::FloorPs,
    Program::ModelPs,
    Program::LensPs,
    Program::LensGradedPs,
    Program::CopyPs,
    Program::CopyGradedPs,
    Program::CameraViewPs,
    Program::CameraViewGradedPs,
    Program::JoinedPs,
    Program::JoinedGradedPs,
    Program::DifferencePs,
    Program::ClosenessPs,
    Program::RimPs,
    Program::BlendPs,
    Program::ColorPs,
    Program::BrightnessPs,
    Program::PairPs,
    Program::HalfPs,
    Program::SearchPs,
    Program::TrustPs,
    Program::AgreedPs,
    Program::MovedPs,
];

/// What is beyond the edges of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edges {
    /// The colour of the edge.
    Same,
    /// The image again, to the left and to the right.
    Repeat,
    /// Black.
    Black,
}

/// A texture of the compositor's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureRequest {
    /// Width and height.
    pub size: [u32; 2],
    /// Its format.
    pub format: Format,
    /// Samples per pixel.
    pub samples: u32,
    /// What it is for.
    pub bind: Bind,
}

/// One level of an image with four bytes per texel, in rows without gaps.
#[derive(Clone, Copy)]
pub struct Level<'a> {
    /// Width and height.
    pub size: [u32; 2],
    /// The texels.
    pub pixels: &'a [u8],
}

impl Level<'_> {
    /// It has as many texels as its size says, and at least one.
    fn is_whole(&self) -> bool {
        self.size.iter().all(|side| *side > 0) && self.pixels.len() == self.size[0] as usize * self.size[1] as usize * 4
    }
}
