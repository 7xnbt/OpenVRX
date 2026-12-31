//! Draws a [`Picture`].
//!
//! ```text
//!   surroundings ─► the world ─► fades ─► overlays ─► dim ─► camera ─►
//!   boundary ─► dashboard ─► controllers ─► eye image ─► lens correction ─► output
//! ```
//!
//! Colours are added up in linear light.  The eye images keep them
//! gamma-encoded in eight bits, so a program's eight-bit picture that is
//! shown as it is comes out as the same numbers.

pub mod boundary;
pub mod camera;
pub mod joined;
pub mod layers;
pub mod lens;
pub mod models;
pub mod motion;
pub mod shaders;
pub mod surroundings;
pub mod targets;
#[cfg(test)]
pub mod tests;
pub mod tools;

use std::cell::RefCell;
use std::sync::Arc;

use glam::Quat;
use openvrx_core::display::{DisplayGeometry, Fov};
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11DepthStencilView, ID3D11RenderTargetView, ID3D11ShaderResourceView};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::picture::{EyeView, Picture};
use crate::gpu::Gpu;
use lens::Lenses;
use models::Light;
use motion::Smoother;
use shaders::Compiled;
use targets::{Image, Targets};
use tools::{Depth, Edges, Tools};

/// Things closer to the eye than this aren't drawn.
pub const NEAR: f32 = 0.03;
/// Nor those farther away.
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

/// Draws pictures.  It uses the device's immediate context, so there is one
/// of it, on one thread.
pub struct Painter {
    tools: Tools,
    /// Made when motion smoothing is used for the first time.
    smoother: RefCell<Option<Smoother>>,
}

impl Painter {
    /// Make everything on a device.
    pub fn new(gpu: &Gpu, shaders: &Compiled) -> Result<Self> {
        Ok(Self { tools: Tools::new(gpu, shaders)?, smoother: RefCell::new(None) })
    }

    /// How far the last movements of an eye's world can be trusted, and which
    /// part of the differences they left, as halves.
    #[cfg(test)]
    fn trust(&self) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
        self.smoother.borrow().as_ref().map(|smoother| smoother.trust(0).clone())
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
                Some(views) => self.draw_eye(canvas, picture, eye, &views[eye], image)?,
                None => self.tools.clear(&image.target, [0.0, 0.0, 0.0, 1.0]),
            }
        }
        self.tools.no_target();
        Ok(())
    }

    /// Draw what one eye sees of a picture into an image of its own, which has
    /// the size of the canvas' eye images.  Those stay as they are.
    pub fn draw_apart(&self, canvas: &Canvas, picture: &Picture, eye: usize, image: &Image) -> Result<()> {
        let Some(views) = &picture.eyes else { return Ok(()) };
        self.tools.begin();
        self.draw_eye(canvas, picture, eye, &views[eye], image)?;
        self.tools.no_target();
        Ok(())
    }

    fn draw_eye(&self, canvas: &Canvas, picture: &Picture, eye: usize, view: &EyeView, image: &Image) -> Result<()> {
        let (tools, targets) = (&self.tools, &canvas.targets);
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
        let shift = if weight > 0.0 { self.shift(picture, eye)? } else { None };
        if weight > 0.0 && weight < 1.0 {
            // The world is put together on its own first, so that its layers
            // don't shine through each other while it fades.
            tools.target(Some(&targets.world.target), None, area);
            tools.clear(&targets.world.target, [0.0, 0.0, 0.0, 1.0]);
            for (n, layer) in picture.world.iter().filter(|l| seen(l.eye)).enumerate() {
                layers::draw(tools, view, layer, shift.as_ref().filter(|_| n == 0), Depth::Ignored)?;
            }
            tools.no_image();
        }

        // Meshes have edges that only several samples per pixel smooth.
        // Everything else smooths its own.
        let meshes = !picture.models.is_empty();
        let (color, depth) = if meshes { (&targets.smooth.target, &targets.smooth.depth) } else { (&image.target, &targets.depth) };
        self.begin_target(color, depth, area);
        if let Some(hidden) = &canvas.lenses.hidden[eye] {
            tools.mark_hidden(hidden);
        }
        if let Some(surroundings) = surroundings {
            surroundings::draw(tools, eye, view, surroundings)?;
        }
        if weight >= 1.0 {
            for (n, layer) in picture.world.iter().filter(|l| seen(l.eye)).enumerate() {
                layers::draw(tools, view, layer, shift.as_ref().filter(|_| n == 0), Depth::Flat)?;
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
            layers::draw(tools, view, layer, None, Depth::Hides)?;
        }
        if picture.dim > 0.0 {
            lens::tint(tools, [0.0, 0.0, 0.0, picture.dim.min(1.0)])?;
        }
        // Not darkened: it shows the room behind the dashboard.
        for picture in picture.camera.iter().filter(|c| seen(c.eye)) {
            camera::draw(tools, view, picture)?;
        }
        for (mesh, look) in picture.boundary.iter().chain(&picture.new_line) {
            boundary::draw(tools, mesh, look)?;
        }
        for layer in picture.dashboard.iter().filter(|l| seen(l.eye)) {
            layers::draw(tools, view, layer, None, Depth::Hides)?;
        }
        if !picture.models.is_empty() {
            let origin = picture.surroundings.as_ref().map(|s| s.origin).unwrap_or_default();
            let light = Light::turned(origin.rotation());
            models::draw(tools, view.pose.translation(), &light.tinted(picture.model_look.tint), &picture.model_look, &picture.models)?;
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

    /// Where what an eye sees of the world has moved from, when that goes on.
    fn shift(&self, picture: &Picture, eye: usize) -> Result<Option<ID3D11ShaderResourceView>> {
        let Some(motion) = &picture.motion else { return Ok(None) };
        let Some(layer) = picture.world.iter().find(|l| l.eye.is_none_or(|e| e == eye)) else { return Ok(None) };
        let mut smoother = self.smoother.borrow_mut();
        if smoother.is_none() {
            *smoother = Some(Smoother::new(self.gpu())?);
        }
        smoother.as_mut().map_or(Ok(None), |smoother| smoother.shift(&self.tools, eye, layer, motion))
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

    /// Show an eye image, which has the view `seen`, in the rectangle `into` of
    /// a target as a camera has it that is turned against the eye by `turn` and
    /// looks through `window`.
    pub fn turned(&self, image: &Image, seen: Fov, turn: Quat, window: Fov, target: &ID3D11RenderTargetView, into: [f32; 4]) -> Result<()> {
        self.tools.beyond(Edges::Same);
        lens::turned(&self.tools, image, seen, turn, window, target, into)?;
        self.tools.no_target();
        Ok(())
    }

    /// Show both eye images as one picture; see [`joined::draw`].
    #[allow(clippy::too_many_arguments)]
    pub fn joined(
        &self,
        images: [&Image; 2],
        eyes: &joined::Eyes,
        closeness: &mut joined::Closeness,
        at_ns: u64,
        turn: Quat,
        window: Fov,
        target: &ID3D11RenderTargetView,
        into: [f32; 4],
    ) -> Result<()> {
        self.tools.beyond(Edges::Same);
        joined::draw(&self.tools, images, eyes, closeness, at_ns, turn, window, target, into)?;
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
