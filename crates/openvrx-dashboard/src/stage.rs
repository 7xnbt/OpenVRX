//! What the dashboard has at the runtime: its session, and an overlay with a
//! swapchain for each of its panels, for the hands' beams and for the cursor.
//!
//! All of it is lost together, with the compositor or the graphics device,
//! and is made anew together.

use std::ffi::c_void;
use std::sync::Arc;
use std::time::Duration;

use glam::{Mat3, Quat, Vec3};
use openvrx_brand::look::Appearance;
use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_client::{ClientError, Overlay, RuntimeLink, Session};
use openvrx_ipc::formats::RGBA8_SRGB;
use openvrx_ipc::session::{AppApi, AppKind, OverlayAnchor, OverlayPurpose, OverlayState, SwapchainRequest};
use openvrx_ipc::shared::{Placement, RoomOrigins};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use crate::easel::{Easel, Panel};
use crate::geometry::{Ray, Surface};
use crate::gpu::{Adapter, Canvas, Gpu, GpuError, Target};

/// What is drawn over what; higher numbers are in front.
pub mod order {
    /// The desktop as a screen in the room, behind the dashboard.
    pub const SCREEN: u32 = 5;
    /// The main panel.
    pub const PANEL: u32 = 10;
    /// The desktop and the pages of other programs on it.
    pub const PAGE: u32 = 20;
    /// The rail beside the main panel.
    pub const RAIL: u32 = 24;
    /// The buttons right below the main panel.
    pub const CONTROLS: u32 = 26;
    /// The bar.
    pub const BAR: u32 = 30;
    /// Other programs' icons on the bar.
    pub const ICON: u32 = 35;
    /// Menus.
    pub const POPOVER: u32 = 40;
    /// The keyboard.
    pub const KEYBOARD: u32 = 50;
    /// Notices.
    pub const NOTICE: u32 = 60;
    /// The hands' beams.
    pub const BEAM: u32 = 90;
    /// The cursor.
    pub const CURSOR: u32 = 100;
}

/// Pixels of the pictures of a beam and of the cursor.
const BEAM: [u32; 2] = [8, 256];
const CURSOR: u32 = 64;
/// Width of a beam in metres.
const BEAM_WIDTH: f32 = 0.005;
/// A beam starts this far in front of the controller's tip.
const BEAM_GAP: f32 = 0.02;

/// Why the stage can't go on.
#[derive(Debug, thiserror::Error)]
pub enum Trouble {
    /// The runtime said no, or is gone.
    #[error(transparent)]
    Runtime(#[from] ClientError),
    /// The graphics device failed.
    #[error(transparent)]
    Graphics(#[from] GpuError),
}

/// Everything that is needed to draw and to show what was drawn.
pub struct Tools {
    /// The session.
    pub session: Arc<Session>,
    /// The graphics device as the runtime knows it.
    device: Direct3D11,
    /// The same device for drawing.
    pub gpu: Gpu,
}

/// An overlay of the dashboard, with its pictures.
pub struct Sheet {
    overlay: Overlay,
    images: OpenSwapchain,
    targets: Vec<Target>,
    size: [u32; 2],
    /// Its appearance as the runtime knows it.
    state: Option<OverlayState>,
    /// It has a picture.
    filled: bool,
    /// What was drawn last has not been handed over.
    waiting: bool,
}

impl Sheet {
    /// Make an overlay for pictures of this size.
    pub fn new(tools: &Tools, name: &str, size: [u32; 2], images: u32) -> Result<Self, Trouble> {
        let overlay = tools.session.create_overlay(&format!("openvrx.dashboard.{name}"), "OpenVRX dashboard", OverlayPurpose::Dashboard)?;
        // Panels are never seen at less than a quarter of their size.
        let request = SwapchainRequest { mip_count: 3, images, ..SwapchainRequest::new(size[0], size[1], 1, RGBA8_SRGB) };
        let images = tools.session.open_swapchain(&tools.device, request)?;
        let targets = images
            .images
            .native()
            .iter()
            .map(|raw| {
                let pointer = *raw as *mut c_void;
                // SAFETY: the numbers are pointers to the textures, which
                // live as long as `images`.
                let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&pointer) };
                let texture = texture.ok_or_else(|| ClientError::Graphics("a texture of the runtime is missing".into()))?;
                Ok(Target::new(&tools.gpu, texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)?)
            })
            .collect::<Result<Vec<_>, Trouble>>()?;
        Ok(Self { overlay, images, targets, size, state: None, filled: false, waiting: false })
    }

