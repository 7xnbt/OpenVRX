//! What the dashboard has at the runtime: its session, and an overlay with a
//! swapchain for each of its panels, for the hands' beams and for the cursor.
//!
//! All of it is lost together, with the compositor or the graphics device,
//! and is made anew together.

pub mod laser;

use std::ffi::c_void;
use std::sync::Arc;
use std::time::Duration;

use openvrx_brand::look::Appearance;
use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_client::{ClientError, Overlay, RuntimeLink, Session};
use openvrx_ipc::formats::RGBA8_SRGB;
use openvrx_ipc::session::{AppApi, AppKind, OverlayAnchor, OverlayPurpose, OverlayState, SwapchainRequest};
use openvrx_ipc::shared::RoomOrigins;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use crate::easel::{Easel, Panel};
use crate::geometry::Surface;
use crate::gpu::{Adapter, Canvas, Gpu, GpuError, Target};

/// What is drawn over what; higher numbers are in front.
pub mod order {
    /// The desktop as a screen in the room, behind the dashboard while that
    /// was used last ...
    pub const SCREEN: u32 = 5;
    /// ... and its buttons, its handle and its corner.
    pub const STRIP: u32 = 6;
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
    /// The desktop in front of the dashboard, after it was used itself and
    /// always on a hand ...
    pub const NEAR_SCREEN: u32 = 37;
    /// ... and what belongs to it.
    pub const NEAR_STRIP: u32 = 38;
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

/// Pixels of the corner's picture, each way.
pub const CORNER: u32 = 96;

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
        // Panels are never seen at less than a quarter of their size.
        Self::with_levels(tools, name, size, images, 3)
    }

    /// The same for a picture that may be seen at any size: a monitor has
    /// many times the pixels that are left of it on a hand, and without
    /// smaller copies its letters would shimmer with every movement.
    pub fn for_any_size(tools: &Tools, name: &str, size: [u32; 2], images: u32) -> Result<Self, Trouble> {
        Self::with_levels(tools, name, size, images, levels_for(size))
    }

    fn with_levels(tools: &Tools, name: &str, size: [u32; 2], images: u32, levels: u32) -> Result<Self, Trouble> {
        let overlay = tools.session.create_overlay(&format!("openvrx.dashboard.{name}"), "OpenVRX dashboard", OverlayPurpose::Dashboard)?;
        let request = SwapchainRequest { mip_count: levels, images, ..SwapchainRequest::new(size[0], size[1], 1, RGBA8_SRGB) };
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
        self.hand_over(tools, |target| {
            tools.gpu.publish(canvas, target);
            Ok(())
        })
    }

    /// Show a picture that was made for each size this has.
    fn fill(&mut self, tools: &Tools, sizes: &laser::Sizes) -> Result<(), Trouble> {
        self.hand_over(tools, |target| {
            for (index, (level, bytes)) in target.levels().iter().zip(sizes).enumerate() {
                debug_assert_eq!(bytes.len() as u32, level.width * level.height * 4);
                // SAFETY: plain COM calls; there are four bytes for each pixel
                // of the level.
                unsafe {
                    let texture = level.view.GetResource().map_err(|source| GpuError { what: "find a texture", source })?;
                    tools.gpu.context.UpdateSubresource(&texture, index as u32, None, bytes.as_ptr().cast(), level.width * 4, 0);
                }
            }
            Ok(())
        })
    }

    fn hand_over(&mut self, tools: &Tools, draw: impl FnOnce(&Target) -> Result<(), Trouble>) -> Result<(), Trouble> {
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
        draw(target)?;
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

/// How many smaller copies of a picture there are, itself included: down to
/// about 200 pixels, which is what the smallest desktop on a hand fills.
fn levels_for(size: [u32; 2]) -> u32 {
    let longest = size[0].max(size[1]).max(1);
    ((longest / 200).max(1).ilog2() + 2).min(longest.ilog2() + 1)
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

/// A light line around a lower right corner, with a dark one around it.
pub fn corner_pixels() -> Vec<u8> {
    let size = CORNER as f32;
    // The distance from a line down the right side and along the bottom.
    let (low, high, thick) = (size * 0.2, size * 0.72, size * 0.06);
    let mut pixels = Vec::with_capacity((CORNER * CORNER * 4) as usize);
    for y in 0..CORNER {
        for x in 0..CORNER {
            let at = glam::Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let upright = at.distance(glam::Vec2::new(high, at.y.clamp(low, high)));
            let across = at.distance(glam::Vec2::new(at.x.clamp(low, high), high));
            let from = upright.min(across);
            let cover = |radius: f32| (radius - from + 0.5).clamp(0.0, 1.0);
            let (light, all) = (cover(thick), cover(thick + size * 0.035) * 0.6);
            let gray = (light * 255.0).round() as u8;
            pixels.extend([gray, gray, gray, (light.max(all) * 255.0).round() as u8]);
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
    /// Where the pointer is, and where another one goes out.
    pub cursors: [Sheet; 2],
    /// The corner a screen in the room is pulled larger and smaller by.
    pub corner: Sheet,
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
        let light = |name: &str, size: [u32; 2], sizes: &laser::Sizes| {
            let mut sheet = Sheet::with_levels(&tools, name, size, 1, sizes.len() as u32)?;
            sheet.fill(&tools, sizes)?;
            Ok::<_, Trouble>(sheet)
        };
        let (rays, spots) = (laser::rays(), laser::cursors());
        let beams = [light("beam.1", laser::RAYS_SIZE, &rays)?, light("beam.2", laser::RAYS_SIZE, &rays)?];
        let cursors = [light("cursor", laser::CURSORS_SIZE, &spots)?, light("cursor.2", laser::CURSORS_SIZE, &spots)?];
        let mut corner = Sheet::new(&tools, "corner", [CORNER; 2], 1)?;
        corner.publish(&tools, &Canvas::with_pixels(&tools.gpu, CORNER, CORNER, &corner_pixels())?)?;
        tools.session.set_running(true);
        Ok(Self { easel, panels, desktop: None, beams, cursors, corner, tools })
    }

    /// The overlay and the canvas of a panel.
    pub fn panel(&mut self, panel: Panel) -> &mut (Sheet, Canvas) {
        // `Panel::ALL` is in the order of the enum, and there is one each.
        &mut self.panels[panel as usize]
    }

    /// Show nothing at all.
    pub fn hide(&mut self) -> Result<(), Trouble> {
        self.hide_panels()?;
        self.desktop.iter_mut().try_for_each(|(sheet, _)| sheet.hide())?;
        self.beams.iter_mut().chain(&mut self.cursors).try_for_each(Sheet::hide)
    }

    /// Show nothing but the light of the hands, which goes out by itself, and
    /// the desktop, which may stay in the room.
    pub fn hide_panels(&mut self) -> Result<(), Trouble> {
        self.panels.iter_mut().try_for_each(|(sheet, _)| sheet.hide())?;
        self.corner.hide()
    }
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::shared::Placement;

    use super::*;

    #[test]
    fn a_large_monitor_has_copies_small_enough_for_a_hand() {
        for size in [[3840, 2160], [2560, 1440], [1920, 1080], [1080, 1920], [640, 360]] {
            let levels = levels_for(size);
            let (smallest, longest) = (size[0].max(size[1]) >> (levels - 1), size[0].max(size[1]).ilog2() + 1);
            assert!(smallest <= 200 && levels <= longest, "{size:?}: {levels} levels down to {smallest}");
        }
        assert_eq!(levels_for([1, 1]), 1, "there is nothing smaller");
    }

    #[test]
    fn a_part_of_a_picture_fills_the_surface() {
        let surface = Surface { placement: Placement::default(), size: glam::Vec2::new(1.6, 0.9), curvature: 0.0 };
        let state = lay_on(&surface, &RoomOrigins::default(), [1000, 1000], [0.25, 0.25, 0.75, 0.5], 1.0, 1);
        assert!((state.width_m * state.aspect([1000, 1000]).unwrap() - 0.9).abs() < 1e-5);
    }
}
