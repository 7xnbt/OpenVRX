//! What the next refresh shows: puts programs, overlays, the room and the
//! devices together into a [`Picture`].

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_config::boundary::{pattern, LEAST_OPACITY};
use openvrx_config::Dome;
use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{DevicePose, Placement, RoomOrigins, RuntimeBlock, DEVICE_CONNECTED, DEVICE_POSE_VALID, RUNTIME_DASHBOARD_OPEN};

use super::camera;
use super::overlays::{self, Overlay};
use super::paint::boundary::{distance_to_edge, BoundaryMesh};
use super::paint::models::GpuModel;
use super::picture::{
    Backdrop, BoundaryLook, EyeView, Markers, ModelInstance, Motion, Picture, Sampled, Surroundings, Walls, MAX_BOUNDARY_DEVICES,
};
use super::presence::FROZEN_NS;
use super::sessions::Session;
use super::settings::{Settings, WallSettings};
use super::stage::Stage;
use crate::api::OverlayLayer;

/// Height of the eyes while no headset has ever reported a pose.
const EYE_HEIGHT: f32 = 1.6;
/// [`openvrx_ipc::shared::DeviceBlock::class`] of a headset and a controller.
const HEADSET: u32 = 1;
const CONTROLLER: u32 = 2;
const TRACKER: u32 = 3;
const BASE_STATION: u32 = 4;
/// A headset that turns pictures itself gets them for the head pose of the
/// program's frame for this long.  After that the program is too slow, or
/// stuck, and what moves with the head would stand still with it.
const FRAME_LEADS_NS: u64 = 50_000_000;

/// The edge of the play area.
pub struct Boundary {
    /// Height of the floor.
    pub floor: f32,
    /// Corners as x and z in the tracking space.
    pub corners: Vec<[f32; 2]>,
    /// What is drawn of it; nothing while there are no corners.
    pub mesh: Option<Arc<BoundaryMesh>>,
    /// The line of somebody who is drawing a new one.
    pub drawing: Option<NewLine>,
}

/// A line that is being drawn on the floor.
pub struct NewLine {
    /// Height of the floor.
    pub floor: f32,
    /// What is drawn of it.
    pub mesh: Arc<BoundaryMesh>,
    /// It can't be used the way it is.
    pub wrong: bool,
}

/// Everything a picture is made of.
pub struct Scenery<'a> {
    /// Poses, the room, and whether the dashboard is open.
    pub runtime: &'a RuntimeBlock,
    /// The display.
    pub geometry: &'a DisplayGeometry,
    /// The user's settings.
    pub settings: &'a Settings,
    /// The user's own panorama, once it is loaded.
    pub panorama: Option<&'a Sampled>,
    /// The edge of the play area.
    pub boundary: Option<&'a Boundary>,
    /// Render models by device.
    pub models: &'a BTreeMap<u32, Arc<GpuModel>>,
    /// Whose world is seen.
    pub stage: &'a Stage,
    /// The scene application the session manager has chosen.
    pub scene: Option<u32>,
    /// Every overlay.
    pub overlays: &'a [Overlay],
    /// The headset turns pictures itself, from the head pose they were drawn
    /// for ([`super::output::Output::turns_pictures`]).
    pub headset_turns: bool,
    /// The time now.
    pub now_ns: u64,
    /// When the picture lights up.
    pub lights_up_ns: u64,
}

/// Where the head is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Head {
    /// The pose the picture is drawn for: the one it has when the picture
    /// lights up, or that of the program's frame
    /// ([`Scenery::headset_turns`]).
    pub placement: Placement,
    /// When the newest pose was read.
    pub read_ns: u64,
}

/// Where the head will be at `time_ns`.  Without any tracking the user stands
/// in the middle of the room.
pub fn head_at(runtime: &RuntimeBlock, time_ns: u64) -> Placement {
    let pose = runtime.devices[0].pose.load();
    // Without its base stations a headset still knows how it is turned, so
    // what the driver reports is used even when it isn't quite valid.
    if pose.has(DEVICE_CONNECTED) && pose.timestamp_ns != 0 && pose.placement.is_finite() {
        return pose.predict(time_ns);
    }
    runtime.room.load().standing.then(&Placement::new(Vec3::new(0.0, EYE_HEIGHT, 0.0), Quat::IDENTITY))
}