    /// Its size in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Show what is on the canvas.  While the compositor still holds every
    /// image, the picture stays [`Sheet::is_waiting`].
    pub fn publish(&mut self, tools: &Tools, canvas: &Canvas) -> Result<(), Trouble> {
        let chain = &self.images.swapchain;
        let image = match chain.next_image(Duration::ZERO) {
            Ok(image) => image,
            Err(ClientError::Timeout) => {
                self.waiting = true;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let Some(target) = self.targets.get(image as usize) else {
            return Err(ClientError::Graphics(format!("there is no image {image}")).into());
        };
        tools.gpu.publish(canvas, target);
        let drawn = tools.session.signal(&tools.device)?;
        self.overlay.set_image(chain, image, 0, drawn)?;
        (self.filled, self.waiting) = (true, false);
        Ok(())
    }

    /// It has a picture.
    pub fn is_filled(&self) -> bool {
        self.filled
    }

    /// The newest picture still has to be handed over.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Show it like this, once it has a picture.
    pub fn show(&mut self, state: OverlayState) -> Result<(), Trouble> {
        let state = OverlayState { visible: state.visible && self.filled, ..state };
        if self.state.as_ref() != Some(&state) {
            self.overlay.set_state(&state)?;
            self.state = Some(state);
        }
        Ok(())
    }

    /// Show it no more.
    pub fn hide(&mut self) -> Result<(), Trouble> {
        match self.state.clone().filter(|s| s.visible) {
            Some(state) => self.show(OverlayState { visible: false, ..state }),
            None => Ok(()),
        }
    }
}

/// The appearance of an overlay that fills `surface` with the part `bounds`
/// of a picture.
pub fn lay_on(surface: &Surface, room: &RoomOrigins, size: [u32; 2], bounds: [f32; 4], opacity: f32, sort_order: u32) -> OverlayState {
    let placement = TrackingSpace::new(room, 1.0).to_app(Space::Standing, &surface.placement);
    let [width, height] = [size[0] as f32 * (bounds[2] - bounds[0]).abs(), size[1] as f32 * (bounds[3] - bounds[1]).abs()];
    OverlayState {
        visible: true,
        anchor: OverlayAnchor::Room { transform: placement.rows(), seated: false },
        width_m: surface.size.x,
        curvature: surface.curvature,
        color: [1.0, 1.0, 1.0, opacity.clamp(0.0, 1.0)],
        bounds,
        texel_aspect: height * surface.size.x / (width * surface.size.y),
        sort_order,
        premultiplied: true,
        ..OverlayState::default()
    }
}

/// The same as [`lay_on`] for a surface that hangs on a device: `surface`'s
/// placement is relative to the device, so it moves with it without delay.
pub fn hang_on(device: u32, surface: &Surface, size: [u32; 2], bounds: [f32; 4], opacity: f32, sort_order: u32) -> OverlayState {
    let state = lay_on(surface, &RoomOrigins::default(), size, bounds, opacity, sort_order);
    OverlayState { anchor: OverlayAnchor::Device { index: device, transform: surface.placement.rows() }, ..state }
}

/// The appearance of a beam `length` metres long.  It hangs on the
/// controller, so that it moves with the hand without any delay, and its flat
/// side is turned towards the eye.
pub fn beam(device: u32, controller: &Placement, ray: &Ray, length: f32, eye: Vec3, color: [f32; 4]) -> OverlayState {
    let length = (length - BEAM_GAP).max(0.01);
    let middle = ray.at(BEAM_GAP + length / 2.0);
    let along = ray.direction;
    let side = along.cross(eye - middle).try_normalize().unwrap_or_else(|| along.any_orthonormal_vector());
    let turn = Quat::from_mat3(&Mat3::from_cols(side, along, side.cross(along)));
    let placement = controller.inverse().then(&Placement::new(middle, turn.normalize()));
    OverlayState {
        visible: true,
        anchor: OverlayAnchor::Device { index: device, transform: placement.rows() },
        width_m: BEAM_WIDTH,
        color,
        texel_aspect: BEAM[1] as f32 * BEAM_WIDTH / (BEAM[0] as f32 * length),
        sort_order: order::BEAM,
        premultiplied: true,
        ..OverlayState::default()
    }
}

/// White, bright at the hand, and soft at the sides.
fn beam_pixels() -> Vec<u8> {
    let [width, height] = BEAM;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        // The upper end is the far one.
        let near = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let off = ((x as f32 + 0.5) / width as f32 * 2.0 - 1.0).abs();
            let alpha = (1.0 - off).powf(0.8) * (0.3 + 0.7 * near * near);
            pixels.extend([(alpha * 255.0).round() as u8; 4]);
        }
    }
    pixels
}

/// A white dot with a dark rim that can be seen on anything.
fn cursor_pixels() -> Vec<u8> {
    let middle = CURSOR as f32 / 2.0;
    let edge = |distance: f32, radius: f32| (radius - distance + 0.5).clamp(0.0, 1.0);
    let mut pixels = Vec::with_capacity((CURSOR * CURSOR * 4) as usize);
    for y in 0..CURSOR {
        for x in 0..CURSOR {
            let distance = (x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle);
            let light = edge(distance, middle * 0.62);
            let alpha = light.max(edge(distance, middle - 2.0) * 0.7);
            let light = (light * 255.0).round() as u8;
            pixels.extend([light, light, light, (alpha * 255.0).round() as u8]);
        }
    }
    pixels
}

