//! The headset's camera in the picture, like SteamVR's room view.
//!
//! The pictures come from the headset's driver through the
//! [`CameraFeed`]; this module puts the newest on the graphics card and
//! says where it is seen: all around like SteamVR shows it, or on a screen in
//! front of the user.
//!
//! All around, everything is where it really is: each eye looks through its
//! own camera, the lens's distortion is taken out, and the picture stays
//! where the head was when it was taken, which the picture brings along.
//! That needs what the driver says about the lens; without it the picture is
//! on a screen, in its own shape.  What is near also needs to be known as
//! such, because the camera isn't where the eye is ([`room`]).

use std::sync::Arc;

use glam::{Affine3A, Quat, Vec3};
use openvrx_config::{CameraConfig, CameraEyes, CameraView};
use openvrx_core::camera::{CameraFeed, CameraFrame, CameraInfo, FrameLayout, Watching};
use openvrx_core::pose::Pose;
use openvrx_ipc::shared::{Placement, RoomOrigins};
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use super::paint::tools::{missing, slice_view};
use super::picture::{CameraPicture, CameraPlace, CameraTone, Sampled};
use crate::gpu::Gpu;

mod room;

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
    /// Where the head was when its first and its last row were taken; where
    /// it is when it lights up first, if that isn't known.  `None` until then.
    heads: Option<[Placement; 2]>,
    /// The headset was tracked then.
    tracked: bool,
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
    /// How far away the room is.
    distance: room::Distance,
    /// Where the driver said the cameras are on the head last, and whether
    /// that can be used.
    checked: Option<(FrameLayout, [Option<Affine3A>; 2], bool)>,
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
        Self { feed, uploaded: None, watching: None, anchor: None, distance: room::Distance::default(), checked: None }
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
            self.distance.forget();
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
        // SAFETY: the texture is as large as the picture, whose rows are
        // `4 * width` bytes; the frame loop owns the immediate context.
        unsafe { gpu.context.UpdateSubresource(&texture, 0, None, frame.rgba.as_ptr().cast(), frame.size[0] * 4, 0) };
        self.distance.learn(frame.distance);
        let tracked = frame.heads.is_none_or(|heads| heads.iter().all(|head| head.result.is_valid()));
        self.uploaded = Some(Uploaded { texture, image, frame, heads: None, tracked });
        Ok(true)
    }

    /// Whether the driver says where the cameras are on the head.  Without
    /// that only how they are turned counts, and the log tells why once.
    fn know_places(&mut self, info: &CameraInfo) -> bool {
        if let Some((.., known)) = self.checked.filter(|(layout, places, _)| *layout == info.layout && *places == info.to_head) {
            return known;
        }
        let doubt = room::doubt(info);
        if let Some(why) = &doubt {
            tracing::warn!("{why}; near things won't be quite where they are in the camera's view all around");
        }
        self.checked = Some((info.layout, info.to_head, doubt.is_none()));
        doubt.is_none()
    }

    /// Where the camera is seen at `head`, where the head is when this
    /// picture lights up at `lights_up_ns`, given how much it is wanted.
    /// `floor`: the height of the room's floor, if it is known.
    pub fn place(
        &mut self,
        settings: &CameraConfig,
        showing: Showing,
        head: &Placement,
        floor: Option<f32>,
        lights_up_ns: u64,
        into: &mut Vec<CameraPicture>,
    ) {
        // Whoever finds out how far away the walls are needs it too.
        self.feed.set_floor(floor);
        let weight = showing.weight(settings);
        if weight <= 0.0 || !self.feed.allowed() || self.uploaded.is_none() {
            return;
        }
        let info = self.feed.info().unwrap_or_default();
        let cameras = pick(settings.eyes, info.layout);
        let around = settings.view == CameraView::Full && cameras.iter().all(|camera| info.lens[*camera].is_some());
        let known = around && self.know_places(&info);
        let distance = self.distance.at(lights_up_ns, settings.room_distance);
        let Some(uploaded) = self.uploaded.as_mut() else { return };
        let tone = tone(settings, weight);
        let heads = *uploaded.heads.get_or_insert_with(|| {
            self.feed.lit(&uploaded.frame, lights_up_ns);
            let known = |pose: Pose| Placement::new(pose.position, pose.orientation);
            uploaded.frame.heads.map_or([*head; 2], |heads| heads.map(known))
        });
        let image = &uploaded.image;
        let picture = |eye, camera: usize, place| CameraPicture { eye, image: image.clone(), part: info.layout.part(camera), tone, place };
        if let (CameraView::Full, [Some(left), Some(right)]) = (settings.view, cameras.map(|camera| info.lens[camera])) {
            let heads = room::heads_then(heads, uploaded.tracked, head);
            let room = known.then(|| room::shape(&heads, distance, floor));
            for (eye, lens) in [left, right].into_iter().enumerate() {
                let taken_at = heads.map(|head| head.then(&camera_on_head(&info, cameras[eye])));
                into.push(picture(Some(eye), cameras[eye], CameraPlace::Around { lens, taken_at, room }));
            }
            return;
        }
        // On a screen: one camera, seen by both eyes.
        let camera = cameras[0];
        let lens = info.lens[camera].map(|lens| (lens, lens.flat_view()));
        let aspect = match &lens {
            Some((_, shows)) => shows.height() / shows.width().max(1e-3),
            None => {
                let [u0, v0, u1, v1] = info.layout.part(camera);
                let [width, height] = image.size.map(|v| v as f32);
                ((v1 - v0) * height) / ((u1 - u0) * width).max(1.0)
            }
        };
        let in_front = |head: &Placement| head.then(&Placement::new(Vec3::new(0.0, 0.0, -settings.panel_distance), Quat::IDENTITY));
        let placement = if settings.panel_follows_head {
            in_front(head)
        } else {
            *self.anchor.get_or_insert_with(|| in_front(&upright(head)))
        };
        let size = [settings.panel_width, settings.panel_width * aspect];
        into.push(picture(None, camera, CameraPlace::Screen { placement, size, lens }));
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

/// The height of the room's floor.  `None` before anybody has set the room up:
/// then the origin is wherever the tracking has it, which may be just below the
/// head.
pub fn floor(room: &RoomOrigins) -> Option<f32> {
    let height = room.standing.position[1];
    (height != 0.0 || room.play_area != [0.0; 2]).then_some(height)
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
/// driver doesn't say.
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

/// How the settings change the camera's light.
fn tone(settings: &CameraConfig, weight: f32) -> CameraTone {
    CameraTone {
        gain: settings.brightness * settings.contrast,
        lift: settings.brightness * MIDDLE * (1.0 - settings.contrast),
        saturation: settings.saturation,
        opacity: settings.opacity * weight,
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::camera::{Bend, CameraState, Lens, StreamRequest};
    use openvrx_core::pose::TrackingResult;

    use super::*;
    use crate::gpu::AdapterChoice;
    use crate::renderer::picture::RoomShape;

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
            layer.place(&settings, Showing { shown: true, dashboard: false, near_edge: 0.0 }, &Placement::default(), None, now_ns, &mut drawn);
            assert_eq!(fresh, !drawn.is_empty());
            fresh
        };
        let publish = |received_ns| {
            feed.publish(CameraFrame { size: [2, 2], rgba: vec![128; 16], sequence: 1, received_ns, taken_ns: received_ns, heads: None, distance: None });
        };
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
    fn a_picture_stays_where_the_head_was_when_it_was_taken() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        let feed = Arc::new(CameraFeed::default());
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        let lens = Lens::from_pixels([1.0; 2], [1.0; 2], [2, 2], Bend::Straight);
        feed.set_info(Some(CameraInfo { lens: [lens, None], ..CameraInfo::default() }));
        let (mut layer, settings) = (CameraLayer::new(Arc::clone(&feed)), CameraConfig::default());
        let facing = |yaw: f32| Pose { orientation: Quat::from_rotation_y(yaw), ..Pose::identity_valid() };
        let publish = |heads| feed.publish(CameraFrame { size: [2, 2], rgba: vec![128; 16], sequence: 1, received_ns: 50, taken_ns: 20, heads, distance: None });
        let mut seen = |yaw: f32, lights_up_ns: u64| {
            layer.refresh(&gpu, &settings, false, 60).expect("the picture is taken");
            let (mut drawn, now) = (Vec::new(), Placement::new(Vec3::ZERO, Quat::from_rotation_y(yaw)));
            layer.place(&settings, Showing { shown: true, dashboard: false, near_edge: 0.0 }, &now, None, lights_up_ns, &mut drawn);
            let CameraPlace::Around { taken_at, .. } = drawn[0].place else { panic!("{:?}", drawn[0].place) };
            taken_at.map(|at| (at.rotation().to_scaled_axis().y * 1000.0).round())
        };
        publish(Some([facing(0.1), facing(0.2)]));
        assert_eq!((seen(0.5, 5_000_020), seen(0.7, 9_000_000)), ([100.0, 200.0], [100.0, 200.0]), "wherever the head is now");
        assert_eq!(feed.take_lit(), [5.0], "each picture counts once");
        publish(None);
        assert_eq!((seen(0.5, 70), seen(0.7, 80)), ([500.0; 2], [500.0; 2]), "it stays where it was first shown");
    }

    #[test]
    fn the_room_is_only_used_when_the_driver_says_where_its_cameras_are() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        let feed = Arc::new(CameraFeed::default());
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        let lens = Lens::from_pixels([1.0; 2], [1.0; 2], [2, 2], Bend::Straight);
        let mut layer = CameraLayer::new(Arc::clone(&feed));
        let head = Placement::new(Vec3::new(0.3, 1.6, 0.0), Quat::IDENTITY);
        let mut seen = |at: Option<Vec3>, result: TrackingResult, settings: &CameraConfig| {
            feed.set_info(Some(CameraInfo { lens: [lens, None], to_head: [at.map(Affine3A::from_translation), None], ..CameraInfo::default() }));
            let then = Pose { position: Vec3::new(0.2, 1.6, 0.0), result, ..Pose::identity_valid() };
            let (size, rgba) = ([2, 2], vec![128; 16]);
            feed.publish(CameraFrame { size, rgba, sequence: 1, received_ns: 50, taken_ns: 20, heads: Some([then; 2]), distance: Some(3.0) });
            layer.refresh(&gpu, settings, false, 60).expect("the picture is taken");
            let mut drawn = Vec::new();
            layer.place(settings, Showing { shown: true, dashboard: false, near_edge: 0.0 }, &head, Some(0.0), 60, &mut drawn);
            let CameraPlace::Around { room, taken_at, .. } = drawn[0].place else { panic!("{:?}", drawn[0].place) };
            (room, taken_at[0].position[0])
        };
        let (on_head, stock) = (Some(Vec3::new(0.0, 0.0, -0.06)), CameraConfig::default());
        let room = |x| Some(RoomShape { middle: Vec3::new(x, 1.6, 0.0), distance: 3.0, floor: Some(0.0) });
        assert_eq!(seen(on_head, TrackingResult::Valid, &stock), (room(0.2), 0.2));
        assert_eq!(seen(on_head, TrackingResult::OutOfRange, &stock), (room(0.3), 0.3), "the head only turns");
        assert_eq!(seen(None, TrackingResult::Valid, &stock).0, None);
        assert_eq!(seen(Some(Vec3::X), TrackingResult::Valid, &stock).0, None, "that isn't on the head");
        assert!(seen(on_head, TrackingResult::Valid, &stock).0.is_some());
        assert_eq!(feed.floor(), Some(0.0), "whoever measures the distance knows the floor too");
    }

    #[test]
    fn the_floor_of_a_room_that_wasnt_set_up_isnt_known() {
        let room = |height, play_area| RoomOrigins { standing: Placement::new(Vec3::Y * height, Quat::IDENTITY), play_area, ..Default::default() };
        assert_eq!(floor(&RoomOrigins::default()), None);
        assert_eq!(floor(&room(0.0, [2.0, 1.5])), Some(0.0));
        assert_eq!(floor(&room(-1.4, [0.0; 2])), Some(-1.4), "a place to stand has no play area");
    }

    #[test]
    fn each_eye_sees_its_camera_unless_one_is_chosen() {
        assert_eq!(pick(CameraEyes::Both, FrameLayout::LeftRight), [0, 1]);
        assert_eq!(pick(CameraEyes::Right, FrameLayout::TopBottom), [1, 1]);
        assert_eq!(pick(CameraEyes::Right, FrameLayout::Mono), [0, 0]);
    }

    #[test]
    fn brightness_and_contrast_keep_middle_grey_with_stock_contrast() {
        let settings = CameraConfig { contrast: 2.0, ..CameraConfig::default() };
        let tone = tone(&settings, 1.0);
        assert!((MIDDLE * tone.gain + tone.lift - MIDDLE).abs() < 1e-6);
        assert_eq!((tone.opacity, tone.saturation), (1.0, 1.0));
    }

    #[test]
    fn an_upright_screen_only_follows_the_heading() {
        let tilted = Placement::new(Vec3::ZERO, Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.7));
        let upright = upright(&tilted).rotation();
        assert!(upright.angle_between(Quat::from_rotation_y(0.5)) < 1e-4);
    }
}