/// What both eyes of a head see.
pub fn eyes_of(geometry: &DisplayGeometry, head: &Placement) -> [EyeView; 2] {
    [0, 1].map(|i| {
        let eye = &geometry.eyes[i];
        EyeView { pose: head.then(&Placement::from_rows(&eye.eye_to_head)), fov: eye.fov }
    })
}

/// The scene application to show: the chosen one, if it delivers frames
/// ([`super::presence`]).
pub fn wanted(sessions: &mut BTreeMap<u32, Session>, scene: Option<u32>, now_ns: u64, fade_on_hang: bool) -> Option<u32> {
    let session = sessions.get_mut(&scene?)?;
    let alive = session.presence.is_here(now_ns, fade_on_hang) && session.frame.is_some();
    (alive && !session.ledger.is_lost()).then_some(session.id())
}

impl Scenery<'_> {
    /// What kind of device has this number, 0 if none has.
    fn class(&self, index: u32) -> u32 {
        self.runtime.devices.get(index as usize).map_or(0, |device| device.class.load(Ordering::Acquire))
    }

    fn device(&self, index: u32) -> Option<DevicePose> {
        let device = self.runtime.devices.get(index as usize)?;
        (device.class.load(Ordering::Acquire) != 0).then(|| device.pose.load()).filter(|p| p.has(DEVICE_CONNECTED | DEVICE_POSE_VALID))
    }

    /// Where a tracked device will be when the picture lights up.
    fn device_at(&self, index: u32) -> Option<Placement> {
        self.device(index).map(|pose| pose.predict(self.lights_up_ns)).filter(Placement::is_finite)
    }

    /// Write down the picture.  Returns where the head is in it.
    pub fn plan(&self, sessions: &mut BTreeMap<u32, Session>, picture: &mut Picture) -> Head {
        picture.clear();
        let room = self.runtime.room.load();
        let open = self.runtime.flags.load(Ordering::Acquire) & RUNTIME_DASHBOARD_OPEN != 0;
        // The other poses first: the head's has to be as new as possible.
        let devices: BTreeMap<u32, Placement> = (1..self.runtime.devices.len() as u32).filter_map(|i| Some((i, self.device_at(i)?))).collect();
        let read_ns = openvrx_core::time::shared_now_ns();
        let head = self.head_of_frame(sessions).unwrap_or_else(|| head_at(self.runtime, self.lights_up_ns));
        let eyes = eyes_of(self.geometry, &head);
        picture.eyes = Some(eyes);

        let cameras = [0, 1].map(|eye| head.then(&Placement::from_rows(&self.geometry.camera(eye).eye_to_head)));
        self.add_worlds(sessions, &head, &cameras, picture);
        picture.surroundings = Some(self.surroundings(sessions, &room));
        let device = |index: u32| if index == 0 { Some(head) } else { devices.get(&index).copied() };
        overlays::place(self.overlays.iter(), OverlayLayer::Application, &head, &room, device, &mut picture.overlays);
        overlays::place(self.overlays.iter(), OverlayLayer::Dashboard, &head, &room, device, &mut picture.dashboard);
        picture.dim = self.stage.dim();
        if let Some(boundary) = self.boundary {
            if let Some(mesh) = boundary.mesh.as_ref().filter(|_| self.settings.walls.enabled) {
                let controllers = devices.iter().filter(|(index, _)| self.class(**index) == CONTROLLER).map(|(_, place)| *place);
                let near = Near { head, controllers: controllers.collect(), dashboard: open };
                let look = match boundary.drawing {
                    Some(_) => old_boundary_look(&self.settings.walls, boundary, &room, near),
                    None => boundary_look(&self.settings.walls, boundary, &room, &near),
                };
                picture.boundary = Some((Arc::clone(mesh), look));
            }
            picture.new_line = boundary.drawing.as_ref().map(|line| (Arc::clone(&line.mesh), drawing_look(line.floor, line.wrong)));
        }
        picture.grade = self.settings.grade;
        if open || picture.world_weight < 0.5 {
            let shown = &self.settings.models;
            picture.model_look = shown.look;
            let placed = self.models.iter().filter_map(|(index, model)| {
                let wanted = match self.class(*index) {
                    HEADSET => false,
                    CONTROLLER => shown.controllers,
                    TRACKER => shown.trackers,
                    BASE_STATION => shown.base_stations,
                    _ => shown.other,
                };
                let placement = *devices.get(index).filter(|_| wanted)?;
                Some(ModelInstance { model: Arc::clone(model), placement })
            });
            picture.models.extend(placed);
        }
        Head { placement: head, read_ns }
    }

    /// The head pose of the program's frame, for a headset that turns
    /// pictures itself.
    ///
    /// Such a headset has to be told the pose a picture was drawn for.  If
    /// OpenVRX turned the program's picture to a newer one and named that
    /// instead, the headset would take the picture for newer than it is: ALVR
    /// for instance predicts every pose by the time that lies between a pose
    /// and its picture, and would leave out the time the program took.
    fn head_of_frame(&self, sessions: &BTreeMap<u32, Session>) -> Option<Placement> {
        let session = self.headset_turns.then(|| sessions.get(&self.stage.session()?)).flatten()?;
        let new = self.now_ns.saturating_sub(session.fresh_ns) < FRAME_LEADS_NS;
        session.frame.as_ref().filter(|_| new)?.head(self.geometry)
    }

    /// The worlds of programs, and the colours over them.
    fn add_worlds(&self, sessions: &BTreeMap<u32, Session>, head: &Placement, cameras: &[Placement; 2], picture: &mut Picture) {
        let shown = self.stage.session().and_then(|id| sessions.get(&id));
        // The user can turn the turning off, but a headset that does it
        // itself would then start from a pose the picture wasn't drawn for.
        let turned = |session: &Session| self.headset_turns || session.ledger.limits.asynchronous_reprojection;
        let own_surroundings = shown.map_or(0.0, |s| s.surroundings.at(self.now_ns)[0]);
        picture.world_weight = self.stage.weight() * (1.0 - own_surroundings.clamp(0.0, 1.0));
        if picture.world_weight > 0.0 {
            match shown {
                Some(session) => {
                    if let Some(frame) = &session.frame {
                        frame.place(head, cameras, turned(session), &mut picture.world);
                        if let Some(drawn_for) = frame.moves_on().filter(|_| session.ledger.limits.motion_smoothing) {
                            let (frame, drawn_ns) = session.frame_is;
                            let (lights_up_ns, strength) = (self.lights_up_ns, self.settings.smoothing);
                            picture.motion = Some(Motion { session: session.id(), frame, drawn_ns, drawn_for, lights_up_ns, strength });
                        }
                    }
                }
                None => {
                    if let Some(frame) = self.stage.kept() {
                        frame.place(head, cameras, true, &mut picture.world);
                    }
                }
            }
        }
        for (id, session) in sessions.iter().filter(|(_, s)| !s.ledger.is_lost()) {
            let scene = session.ledger.setup.kind == AppKind::Scene;
            if !scene || self.scene == Some(*id) {
                let [red, green, blue, alpha] = session.fade.at(self.now_ns);
                picture.fades.push([red * alpha, green * alpha, blue * alpha, alpha]);
            }
            let alive = self.now_ns.saturating_sub(session.fresh_ns) < FROZEN_NS;
            if let Some(frame) = session.frame.as_ref().filter(|_| !scene && alive) {
                frame.place(head, cameras, turned(session), &mut picture.overlays);
            }
        }
    }

    /// The program's own surroundings, the user's panorama or the
    /// background, or plain colours.
    fn surroundings(&self, sessions: &mut BTreeMap<u32, Session>, room: &RoomOrigins) -> Surroundings {
        let settings = self.settings;
        let own = self.scene.and_then(|id| sessions.get_mut(&id)).and_then(|s| s.sky().cloned());
        let (backdrop, brightness) = match (own, self.panorama) {
            (Some(sky), _) => (sky, 1.0),
            (None, Some(image)) => (around(image, settings.dome, room), settings.brightness),
            (None, None) if settings.place => (Backdrop::Floor { colors: settings.colors, grid: settings.grid }, settings.brightness),
            (None, None) => (Backdrop::Plain(settings.colors.horizon), settings.brightness),
        };
        Surroundings { backdrop, origin: room.standing, brightness }
    }
}