/// The dashboard's overlays.
pub struct Stage {
    /// For drawing and showing.
    pub tools: Tools,
    /// Draws the panels.
    pub easel: Easel,
    /// The panels, in the order of [`Panel::ALL`].
    pub panels: Vec<(Sheet, Canvas)>,
    /// What is in front of the main panel: the desktop.
    pub desktop: Option<(Sheet, Canvas)>,
    /// A beam for each hand.
    pub beams: [Sheet; 2],
    /// Where the pointer is.
    pub cursor: Sheet,
}

impl Stage {
    /// Open a session and make everything.  Fails while there is no headset.
    pub fn new(link: &Arc<RuntimeLink>, appearance: &Appearance) -> Result<Self, Trouble> {
        let adapter = link.display().and_then(|d| d.adapter_luid);
        let adapter = adapter.ok_or_else(|| ClientError::Graphics("there is no headset with a compositor yet".into()))?;
        let session = link.open_session(AppApi::Native, AppKind::Overlay, None)?;
        let gpu = Gpu::new(Adapter::Luid(adapter))?;
        let device = Direct3D11::new(&gpu.device)?;
        device.import_fence(session.take_fence()?)?;
        let tools = Tools { session, device, gpu };
        let easel = Easel::new(&tools.gpu, appearance)?;
        let panels = Panel::ALL
            .iter()
            .map(|panel| {
                let name = format!("{panel:?}").to_lowercase();
                let [width, height] = panel.pixels();
                Ok((Sheet::new(&tools, &name, [width, height], 3)?, Canvas::new(&tools.gpu, width, height)?))
            })
            .collect::<Result<Vec<_>, Trouble>>()?;
        let fixed = |name: &str, [width, height]: [u32; 2], pixels: &[u8]| {
            let mut sheet = Sheet::new(&tools, name, [width, height], 1)?;
            sheet.publish(&tools, &Canvas::with_pixels(&tools.gpu, width, height, pixels)?)?;
            Ok::<_, Trouble>(sheet)
        };
        let light = beam_pixels();
        let beams = [fixed("beam.1", BEAM, &light)?, fixed("beam.2", BEAM, &light)?];
        let cursor = fixed("cursor", [CURSOR; 2], &cursor_pixels())?;
        tools.session.set_running(true);
        Ok(Self { easel, panels, desktop: None, beams, cursor, tools })
    }

    /// The overlay and the canvas of a panel.
    pub fn panel(&mut self, panel: Panel) -> &mut (Sheet, Canvas) {
        // `Panel::ALL` is in the order of the enum, and there is one each.
        &mut self.panels[panel as usize]
    }

    /// Show nothing at all.
    pub fn hide(&mut self) -> Result<(), Trouble> {
        self.panels.iter_mut().try_for_each(|(sheet, _)| sheet.hide())?;
        self.desktop.iter_mut().try_for_each(|(sheet, _)| sheet.hide())?;
        self.beams.iter_mut().try_for_each(Sheet::hide)?;
        self.cursor.hide()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Corners of an overlay in the space of what it hangs on.
    fn place(state: &OverlayState) -> (Placement, f32) {
        let rows = match &state.anchor {
            OverlayAnchor::Room { transform, .. } | OverlayAnchor::Device { transform, .. } => transform,
        };
        (Placement::from_rows(rows), state.width_m)
    }

    #[test]
    fn a_beam_goes_from_the_hand_to_what_it_points_at() {
        let controller = Placement::new(Vec3::new(0.3, 1.0, -0.2), Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.6));
        let ray = Ray::along(&controller);
        let eye = Vec3::new(0.0, 1.7, 0.1);
        let state = beam(2, &controller, &ray, 1.5, eye, [1.0; 4]);
        let (local, width) = place(&state);
        let height = width * state.aspect(BEAM).unwrap();
        let world = controller.then(&local);
        let end = |sign: f32| world.translation() + world.rotation() * Vec3::Y * height / 2.0 * sign;
        assert!(end(-1.0).abs_diff_eq(ray.at(BEAM_GAP), 1e-4), "{}", end(-1.0));
        assert!(end(1.0).abs_diff_eq(ray.at(1.5), 1e-4), "{}", end(1.0));
        // The eye sees its front.
        assert!((world.rotation() * Vec3::Z).dot(eye - world.translation()) > 0.0);
        assert!((world.rotation() * Vec3::X).dot(eye - world.translation()).abs() < 1e-4);
    }

    #[test]
    fn a_beam_that_points_at_the_eye_still_has_numbers() {
        let controller = Placement::new(Vec3::new(0.0, 1.7, -1.0), Quat::from_rotation_y(std::f32::consts::PI));
        let state = beam(1, &controller, &Ray::along(&controller), 0.0, Vec3::new(0.0, 1.7, 0.0), [1.0; 4]);
        assert!(place(&state).0.is_finite() && state.texel_aspect.is_finite());
    }

    #[test]
    fn a_part_of_a_picture_fills_the_surface() {
        let surface = Surface { placement: Placement::default(), size: glam::Vec2::new(1.6, 0.9), curvature: 0.0 };
        let state = lay_on(&surface, &RoomOrigins::default(), [1000, 1000], [0.25, 0.25, 0.75, 0.5], 1.0, 1);
        assert!((state.width_m * state.aspect([1000, 1000]).unwrap() - 0.9).abs() < 1e-5);
    }
}
