//! Where the images of both eyes end, read back from the graphics card.
//!
//! Programs leave out what the lenses don't show, and not all of them go by
//! what the headset's driver says about that.  How far their images go is
//! therefore looked up in the images: from their edges inwards until there is
//! something.  What that means is for others to say; see `mirror/rim.rs`.

use glam::Vec2;

use super::back::Back;
use super::shaders::Program;
use super::targets::Image;
use super::tools::{target_view, texture, Depth, Mix, TextureRequest, Tools};
use crate::gpu::Gpu;
use crate::renderer::backend::{Result, TargetView, Texture, R32F, TO_DRAW};

/// In how many directions it is looked, evenly from the right on clockwise.  As
/// in the program.
pub const WAYS: usize = 64;
/// How far both images go around their middles, in parts of their size.  0:
/// there is nothing but black.
pub type Rims = [[f32; WAYS]; 2];

/// `cbuffer Rim` of `rim.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    middles: [f32; 4],
    texels: [f32; 4],
}

/// Looks for it.  `T` is what the asker has to know when the answer is there.
pub struct Finder<T> {
    texture: Texture,
    target: TargetView,
    back: Back,
    asked: Option<T>,
}

impl<T> Finder<T> {
    /// Make what it needs.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let size = [WAYS as u32, 2];
        let texture = texture(gpu, TextureRequest { size, format: R32F, samples: 1, bind: TO_DRAW })?;
        Ok(Self { target: target_view(gpu, &texture, R32F, 1)?, texture, back: Back::new(gpu, size, R32F)?, asked: None })
    }

    /// Whether the last answer is still on its way.
    pub fn is_busy(&self) -> bool {
        self.asked.is_some()
    }

    /// Have the card look at both images, from these points of them.
    pub fn ask(&mut self, tools: &Tools, images: [&Image; 2], middles: [Vec2; 2], about: T) -> Result<()> {
        let [left, right] = middles;
        let size = images[0].size;
        tools.constants(&Constants { middles: [left.x, left.y, right.x, right.y], texels: [size[0] as f32, size[1] as f32, 0.0, 0.0] })?;
        let [left, right] = images.map(|image| Some(&image.view));
        tools.images([None; 3]);
        tools.target(Some(&self.target), None, [0.0, 0.0, WAYS as f32, 2.0]);
        tools.programs(Program::FullVs, Program::RimPs, Mix::Replace, Depth::Ignored);
        tools.images([left, right, None]);
        tools.draw(3);
        tools.images([None; 3]);
        self.back.ask(&tools.gpu, &self.texture)?;
        self.asked = Some(about);
        Ok(())
    }

    /// The answer, once it is there.
    pub fn answer(&mut self, gpu: &Gpu) -> Option<(T, Rims)> {
        self.asked.as_ref()?;
        let rows = self.back.rows(gpu)?;
        // SAFETY: there are two rows with `WAYS` numbers each, and they are read
        // before the image is given back.
        let rims = [0, 1].map(|eye| unsafe { rows.row(eye, size_of::<[f32; WAYS]>()).as_ptr().cast::<[f32; WAYS]>().read_unaligned() });
        drop(rows);
        self.back.done(gpu);
        self.asked.take().map(|about| (about, rims))
    }
}