/// The user's picture, with the size they gave it.  As long as nobody knows
/// where the floor is, there is nothing it could stand on, and it stays
/// endlessly far away.
fn around(image: &Sampled, dome: Option<Dome>, room: &RoomOrigins) -> Backdrop {
    match dome.filter(|_| camera::floor(room).is_some()) {
        Some(dome) => Backdrop::Dome(image.clone(), dome),
        None => Backdrop::Panorama([image.clone(), image.clone()]),
    }
}

/// Who is near the edge of the play area.
pub(super) struct Near {
    /// The head.
    pub(super) head: Placement,
    /// The controllers.
    pub(super) controllers: Vec<Placement>,
    /// The dashboard is open.
    pub(super) dashboard: bool,
}

/// Heading of a placement: rotation about the y axis, 0 looking along -z.
fn yaw_of(placement: &Placement) -> f32 {
    let ahead = placement.rotation() * Vec3::NEG_Z;
    (-ahead.x).atan2(-ahead.z)
}

/// How strongly the edge shows at a distance from it, 0 to 1.  Negative
/// distances are outside, where it shows as strongly as it can.
pub(super) fn closeness(distance: f32, full: f32, fade: f32) -> f32 {
    (1.0 - (distance - full) / (fade - full).max(1e-3)).clamp(0.0, 1.0)
}

