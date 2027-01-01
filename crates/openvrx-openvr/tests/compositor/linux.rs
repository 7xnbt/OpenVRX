//! A game that draws with Vulkan.

use openvrx_openvr::types::Texture;
use openvrx_vulkan::formats;

use super::common::vulkan;
use super::Pixel;

/// A texture of the game.
pub type Picture = vulkan::Picture;

/// The graphics of a game.
pub struct Painter;

impl Painter {
    pub fn new() -> Self {
        Self
    }

    /// A texture with the colours of each slice from left to right.  Its format
    /// has the number that Direct3D gives it.
    pub fn paint(&self, [width, height]: [u32; 2], format: i32, slices: &[&[Pixel]]) -> Picture {
        let format = formats::from_dxgi(format as u32).expect("Vulkan has it too");
        let texel = formats::bytes(format).expect("it has pixels") as usize;
        let rows = slices.iter().map(|colors| {
            let color = |x: u32| colors[(x as usize * colors.len() / width as usize).min(colors.len() - 1)];
            let row: Vec<u8> = (0..width).flat_map(|x| color(x).into_iter().cycle().take(texel)).collect();
            row.repeat(height as usize)
        });
        Picture::new([width, height], format, &rows.collect::<Vec<_>>())
    }
}

/// What the game says about it.
pub fn given(picture: &Picture) -> Texture {
    picture.given()
}
