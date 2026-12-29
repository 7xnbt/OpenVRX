//! Motion smoothing: a picture for a refresh that a program has no new frame
//! for.
//!
//! Turning the last frame with the head ([`crate::reprojection`]) leaves
//! everything that moves by itself where it was.  Here the program's last two
//! frames are compared, and what moved between them moves on:
//!
//! ```text
//!   new frame ─► brightness ─► beside the last one, turned to it ─►
//!   movement of every place, from coarse to fine ─► a net that is pulled along
//! ```
//!
//! The first steps are done once for every new frame, whether or not the next
//! one will be late, so that the time a refresh takes doesn't jump when it is.
//! Only the net is made for the moment that is shown.  All of it is ordinary
//! drawing, which every graphics card can do.

use glam::Mat4;
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11DepthStencilView, ID3D11RenderTargetView, ID3D11ShaderResourceView};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16_FLOAT};

use super::shaders::Program;
use super::targets::depth;
use super::tools::{plain_view, target_view, texture, Depth, Edges, Mix, TextureRequest, Tools};
use crate::gpu::Gpu;
use crate::renderer::picture::{Drawn, Motion, Shape};
use crate::reprojection;

/// Side of the picture of the brightness in texels, however large the
/// program's images are.
const SIDE: u32 = 320;
/// How often it is halved.
const HALVED: usize = 3;
/// Texels to each side that are searched on the smallest picture: a tenth of
/// the view.
const REACH: f32 = 4.0;
/// Cells of the net along each side, as in `motion.hlsl`.
const CELLS: u32 = 128;
/// Frames that are farther apart than this have nothing to do with each other.
const LONGEST_NS: u64 = 100_000_000;
/// A part of a movement that isn't worth a net.
const LEAST: f32 = 0.05;

/// `cbuffer Motion` of `motion.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    turn: [f32; 16],
    bounds: [f32; 4],
    edges: [f32; 4],
    sizes: [f32; 4],
    amount: [f32; 4],
}

/// A small texture to draw to and to read from.
struct Plane {
    #[cfg(test)]
    texture: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    view: ID3D11ShaderResourceView,
    side: u32,
}

impl Plane {
    fn new(gpu: &Gpu, side: u32, format: DXGI_FORMAT) -> Result<Self> {
        let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
        let texture = texture(gpu, TextureRequest { size: [side; 2], format, samples: 1, bind })?;
        Ok(Self {
            target: target_view(gpu, &texture, format, 1)?,
            view: plain_view(gpu, &texture, format)?,
            side,
            #[cfg(test)]
            texture,
        })
    }

    fn area(&self) -> [f32; 4] {
        [0.0, 0.0, self.side as f32, self.side as f32]
    }
}

/// The frame an eye saw last.
#[derive(Clone, Copy)]
struct Seen {
    motion: Motion,
    pose: Placement,
    fov: Fov,
    /// Time from the frame before to this one; `None` when they can't be
    /// compared.
    apart_ns: Option<u64>,
}

struct Eye {
    /// The brightness of the last two frames.
    brightness: [Plane; 2],
    /// Which of them is the newer one.
    newer: usize,
    /// Both beside each other, and that in smaller sizes.
    pairs: Vec<Plane>,
    /// Movements, coarse to fine, and how different things are with and without
    /// them.
    found: Vec<Plane>,
    /// The finest without strays.
    agreed: Plane,
    /// How far they can be trusted: one texel.
    trust: Plane,
    /// Where the picture that is shown comes from.
    shift: Plane,
    depth: ID3D11DepthStencilView,
    seen: Option<Seen>,
}

impl Eye {
    fn new(gpu: &Gpu) -> Result<Self> {
        let two = DXGI_FORMAT_R16G16_FLOAT;
        let brightness = || Plane::new(gpu, SIDE, DXGI_FORMAT_R16_FLOAT);
        Ok(Self {
            brightness: [brightness()?, brightness()?],
            newer: 0,
            pairs: (0..=HALVED).map(|n| Plane::new(gpu, SIDE >> n, two)).collect::<Result<_>>()?,
            // The last search compares the full size, but only for every second
            // texel.
            found: (1..=HALVED).rev().chain([1]).map(|n| Plane::new(gpu, SIDE >> n, DXGI_FORMAT_R16G16B16A16_FLOAT)).collect::<Result<_>>()?,
            agreed: Plane::new(gpu, SIDE >> 1, two)?,
            trust: Plane::new(gpu, 1, two)?,
            shift: Plane::new(gpu, SIDE, two)?,
            depth: depth(gpu, [SIDE; 2], 1)?,
            seen: None,
        })
    }