/// Colours of a line that is being drawn, in linear light.
const DRAWN: [f32; 4] = [0.05, 0.75, 1.0, 1.0];
const DRAWN_WRONG: [f32; 4] = [1.0, 0.06, 0.04, 1.0];
/// How wide it is, in metres.
const DRAWN_WIDTH: f32 = 0.035;

/// A line that is being drawn is seen from everywhere, whatever the user
/// chose for the boundary.
pub(super) fn drawing_look(floor: f32, wrong: bool) -> BoundaryLook {
    let mut look = BoundaryLook { floor, walls: Walls::None, outline: true, ..BoundaryLook::default() };
    look.floor_line = if wrong { DRAWN_WRONG } else { DRAWN };
    look.sizes[3] = DRAWN_WIDTH;
    look
}

/// Colour of the old boundary while a new one is drawn, in linear light, and
/// how much weaker it is than otherwise, though never too weak to be seen.
pub(super) const OLD: ([f32; 3], f32) = ([0.45, 0.45, 0.45], 0.7);

/// The old boundary while a new one is drawn.  It still warns somebody who
/// walks up to it, but it can't be taken for the new line: it is grey, and
/// the hand that draws, which often is close to it, doesn't bring it up.
fn old_boundary_look(settings: &WallSettings, boundary: &Boundary, room: &RoomOrigins, near: Near) -> BoundaryLook {
    let mut look = boundary_look(settings, boundary, room, &Near { controllers: Vec::new(), dashboard: false, ..near });
    // A line that can't be used is red; the old boundary mustn't be.  What
    // is left of a warning fades away in its own colour.
    look.warning = [OLD.0[0], OLD.0[1], OLD.0[2], 0.0];
    look.touches.iter_mut().for_each(|touch| touch[1] = 0.0);
    for color in [&mut look.wall, &mut look.floor_line, &mut look.posts] {
        *color = [OLD.0[0], OLD.0[1], OLD.0[2], (color[3] * OLD.1).max(LEAST_OPACITY)];
    }
    look.outline = false;
    look.markers = Markers::default();
    look
}

