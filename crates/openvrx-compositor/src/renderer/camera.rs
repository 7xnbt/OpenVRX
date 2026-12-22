//! The headset's camera in the picture, like SteamVR's room view.
//!
//! The pictures come from the headset's driver through the
//! [`CameraFeed`]; this module puts the newest on the graphics card and
//! says where it is seen: all around, turned with the head like SteamVR
//! shows it, or on a screen in front of the user.

use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_config::{CameraConfig, CameraEyes, CameraView};
use openvrx_core::camera::{CameraFeed, CameraFrame, CameraInfo, FrameLayout, Watching};
use openvrx_ipc::shared::Placement;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use super::paint::tools::{missing, slice_view};
use super::picture::{Drawn, Look, Sampled, Shape};
use crate::gpu::Gpu;

/// A picture older than this isn't shown: the camera has stopped.
const STALE_NS: u64 = 1_000_000_000;
/// Grey in linear light, around which contrast changes the picture.
const MIDDLE: f32 = 0.18;

/// The camera's picture on the graphics card.
struct Uploaded {
    texture: ID3D11Texture2D,
    image: Sampled,
    /// The picture it holds.
    frame: Arc<CameraFrame>,
}

/// What the compositor knows of the camera.
pub struct CameraLayer {
    feed: Arc<CameraFeed>,
    uploaded: Option<Uploaded>,
    /// Keeps the pictures coming while they may be needed without the user
    /// having turned the camera on: near the boundary, or behind the open
    /// dashboard.
    watching: Option<Watching>,
    /// Where the screen stays when it doesn't follow the head.
    anchor: Option<Placement>,
    /// For the saturation: the picture's pixels as they are changed.
    scratch: Vec<u8>,
}

/// How much the camera is seen, 0 to 1, and why.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Showing {
    /// The user turned it on.
    pub shown: bool,
    /// Behind the open dashboard.
    pub dashboard: bool,
    /// How close the head is to the boundary, 0 to 1.
    pub near_edge: f32,
}

