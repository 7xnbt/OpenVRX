//! Draws a [`Picture`].
//!
//! ```text
//!   surroundings ─► the world ─► fades ─► overlays ─► dim ─► camera ─►
//!   boundary ─► dashboard ─► controllers ─► eye image ─► lens correction ─►
//!   the user's colours ─► output
//! ```
//!
//! Colours are added up in linear light.  The eye images keep them
//! gamma-encoded in eight bits, so a program's eight-bit picture that is
//! shown as it is comes out as the same numbers.

pub mod back;
pub mod boundary;
pub mod camera;
pub mod grade;
pub mod joined;
pub mod layers;
pub mod lens;
pub mod models;
pub mod motion;
pub mod rim;
pub mod shaders;
pub mod surroundings;
pub mod targets;
#[cfg(test)]
pub mod tests;
pub mod tools;

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use glam::Quat;
use openvrx_core::display::{DisplayGeometry, Fov};

#[cfg(test)]
use super::backend::Texture;
use super::backend::{DepthView, ImageView, Result, TargetView};
use super::picture::{EyeView, Picture};
use crate::gpu::Gpu;
use grade::Grade;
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

    /// The eyes of its display are somewhere else now.  Whether all the rest
    /// is as before is for [`DisplayGeometry::is_same_but_for_places`] to
    /// say; then images and meshes still fit.  Returns whether they do.
    pub fn move_eyes(&mut self, geometry: &Arc<DisplayGeometry>) -> bool {
        let fits = self.geometry.is_same_but_for_places(geometry);
        if fits {
            self.geometry = Arc::clone(geometry);
        }
        fits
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
    /// The colours the last picture is shown in.
    grade: Cell<Option<Grade>>,
}

impl Painter {
    /// Make everything on a device.
    pub fn new(gpu: &Gpu, shaders: &Compiled) -> Result<Self> {
        Ok(Self { tools: Tools::new(gpu, shaders)?, smoother: RefCell::new(None), grade: Cell::new(None) })
    }

    /// How far the last movements of an eye's world can be trusted, and which
    /// part of the differences they left, as halves.
    #[cfg(test)]
    fn trust(&self) -> Option<Texture> {
        self.smoother.borrow().as_ref().map(|smoother| smoother.trust(0).clone())
    }

    /// The device everything is on.
    pub fn gpu(&self) -> &Gpu {
        &self.tools.gpu
    }

    /// Whether the last picture is shown in other colours than its eye images
    /// have.  Then a plain copy of these isn't what the headset shows.
    pub fn is_graded(&self) -> bool {
        self.grade.get().is_some()
    }

    /// Draw what both eyes see into the canvas' eye images.  The colours the
    /// picture is to be shown in only count for what shows it from now on.
    pub fn draw(&self, canvas: &Canvas, picture: &Picture) -> Result<()> {
        self.grade.set(picture.grade);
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
            tools.resolve(&targets.smooth.texture, &image.texture);
        }
        Ok(())
    }

    /// Where what an eye sees of the world has moved from, when that goes on.
    fn shift(&self, picture: &Picture, eye: usize) -> Result<Option<ImageView>> {
        let Some(motion) = &picture.motion else { return Ok(None) };
        let Some(layer) = picture.world.iter().find(|l| l.eye.is_none_or(|e| e == eye)) else { return Ok(None) };
        let mut smoother = self.smoother.borrow_mut();
        if smoother.is_none() {
            *smoother = Some(Smoother::new(self.gpu())?);
        }
        smoother.as_mut().map_or(Ok(None), |smoother| smoother.shift(&self.tools, eye, layer, motion))
    }

    fn begin_target(&self, color: &TargetView, depth: &DepthView, area: [f32; 4]) {
        self.tools.target(Some(color), Some(depth), area);
        self.tools.clear(color, [0.0, 0.0, 0.0, 1.0]);
        self.tools.clear_depth(depth);
    }

    /// Show the eye images on a target with the whole panel, corrected for
    /// the lenses.
    pub fn show(&self, canvas: &Canvas, target: &TargetView, size: [u32; 2]) -> Result<()> {
        lens::correct(&self.tools, &canvas.lenses, &canvas.geometry, &canvas.targets.eyes, self.grade.get().as_ref(), target, size)?;
        self.tools.no_target();
        Ok(())
    }

    /// Show an eye image, which has the view `seen`, in the rectangle `into` of
    /// a target as a camera has it that is turned against the eye by `turn` and
    /// looks through `window`.
    pub fn turned(&self, image: &Image, seen: Fov, turn: Quat, window: Fov, target: &TargetView, into: [f32; 4]) -> Result<()> {
        self.tools.beyond(Edges::Same);
        lens::turned(&self.tools, image, seen, turn, window, self.grade.get().as_ref(), target, into)?;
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
        target: &TargetView,
        into: [f32; 4],
    ) -> Result<()> {
        self.tools.beyond(Edges::Same);
        joined::draw(&self.tools, images, eyes, closeness, at_ns, turn, window, self.grade.get().as_ref(), target, into)?;
        self.tools.no_target();
        Ok(())
    }

    /// Have the card look where both eye images end; see [`rim`].
    pub fn find_rims<T>(&self, finder: &mut rim::Finder<T>, images: [&Image; 2], middles: [glam::Vec2; 2], about: T) -> Result<()> {
        self.tools.beyond(Edges::Same);
        finder.ask(&self.tools, images, middles, about)?;
        self.tools.no_target();
        Ok(())
    }

    /// Show the part `from` (u0, v0, width, height) of an image in the
    /// rectangle `into` (x, y, width, height) of a target, in its own colours.
    pub fn copy(&self, image: &Image, from: [f32; 4], target: &TargetView, into: [f32; 4]) -> Result<()> {
        self.copy_in(None, image, from, target, into)
    }

    /// The same of an eye image in the colours the headset shows it in.  Not for
    /// something that is shown by this painter again.
    pub fn copy_as_shown(&self, image: &Image, from: [f32; 4], target: &TargetView, into: [f32; 4]) -> Result<()> {
        self.copy_in(self.grade.get().as_ref(), image, from, target, into)
    }

    fn copy_in(&self, grade: Option<&Grade>, image: &Image, from: [f32; 4], target: &TargetView, into: [f32; 4]) -> Result<()> {
        self.tools.beyond(Edges::Same);
        lens::copy(&self.tools, image, from, grade, target, into)?;
        self.tools.no_target();
        Ok(())
    }
}