/// How strongly the edge of the play area shows, and where.
pub(super) fn boundary_look(settings: &WallSettings, boundary: &Boundary, room: &RoomOrigins, near: &Near) -> BoundaryLook {
    let at = |place: &Placement| [place.position[0], place.position[2]];
    let outside = distance_to_edge(&boundary.corners, at(&near.head)).is_some_and(|d| d < 0.0);
    let [red, green, blue] = settings.warning;
    let whole = near.dashboard && settings.in_dashboard;
    let mut look = BoundaryLook {
        wall: settings.color,
        floor_line: settings.floor_color,
        posts: settings.post_color,
        marker_color: settings.marker_color,
        warning: [red, green, blue, if outside && settings.warns_outside { 1.0 } else { 0.0 }],
        floor: boundary.floor,
        height: settings.height,
        walls: settings.walls,
        line: settings.line,
        sizes: settings.sizes,
        fill: settings.fill,
        top_fade: settings.top_fade,
        top_line: settings.top_line,
        softness: settings.softness,
        moved: 0.0,
        floor_glow: settings.floor_glow,
        outside_fill: settings.outside_fill,
        outline: settings.outline,
        everywhere: if whole { 1.0 } else { 0.0 },
        devices: [[0.0; 4]; MAX_BOUNDARY_DEVICES],
        touches: [[0.0; 4]; MAX_BOUNDARY_DEVICES],
        markers: Markers {
            origin: at(&room.standing),
            yaw: yaw_of(&room.standing),
            play_area: room.play_area,
            center: settings.center_marker,
            forward: settings.forward_marker,
            show_play_area: settings.play_area,
        },
    };
    let head = settings.headset.then_some((near.head, settings.fade_distance));
    let controllers = near.controllers.iter().filter(|_| settings.controllers).map(|place| (*place, settings.controller_distance));
    let places = look.devices.iter_mut().zip(&mut look.touches);
    for ((slot, touch), (device, fade)) in places.zip(head.into_iter().chain(controllers)) {
        let [x, z] = at(&device);
        let Some(distance) = distance_to_edge(&boundary.corners, [x, z]) else { continue };
        *slot = [x, z, closeness(distance, settings.full_distance.min(fade * 0.95), fade), settings.reach + distance.abs()];
        *touch = [device.position[1], pattern::heat_at(distance, settings.warning_distance), pattern::TOUCH_REACH + distance.abs(), distance.abs()];
    }
    look
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use openvrx_config::RuntimeConfig;

    fn boundary() -> Boundary {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        let corners = vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
        Boundary { floor: 0.0, mesh: Some(Arc::new(BoundaryMesh::new(&gpu, &corners).expect("a mesh"))), corners, drawing: None }
    }

    fn near(x: f32) -> Near {
        Near { head: Placement::new(Vec3::new(x, 1.6, 0.0), Quat::IDENTITY), controllers: Vec::new(), dashboard: false }
    }

    #[test]
    fn a_picture_has_a_size_only_where_there_is_a_floor_for_it() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        let image = openvrx_assets::Rgba { width: 2, height: 1, pixels: vec![200; 8] };
        let image = super::super::paint::models::picture(&gpu, &image).expect("a picture");
        let dome = Some(Dome { radius: 9.0, camera_height: 1.4 });
        let set_up = RoomOrigins { play_area: [2.0, 2.0], ..RoomOrigins::default() };
        let low = RoomOrigins { standing: Placement::new(Vec3::new(0.0, -0.4, 0.0), Quat::IDENTITY), ..RoomOrigins::default() };
        for room in [set_up, low] {
            assert!(matches!(around(&image, dome, &room), Backdrop::Dome(_, shown) if Some(shown) == dome));
            assert!(matches!(around(&image, None, &room), Backdrop::Panorama(_)));
        }
        // Before anybody has set the room up, the origin may be at the head.
        assert!(matches!(around(&image, dome, &RoomOrigins::default()), Backdrop::Panorama(_)));
    }

    fn look_with(config: &RuntimeConfig, near: &Near) -> BoundaryLook {
        let boundary = boundary();
        boundary_look(&Settings::from(config).walls, &boundary, &RoomOrigins::default(), near)
    }

    #[test]
    fn the_edge_appears_when_somebody_comes_close_and_stays_outside() {
        let config = RuntimeConfig::default();
        let closeness = |x: f32| look_with(&config, &near(x)).devices[0];
        assert_eq!(closeness(0.0)[2], 0.0);
        assert!((closeness(0.65)[2] - 0.5).abs() < 1e-5, "half of the distance");
        assert_eq!(closeness(1.0)[2], 1.0);
        let outside = closeness(3.0);
        assert!(outside[2] == 1.0 && outside[3] > 3.0, "it reaches back to the edge: {outside:?}");
    }

    #[test]
    fn the_old_boundary_still_warns_the_head_while_a_new_one_is_drawn() {
        let mut config = RuntimeConfig::default();
        config.boundary.in_dashboard = true;
        config.boundary.center_marker = true;
        config.boundary.floor_outline = true;
        let boundary = boundary();
        let look = |x: f32, hand: f32| {
            let hand = Placement::new(Vec3::new(hand, 1.0, 0.0), Quat::IDENTITY);
            let near = Near { controllers: vec![hand], dashboard: true, ..near(x) };
            old_boundary_look(&Settings::from(&config).walls, &boundary, &RoomOrigins::default(), near)
        };
        assert!(!look(0.0, 0.95).shows(), "the hand draws along it");
        let close = look(0.9, 0.0);
        assert!(close.shows() && close.devices[0][2] > 0.7 && close.wall[3] > 0.3, "{close:?}");
        assert_eq!(close.wall[..3], OLD.0);
        assert!(close.warning[3] == 0.0 && look(0.99, 0.0).touches[0][1] == 0.0, "it stays grey");
        assert!(!close.markers.center);
    }

    #[test]
    fn a_faint_old_boundary_gets_no_fainter_while_a_new_one_is_drawn() {
        let mut config = RuntimeConfig::default();
        let look = |config: &RuntimeConfig| old_boundary_look(&Settings::from(config).walls, &boundary(), &RoomOrigins::default(), near(0.9));
        config.boundary.opacity = 0.0;
        let faint = look(&config);
        assert_eq!([faint.wall[3], faint.floor_line[3], faint.posts[3]], [LEAST_OPACITY; 3]);
        config.boundary.opacity = 0.8;
        assert!((look(&config).wall[3] - 0.56).abs() < 1e-6, "others are weaker than usual");
    }

    #[test]
    fn a_warning_fades_to_grey_when_a_new_boundary_is_begun() {
        let mut config = RuntimeConfig::default();
        config.boundary.outside.recolor = true;
        let (boundary, settings, room) = (boundary(), Settings::from(&config).walls, RoomOrigins::default());
        let mut reveal = crate::renderer::reveal::Reveal::default();
        let mut now = 0;
        let mut shown = |look: &dyn Fn() -> BoundaryLook, refreshes: u32| {
            let mut shown = look();
            for _ in 0..refreshes {
                now += 10_000_000;
                shown = look();
                reveal.follow(Some(&mut shown), 0.0, now);
            }
            shown
        };
        let warned = shown(&|| boundary_look(&settings, &boundary, &room, &near(1.1)), 60);
        assert!(warned.warning[3] == 1.0 && warned.touches[0][1] == 1.0, "{warned:?}");
        // Some of it is still there right after that, and it isn't black.
        let fading = shown(&|| old_boundary_look(&settings, &boundary, &room, near(1.1)), 5);
        assert!(fading.warning[3] > 0.5 && fading.touches[0][1] > 0.5, "{fading:?}");
        assert_eq!(fading.warning[..3], OLD.0);
        let after = shown(&|| old_boundary_look(&settings, &boundary, &room, near(1.1)), 60);
        assert_eq!((after.warning[3], after.touches[0][1]), (0.0, 0.0));
    }

    #[test]
    fn who_is_close_enough_to_be_warned_counts_before_the_walls_appear() {
        let mut config = RuntimeConfig::default();
        config.boundary.floor_outline = true;
        config.boundary.warning_distance = 0.7;
        config.boundary.controller_fade_distance = Some(0.1);
        let mut who = near(0.0);
        who.controllers = vec![Placement::new(Vec3::new(0.7, 1.0, 0.0), Quat::IDENTITY)];
        let look = look_with(&config, &who);
        assert!(look.devices.iter().all(|device| device[2] == 0.0), "no wall yet");
        assert!(look.touches[1][1] > 0.1 && look.devices_used() == 2, "{:?}", look.touches[1]);
        assert!((look.touches[1][3] - 0.3).abs() < 1e-5, "its own distance");
    }

    #[test]
    fn it_can_be_fully_there_before_the_edge() {
        let mut config = RuntimeConfig::default();
        config.boundary.fade_distance = 1.0;
        config.boundary.full_distance = 0.5;
        let at = |x: f32| look_with(&config, &near(x)).devices[0][2];
        // 0.25 m from the edge it is fully there; at 0.75 m half.
        assert_eq!(at(0.75), 1.0);
        assert!((at(0.25) - 0.5).abs() < 1e-5);
        assert_eq!(at(0.0), 0.0, "a metre from the edge");
    }

    #[test]
    fn headset_and_controllers_count_on_their_own() {
        let mut config = RuntimeConfig::default();
        config.boundary.controller_fade_distance = Some(0.2);
        let mut who = near(0.0);
        who.controllers = vec![Placement::new(Vec3::new(0.9, 1.0, 0.0), Quat::IDENTITY)];
        let look = look_with(&config, &who);
        assert_eq!(look.devices[0][2], 0.0);
        assert!((look.devices[1][2] - 0.5).abs() < 1e-5, "the controller is 0.1 m from the edge: {:?}", look.devices[1]);
        config.boundary.headset = false;
        let look = look_with(&config, &who);
        assert!((look.devices[0][2] - 0.5).abs() < 1e-5, "only the controller");
        config.boundary.controllers = false;
        assert!(look_with(&config, &who).devices.iter().all(|d| d[2] == 0.0));
    }

    #[test]
    fn leaving_turns_it_into_the_warning_colour() {
        let mut config = RuntimeConfig::default();
        config.boundary.outside.recolor = true;
        let inside = look_with(&config, &near(0.5));
        let outside = look_with(&config, &near(1.5));
        assert_eq!(outside.warning[..3], config.boundary.outside.color.linear());
        assert_eq!((inside.warning[3], outside.warning[3]), (0.0, 1.0));
        assert_eq!(outside.wall, inside.wall, "the colour comes over it");
        config.boundary.outside.recolor = false;
        assert_eq!(look_with(&config, &near(1.5)).warning[3], 0.0);
    }

    #[test]
    fn who_touches_the_edge_is_warned_there() {
        let mut config = RuntimeConfig::default();
        config.boundary.warning_distance = 0.2;
        let mut who = near(0.0);
        let mut heat = |config: &RuntimeConfig, x: f32| {
            who.controllers = vec![Placement::new(Vec3::new(x, 1.1, 0.0), Quat::IDENTITY)];
            look_with(config, &who).touches[1]
        };
        assert_eq!(heat(&config, 0.75)[1], 0.0, "a quarter of a metre away");
        let near_it = heat(&config, 0.87);
        assert!(near_it[1] > 0.1 && near_it[1] < 0.9 && near_it[0] == 1.1, "{near_it:?}");
        assert_eq!(heat(&config, 0.98)[1], 1.0);
        // A hand that is through it still reaches back to it.
        let through = heat(&config, 1.8);
        assert!(through[1] == 1.0 && through[2] > 1.0, "{through:?}");
        config.boundary.warning_distance = 0.0;
        assert_eq!(heat(&config, 1.0)[1], 0.0, "off");
    }

    #[test]
    fn the_dashboard_can_show_all_of_it() {
        let mut config = RuntimeConfig::default();
        let mut who = near(0.0);
        who.dashboard = true;
        assert!(!look_with(&config, &who).shows(), "not unless asked for");
        config.boundary.in_dashboard = true;
        let look = look_with(&config, &who);
        assert!(look.shows() && look.everywhere == 1.0);
    }

    #[test]
    fn markers_follow_the_standing_origin() {
        let mut config = RuntimeConfig::default();
        config.boundary.center_marker = true;
        let boundary = boundary();
        let turned = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let room = RoomOrigins { standing: Placement::new(Vec3::new(0.5, 0.0, -0.25), turned), play_area: [2.0, 1.5], ..Default::default() };
        let look = boundary_look(&Settings::from(&config).walls, &boundary, &room, &near(0.0));
        assert_eq!((look.markers.origin, look.markers.play_area), ([0.5, -0.25], [2.0, 1.5]));
        assert!((look.markers.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5 && look.markers.center && !look.markers.forward);
    }

    #[test]
    fn more_devices_than_fit_are_no_problem() {
        let mut who = near(0.0);
        who.controllers = vec![Placement::default(); 40];
        let look = look_with(&RuntimeConfig::default(), &who);
        assert_eq!(look.devices.len(), MAX_BOUNDARY_DEVICES);
    }
}
