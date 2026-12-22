//! Draws a [`Picture`].
//!
//! ```text
//!   surroundings ─► the world ─► fades ─► overlays ─► dim ─► boundary ─►
//!   dashboard ─► controllers ─► eye image ─► lens correction ─► output
//! ```
//!
//! Colours are added up in linear light.  The eye images keep them
//! gamma-encoded in eight bits, so a program's eight-bit picture that is
//! shown as it is comes out as the same numbers.

pub mod boundary;
pub mod layers;
pub mod lens;
pub mod models;
pub mod shaders;
pub mod surroundings;
pub mod targets;
#[cfg(test)]
pub mod tests;
pub mod tools;

use std::sync::Arc;

use openvrx_core::display::DisplayGeometry;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11DepthStencilView, ID3D11RenderTargetView};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::picture::{Backdrop, EyeView, Picture, PlaceColors, Shape};
use crate::gpu::Gpu;
use lens::Lenses;
use models::Light;
use shaders::Compiled;
use surroundings::Dunes;
use targets::{Image, Targets};
use tools::{Depth, Edges, Tools};

/// Things closer to the eye than this aren't drawn.
pub const NEAR: f32 = 0.03;
/// Nor those farther away.  The dunes end before it.
pub const FAR: f32 = 400.0;

/// `cbuffer Eye` of `common.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct EyeConstants {
    clip_from_room: [f32; 16],
    room_from_eye: [f32; 16],
    fov: [f32; 4],
    extent: [f32; 4],
}

/// The images and meshes that go with one display.  Making them takes a
/// while, so it may be done on another thread than the one that draws.
pub struct Canvas {
    /// The display.
    pub geometry: Arc<DisplayGeometry>,
    targets: Targets,
    lenses: Lenses,
}

impl Canvas {
    /// Allocate everything for a display.  The eye images have the size it
    /// recommends.
    pub fn new(gpu: &Gpu, geometry: &Arc<DisplayGeometry>) -> Result<Self> {
        Ok(Self {
            targets: Targets::new(gpu, geometry.recommended_size)?,
            lenses: Lenses::new(gpu, geometry)?,
            geometry: Arc::clone(geometry),
        })
    }

    /// What an eye sees, before the correction for the lens.
    pub fn eye(&self, eye: usize) -> &Image {
        &self.targets.eyes[eye]
    }
}

/// Light on the controllers where no drawn place gives any.
const PLAIN_LIGHT: PlaceColors = PlaceColors { sky: [0.8, 0.85, 0.9], horizon: [0.9; 3], ground: [0.45, 0.43, 0.4], grid: [0.0; 3] };

/// Draws pictures.  It uses the device's immediate context, so there is one
/// of it, on one thread.
pub struct Painter {
    tools: Tools,
    dunes: Dunes,
}

impl Painter {
    /// Make everything on a device.
    pub fn new(gpu: &Gpu, shaders: &Compiled) -> Result<Self> {
        Ok(Self { tools: Tools::new(gpu, shaders)?, dunes: Dunes::new(gpu)? })
    }

    /// The device everything is on.
    pub fn gpu(&self) -> &Gpu {
        &self.tools.gpu
    }

    /// Draw what both eyes see into the canvas' eye images.
    pub fn draw(&self, canvas: &Canvas, picture: &Picture) -> Result<()> {
        self.tools.begin();
        for (eye, image) in canvas.targets.eyes.iter().enumerate() {
            match &picture.eyes {
                Some(views) => self.draw_eye(canvas, picture, eye, &views[eye])?,
                None => self.tools.clear(&image.target, [0.0, 0.0, 0.0, 1.0]),
            }
        }
        self.tools.no_target();
        Ok(())
    }