    /// A new frame: find out what moved since the last one.
    fn follow(&mut self, tools: &Tools, layer: &Drawn, motion: &Motion, pose: Placement, fov: Fov) -> Result<()> {
        let last = self.seen.take();
        self.newer = 1 - self.newer;
        let apart_ns = last.and_then(|last| {
            let apart_ns = motion.drawn_ns.saturating_sub(last.motion.drawn_ns);
            let same = last.motion.session == motion.session && last.fov == fov;
            (same && (1..=LONGEST_NS).contains(&apart_ns)).then_some(apart_ns)
        });
        let turn = last.map_or(Mat4::IDENTITY, |last| Mat4::from_mat3(reprojection::turn(&last.pose, &pose)));
        let mut constants = Constants {
            turn: turn.to_cols_array(),
            bounds: layer.look.bounds,
            edges: [fov.left, fov.right, fov.up, fov.down],
            sizes: [0.0; 4],
            amount: [0.0, f32::from(u8::from(layer.image.encoded)), 0.0, 0.0],
        };
        let mut step = |program: Program, from: [Option<&ID3D11ShaderResourceView>; 3], read: u32, into: &Plane, reach: f32, last: bool| -> Result<()> {
            constants.sizes = [into.side as f32, read as f32, reach, f32::from(u8::from(last))];
            tools.constants(&constants)?;
            tools.target(Some(&into.target), None, into.area());
            tools.programs(Program::FullVs, program, Mix::Replace, Depth::Ignored);
            tools.images(from);
            tools.draw(3);
            tools.images([None, None, None]);
            Ok(())
        };
        let (new, old) = (&self.brightness[self.newer], &self.brightness[1 - self.newer]);
        step(Program::BrightnessPs, [Some(&layer.image.view), None, None], SIDE, new, 0.0, false)?;
        if apart_ns.is_some() {
            step(Program::PairPs, [None, Some(&new.view), Some(&old.view)], SIDE, &self.pairs[0], 0.0, false)?;
            for sizes in self.pairs.windows(2) {
                step(Program::HalfPs, [None, Some(&sizes[0].view), None], sizes[0].side, &sizes[1], 0.0, false)?;
            }
            for (n, into) in self.found.iter().enumerate() {
                let pair = &self.pairs[HALVED - n];
                let before = n.checked_sub(1).map(|n| &self.found[n].view);
                let reach = if n == 0 { REACH } else { 0.0 };
                step(Program::SearchPs, [None, Some(&pair.view), before], pair.side, into, reach, n == HALVED)?;
            }
            let finest = &self.found[HALVED];
            step(Program::TrustPs, [None, Some(&finest.view), None], finest.side, &self.trust, 0.0, false)?;
            step(Program::AgreedPs, [None, Some(&finest.view), None], finest.side, &self.agreed, 0.0, false)?;
        }
        self.seen = Some(Seen { motion: *motion, pose, fov, apart_ns });
        Ok(())
    }

    /// Pull the net along by a part of the movement between the last two
    /// frames.
    fn pull(&self, tools: &Tools, part: f32) -> Result<()> {
        tools.constants(&Constants {
            turn: Mat4::IDENTITY.to_cols_array(),
            bounds: [0.0; 4],
            edges: [0.0; 4],
            sizes: [self.shift.side as f32, self.agreed.side as f32, 0.0, 0.0],
            amount: [part, 0.0, 0.0, 0.0],
        })?;
        tools.target(Some(&self.shift.target), Some(&self.depth), self.shift.area());
        tools.clear(&self.shift.target, [0.0; 4]);
        tools.clear_depth(&self.depth);
        tools.programs(Program::MovedVs, Program::MovedPs, Mix::Replace, Depth::Solid);
        tools.vertex_images([Some(&self.agreed.view), Some(&self.trust.view)]);
        tools.draw_rows((CELLS + 1) * 2, CELLS);
        tools.vertex_images([None, None]);
        Ok(())
    }
}

/// How much of the movement between two frames has happened again since the
/// newer one, as far as it is to be shown.  It never goes farther than once.
fn part(motion: &Motion, apart_ns: u64) -> f32 {
    let since_ns = motion.lights_up_ns.saturating_sub(motion.drawn_ns);
    let part = (since_ns as f32 / apart_ns.max(1) as f32).min(1.0);
    if part < LEAST {
        0.0
    } else {
        part * motion.strength.clamp(0.0, 1.0)
    }
}

/// What both eyes saw of a program last.
pub struct Smoother {
    eyes: [Eye; 2],
}

impl Smoother {
    /// Allocate it.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self { eyes: [Eye::new(gpu)?, Eye::new(gpu)?] })
    }

    /// The texture that says how far an eye's movements can be trusted.
    #[cfg(test)]
    pub fn trust(&self, eye: usize) -> &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D {
        &self.eyes[eye].trust.texture
    }

    /// Look at what an eye sees of a program.  Returns where each place of its
    /// image has moved from, when that is worth anything.
    pub fn shift(&mut self, tools: &Tools, eye: usize, layer: &Drawn, motion: &Motion) -> Result<Option<ID3D11ShaderResourceView>> {
        let Shape::View { fov, .. } = layer.shape else { return Ok(None) };
        // Not the pose it is shown at: that can be another one.
        let drawn_for = motion.drawn_for[eye];
        let eye = &mut self.eyes[eye];
        tools.beyond(Edges::Same);
        if eye.seen.is_none_or(|seen| (seen.motion.session, seen.motion.frame) != (motion.session, motion.frame)) {
            eye.follow(tools, layer, motion, drawn_for, fov)?;
        }
        let part = eye.seen.and_then(|seen| seen.apart_ns).map_or(0.0, |apart_ns| part(motion, apart_ns));
        if part <= 0.0 {
            return Ok(None);
        }
        eye.pull(tools, part)?;
        Ok(Some(eye.shift.view.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_movement_goes_on_as_long_as_it_took_and_no_farther() {
        let at = |lights_up_ns, strength| part(&Motion { session: 1, frame: 2, drawn_ns: 1000, drawn_for: [Placement::default(); 2], lights_up_ns, strength }, 200);
        assert_eq!((at(1000, 1.0), at(1004, 1.0), at(900, 1.0)), (0.0, 0.0, 0.0), "it is in time");
        assert_eq!((at(1100, 1.0), at(1200, 1.0), at(9000, 1.0)), (0.5, 1.0, 1.0));
        assert_eq!((at(1100, 0.5), at(1100, 0.0), at(1100, 7.0)), (0.25, 0.0, 0.5));
    }
}