impl Showing {
    fn weight(&self, settings: &CameraConfig) -> f32 {
        if self.shown || (settings.in_dashboard && self.dashboard) {
            1.0
        } else if settings.near_boundary {
            self.near_edge.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

impl CameraLayer {
    pub fn new(feed: Arc<CameraFeed>) -> Self {
        Self { feed, uploaded: None, watching: None, anchor: None, scratch: Vec::new() }
    }

    /// The user has the camera on.
    pub fn is_shown(&self) -> bool {
        self.feed.shown()
    }

    /// The graphics card is gone, and the picture on it.
    pub fn forget(&mut self) {
        self.uploaded = None;
    }

    /// Ask for pictures when they may be needed, and put a new one on the
    /// graphics card.  Returns whether there is one to show.
    pub fn refresh(&mut self, gpu: &Gpu, settings: &CameraConfig, dashboard_open: bool, now_ns: u64) -> Result<bool> {
        let needed = self.feed.allowed() && (settings.near_boundary || (settings.in_dashboard && dashboard_open));
        if needed != self.watching.is_some() {
            self.watching = needed.then(|| self.feed.watch());
        }
        if !self.feed.shown() {
            self.anchor = None;
        }
        let Some(frame) = self.feed.latest().filter(|f| now_ns.saturating_sub(f.received_ns) < STALE_NS) else {
            // The last one would look as if it were live.
            self.uploaded = None;
            return Ok(false);
        };
        if self.uploaded.as_ref().is_some_and(|u| Arc::ptr_eq(&u.frame, &frame)) {
            return Ok(true);
        }
        let reuse = self.uploaded.take().filter(|u| u.image.size == frame.size);
        let (texture, image) = match reuse {
            Some(Uploaded { texture, image, .. }) => (texture, image),
            None => made(gpu, frame.size)?,
        };
        let pixels = saturated(&frame.rgba, settings.saturation, &mut self.scratch);
        // SAFETY: the texture is as large as the picture, whose rows are
        // `4 * width` bytes; the frame loop owns the immediate context.
        unsafe { gpu.context.UpdateSubresource(&texture, 0, None, pixels.as_ptr().cast(), frame.size[0] * 4, 0) };
        self.uploaded = Some(Uploaded { texture, image, frame });
        Ok(true)
    }

    /// Where the camera is seen at `head`, given how much it is wanted.
    pub fn place(&mut self, settings: &CameraConfig, showing: Showing, head: &Placement, into: &mut Vec<Drawn>) {
        let weight = showing.weight(settings);
        let Some(uploaded) = self.uploaded.as_ref().filter(|_| weight > 0.0 && self.feed.allowed()) else { return };
        let info = self.feed.info().unwrap_or_default();
        let look = |camera: usize| look(settings, weight, info.layout, camera);
        let cameras = pick(settings.eyes, info.layout);
        let full = settings.view == CameraView::Full && cameras.iter().all(|c| info.fov[*c].is_some());
        if full {
            for (eye, camera) in cameras.into_iter().enumerate() {
                let Some(fov) = info.fov[camera] else { continue };
                let drawn_for = head.then(&camera_on_head(&info, camera));
                into.push(Drawn { eye: Some(eye), image: uploaded.image.clone(), look: look(camera), shape: Shape::View { fov, drawn_for } });
            }
            return;
        }
        // On a screen: one camera, seen by both eyes.
        let camera = cameras[0];
        let [u0, v0, u1, v1] = info.layout.part(camera);
        let [width, height] = uploaded.image.size.map(|v| v as f32);
        let aspect = ((v1 - v0) * height) / ((u1 - u0) * width).max(1.0);
        let in_front = |head: &Placement| head.then(&Placement::new(Vec3::new(0.0, 0.0, -settings.panel_distance), Quat::IDENTITY));
        let placement = if settings.panel_follows_head {
            in_front(head)
        } else {
            *self.anchor.get_or_insert_with(|| in_front(&upright(head)))
        };
        let size = [settings.panel_width, settings.panel_width * aspect];
        into.push(Drawn { eye: None, image: uploaded.image.clone(), look: look(camera), shape: Shape::Panel { placement, size, bend: 0.0, tilt: 0.0 } });
    }
}

/// A texture of one level for pictures of this size.
fn made(gpu: &Gpu, size: [u32; 2]) -> Result<(ID3D11Texture2D, Sampled)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size[0],
        Height: size[1],
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: the description is complete; the result is checked.
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    let texture = texture.ok_or_else(missing)?;
    let view = slice_view(gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 0, 1)?;
    Ok((texture, Sampled { view, size, mips: 1, encoded: false }))
}

/// Which camera each eye sees.
fn pick(eyes: CameraEyes, layout: FrameLayout) -> [usize; 2] {
    if layout.cameras() < 2 {
        return [0, 0];
    }
    match eyes {
        CameraEyes::Both => [0, 1],
        CameraEyes::Left => [0, 0],
        CameraEyes::Right => [1, 1],
    }
}

/// Where a camera is on the head; straight ahead from the middle when the
/// driver doesn't say.  Only its turn matters to a view all around.
fn camera_on_head(info: &CameraInfo, camera: usize) -> Placement {
    info.to_head[camera].map_or_else(Placement::default, |to_head| {
        let (_, rotation, translation) = to_head.to_scale_rotation_translation();
        Placement::new(translation, rotation)
    })
}

/// The head's pose turned only about the vertical axis, for a screen that
/// stands upright.
fn upright(head: &Placement) -> Placement {
    let ahead = head.rotation() * Vec3::NEG_Z;
    let yaw = (-ahead.x).atan2(-ahead.z);
    Placement::new(head.translation(), Quat::from_rotation_y(yaw))
}

/// How a camera's part of the picture looks.
fn look(settings: &CameraConfig, weight: f32, layout: FrameLayout, camera: usize) -> Look {
    let gain = settings.brightness * settings.contrast;
    let lift = settings.brightness * MIDDLE * (1.0 - settings.contrast);
    Look {
        bounds: layout.part(camera),
        scale: [gain, gain, gain, 1.0],
        bias: [lift, lift, lift, 0.0],
        opacity: settings.opacity * weight,
        opaque: true,
        straight: false,
        hard: false,
    }
}

/// The pixels with their colours made weaker or stronger.  Returns them as
/// they are when the saturation is 1.
fn saturated<'a>(rgba: &'a [u8], saturation: f32, scratch: &'a mut Vec<u8>) -> &'a [u8] {
    if (saturation - 1.0).abs() < 0.01 {
        return rgba;
    }
    scratch.clear();
    scratch.extend_from_slice(rgba);
    for pixel in scratch.chunks_exact_mut(4) {
        let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(f32::from);
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        for channel in &mut pixel[..3] {
            *channel = (grey + (f32::from(*channel) - grey) * saturation).round().clamp(0.0, 255.0) as u8;
        }
    }
    scratch
}

#[cfg(test)]
mod tests {
    use openvrx_core::camera::{CameraState, StreamRequest};

    use super::*;
    use crate::gpu::AdapterChoice;

    #[test]
    fn the_camera_shows_when_turned_on_behind_the_dashboard_or_near_the_edge() {
        let mut settings = CameraConfig::default();
        let off = Showing { shown: false, dashboard: true, near_edge: 0.5 };
        assert_eq!(off.weight(&settings), 0.0);
        assert_eq!(Showing { shown: true, ..off }.weight(&settings), 1.0);
        settings.in_dashboard = true;
        assert_eq!(off.weight(&settings), 1.0);
        settings.in_dashboard = false;
        settings.near_boundary = true;
        assert_eq!(off.weight(&settings), 0.5);
    }

    #[test]
    fn a_picture_goes_when_the_camera_stops() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        let feed = Arc::new(CameraFeed::default());
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        let (mut layer, settings) = (CameraLayer::new(Arc::clone(&feed)), CameraConfig::default());
        let mut seen = |now_ns: u64| {
            let fresh = layer.refresh(&gpu, &settings, false, now_ns).expect("the picture is taken");
            let mut drawn = Vec::new();
            layer.place(&settings, Showing { shown: true, dashboard: false, near_edge: 0.0 }, &Placement::default(), &mut drawn);
            assert_eq!(fresh, !drawn.is_empty());
            fresh
        };
        let publish = |received_ns| feed.publish(CameraFrame { size: [2, 2], rgba: vec![128; 16], sequence: 1, received_ns });
        assert!(!seen(0), "nothing has come yet");
        publish(10);
        assert!(seen(20) && seen(STALE_NS));
        assert!(!seen(10 + STALE_NS), "the driver sends nothing any more");
        publish(2 * STALE_NS);
        assert!(seen(2 * STALE_NS));
        feed.set_state(CameraState::Idle);
        assert!(!seen(2 * STALE_NS), "the stream has ended");
    }

    #[test]
    fn each_eye_sees_its_camera_unless_one_is_chosen() {
        assert_eq!(pick(CameraEyes::Both, FrameLayout::LeftRight), [0, 1]);
        assert_eq!(pick(CameraEyes::Right, FrameLayout::TopBottom), [1, 1]);
        assert_eq!(pick(CameraEyes::Right, FrameLayout::Mono), [0, 0]);
    }

    #[test]
    fn colours_can_be_taken_away_and_stock_ones_stay() {
        let mut scratch = Vec::new();
        let pixels = [200, 100, 50, 255];
        assert!(std::ptr::eq(saturated(&pixels, 1.0, &mut scratch), &pixels[..]));
        let grey = saturated(&pixels, 0.0, &mut scratch).to_vec();
        assert!(grey[0] == grey[1] && grey[1] == grey[2] && grey[3] == 255, "{grey:?}");
    }

    #[test]
    fn brightness_and_contrast_keep_middle_grey_with_stock_contrast() {
        let settings = CameraConfig { contrast: 2.0, ..CameraConfig::default() };
        let look = look(&settings, 1.0, FrameLayout::Mono, 0);
        assert!((MIDDLE * look.scale[0] + look.bias[0] - MIDDLE).abs() < 1e-6);
        assert_eq!(look.opacity, 1.0);
    }

    #[test]
    fn an_upright_screen_only_follows_the_heading() {
        let tilted = Placement::new(Vec3::ZERO, Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.7));
        let upright = upright(&tilted).rotation();
        assert!(upright.angle_between(Quat::from_rotation_y(0.5)) < 1e-4);
    }
}