    fn draw_eye(&self, canvas: &Canvas, picture: &Picture, eye: usize, view: &EyeView) -> Result<()> {
        let (tools, targets) = (&self.tools, &canvas.targets);
        let image = &targets.eyes[eye];
        let area = image.area();
        let clip_from_room = view.fov.projection(NEAR, FAR) * view.pose.inverse().matrix();
        tools.eye(&EyeConstants {
            clip_from_room: clip_from_room.to_cols_array(),
            room_from_eye: view.pose.matrix().to_cols_array(),
            fov: [view.fov.left, view.fov.right, view.fov.up, view.fov.down],
            extent: [area[2], area[3], 1.0 / area[2], 1.0 / area[3]],
        })?;
        let seen = |drawn_for: Option<usize>| drawn_for.is_none_or(|e| e == eye);
        let weight = picture.world_weight.clamp(0.0, 1.0);
        let surroundings = picture.surroundings.as_ref().filter(|_| weight < 1.0);
        if weight > 0.0 && weight < 1.0 {
            // The world is put together on its own first, so that its layers
            // don't shine through each other while it fades.
            tools.target(Some(&targets.world.target), None, area);
            tools.clear(&targets.world.target, [0.0, 0.0, 0.0, 1.0]);
            for layer in picture.world.iter().filter(|l| seen(l.eye)) {
                layers::draw(tools, view, layer, Depth::Ignored)?;
            }
            tools.no_image();
        }

        // Meshes have edges that only several samples per pixel smooth.
        // Everything else smooths its own.
        let meshes = !picture.models.is_empty() || surroundings.is_some_and(|s| matches!(s.backdrop, Backdrop::Drawn { dunes: true, .. }));
        let (color, depth) = if meshes { (&targets.smooth.target, &targets.smooth.depth) } else { (&image.target, &targets.depth) };
        self.begin_target(color, depth, area);
        if let Some(hidden) = &canvas.lenses.hidden[eye] {
            tools.mark_hidden(hidden);
        }
        if let Some(surroundings) = surroundings {
            surroundings::draw(tools, &self.dunes, eye, view, clip_from_room, surroundings)?;
        }
        if weight >= 1.0 {
            for layer in picture.world.iter().filter(|l| seen(l.eye)) {
                layers::draw(tools, view, layer, Depth::Flat)?;
            }
        } else if weight > 0.0 {
            lens::blend(tools, &targets.world, weight)?;
        }
        for color in picture.fades.iter().filter(|c| c[3] > 0.0) {
            lens::tint(tools, *color)?;
        }
        // From here on distances count: a controller may be in front of a
        // panel or behind it.
        for layer in picture.overlays.iter().filter(|l| seen(l.eye)) {
            layers::draw(tools, view, layer, Depth::Hides)?;
        }
        if picture.dim > 0.0 {
            lens::tint(tools, [0.0, 0.0, 0.0, picture.dim.min(1.0)])?;
        }
        // Not darkened: it shows the room behind the dashboard.
        for layer in picture.camera.iter().filter(|l| seen(l.eye)) {
            let depth = if matches!(layer.shape, Shape::View { .. }) { Depth::Flat } else { Depth::Hides };
            layers::draw(tools, view, layer, depth)?;
        }
        for (mesh, look) in picture.boundary.iter().chain(&picture.new_line) {
            boundary::draw(tools, mesh, look)?;
        }
        for layer in picture.dashboard.iter().filter(|l| seen(l.eye)) {
            layers::draw(tools, view, layer, Depth::Hides)?;
        }
        if !picture.models.is_empty() {
            let colors = match picture.surroundings.as_ref().map(|s| &s.backdrop) {
                Some(Backdrop::Drawn { colors, .. }) => *colors,
                _ => PLAIN_LIGHT,
            };
            let origin = picture.surroundings.as_ref().map(|s| s.origin).unwrap_or_default();
            let (above, below) = surroundings::ambient(&colors);
            let light = Light { direction: origin.rotation() * surroundings::sun(), color: surroundings::SUN_COLOR, above, below };
            models::draw(tools, view.pose.translation(), &light.tinted(picture.model_look.tint), picture.model_look.opacity, &picture.models)?;
        }
        tools.no_image();
        if meshes {
            tools.no_target();
            // SAFETY: plain COM call on the context of this thread; both
            // textures have the same size and belong to the same format.
            unsafe { self.gpu().context.ResolveSubresource(&image.texture, 0, &targets.smooth.texture, 0, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) };
        }
        Ok(())
    }

    fn begin_target(&self, color: &ID3D11RenderTargetView, depth: &ID3D11DepthStencilView, area: [f32; 4]) {
        self.tools.target(Some(color), Some(depth), area);
        self.tools.clear(color, [0.0, 0.0, 0.0, 1.0]);
        self.tools.clear_depth(depth);
    }

    /// Show the eye images on a target with the whole panel, corrected for
    /// the lenses.
    pub fn show(&self, canvas: &Canvas, target: &ID3D11RenderTargetView, size: [u32; 2]) -> Result<()> {
        lens::correct(&self.tools, &canvas.lenses, &canvas.geometry, &canvas.targets.eyes, target, size)?;
        self.tools.no_target();
        Ok(())
    }

    /// Show the part `from` (u0, v0, width, height) of an image in the
    /// rectangle `into` (x, y, width, height) of a target.
    pub fn copy(&self, image: &Image, from: [f32; 4], target: &ID3D11RenderTargetView, into: [f32; 4]) -> Result<()> {
        self.tools.beyond(Edges::Same);
        lens::copy(&self.tools, image, from, target, into)?;
        self.tools.no_target();
        Ok(())
    }
}
