//! What the next refresh shows: puts programs, overlays, the room and the
//! devices together into a [`Picture`].

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{DevicePose, Placement, RoomOrigins, RuntimeBlock, DEVICE_CONNECTED, DEVICE_POSE_VALID, RUNTIME_DASHBOARD_OPEN};

use super::overlays::{self, Overlay};
use super::paint::boundary::{distance_to_edge, BoundaryMesh};
use super::paint::models::GpuModel;
use super::picture::{
    Backdrop, BoundaryLook, EyeView, Markers, ModelInstance, Picture, Sampled, Surroundings, Walls, MAX_BOUNDARY_DEVICES,
};
use super::sessions::Session;
use super::settings::{Settings, WallSettings};
use super::stage::{Stage, FROZEN_NS};
use crate::api::OverlayLayer;

/// Height of the eyes while no headset has ever reported a pose.
const EYE_HEIGHT: f32 = 1.6;
/// [`openvrx_ipc::shared::DeviceBlock::class`] of a headset and a controller.
const HEADSET: u32 = 1;
const CONTROLLER: u32 = 2;
const TRACKER: u32 = 3;
const BASE_STATION: u32 = 4;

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
    /// The time now.
    pub now_ns: u64,
    /// When the picture lights up.
    pub lights_up_ns: u64,
    /// When the compositor started, for what moves in the surroundings.
    pub started_ns: u64,
}

/// Where the head is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Head {
    /// Its pose when the picture lights up.
    pub placement: Placement,
    /// When the pose was read.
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

/// The scene application to show: the chosen one, if it has delivered a
/// frame, and with `fade_on_hang` not too long ago.
pub fn wanted(sessions: &BTreeMap<u32, Session>, scene: Option<u32>, now_ns: u64, fade_on_hang: bool) -> Option<u32> {
    let session = sessions.get(&scene?)?;
    let fresh = !fade_on_hang || now_ns.saturating_sub(session.fresh_ns) < FROZEN_NS;
    let alive = session.frame.is_some() && fresh;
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
        let head = head_at(self.runtime, self.lights_up_ns);
        let eyes = eyes_of(self.geometry, &head);
        picture.eyes = Some(eyes);

        self.add_worlds(sessions, &head, &eyes, picture);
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

    /// The worlds of programs, and the colours over them.
    fn add_worlds(&self, sessions: &BTreeMap<u32, Session>, head: &Placement, eyes: &[EyeView; 2], picture: &mut Picture) {
        let shown = self.stage.session().and_then(|id| sessions.get(&id));
        let own_surroundings = shown.map_or(0.0, |s| s.surroundings.at(self.now_ns)[0]);
        picture.world_weight = self.stage.weight() * (1.0 - own_surroundings.clamp(0.0, 1.0));
        if picture.world_weight > 0.0 {
            match shown {
                Some(session) => {
                    if let Some(frame) = &session.frame {
                        frame.place(head, eyes, session.ledger.limits.asynchronous_reprojection, &mut picture.world);
                    }
                }
                None => {
                    if let Some(frame) = self.stage.kept() {
                        frame.place(head, eyes, true, &mut picture.world);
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
                frame.place(head, eyes, session.ledger.limits.asynchronous_reprojection, &mut picture.overlays);
            }
        }
    }

    /// The program's own surroundings, the user's panorama, or the drawn
    /// place.
    fn surroundings(&self, sessions: &mut BTreeMap<u32, Session>, room: &RoomOrigins) -> Surroundings {
        let settings = self.settings;
        let own = self.scene.and_then(|id| sessions.get_mut(&id)).and_then(|s| s.sky().cloned());
        let (backdrop, brightness) = match (own, self.panorama) {
            (Some(sky), _) => (sky, 1.0),
            (None, Some(image)) => (Backdrop::Panorama([image.clone(), image.clone()]), settings.brightness),
            (None, None) if settings.place => {
                // The dunes are no setting any more; the place has none.
                (Backdrop::Drawn { colors: settings.colors, grid: settings.grid, dunes: false }, settings.brightness)
            }
            (None, None) => (Backdrop::Plain(settings.colors.horizon), settings.brightness),
        };
        Surroundings { backdrop, origin: room.standing, brightness, seconds: self.now_ns.saturating_sub(self.started_ns) as f32 / 1e9 }
    }
}

/// Who is near the edge of the play area.
struct Near {
    /// The head.
    head: Placement,
    /// The controllers.
    controllers: Vec<Placement>,
    /// The dashboard is open.
    dashboard: bool,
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
/// how much weaker it is than otherwise.
pub(super) const OLD: ([f32; 3], f32) = ([0.45, 0.45, 0.45], 0.7);

/// The old boundary while a new one is drawn.  It still warns somebody who
/// walks up to it, but it can't be taken for the new line: it is grey, and
/// the hand that draws, which often is close to it, doesn't bring it up.
fn old_boundary_look(settings: &WallSettings, boundary: &Boundary, room: &RoomOrigins, near: Near) -> BoundaryLook {
    let mut look = boundary_look(settings, boundary, room, &Near { controllers: Vec::new(), dashboard: false, ..near });
    for color in [&mut look.wall, &mut look.floor_line, &mut look.posts] {
        *color = [OLD.0[0], OLD.0[1], OLD.0[2], color[3] * OLD.1];
    }
    look.outline = false;
    look.markers = Markers::default();
    look
}

/// How strongly the edge of the play area shows, and where.
fn boundary_look(settings: &WallSettings, boundary: &Boundary, room: &RoomOrigins, near: &Near) -> BoundaryLook {
    let at = |place: &Placement| [place.position[0], place.position[2]];
    let outside = distance_to_edge(&boundary.corners, at(&near.head)).is_some_and(|d| d < 0.0);
    let warned = |color: [f32; 4]| match settings.warning.filter(|_| outside) {
        Some([red, green, blue]) => [red, green, blue, color[3]],
        None => color,
    };
    let whole = near.dashboard && settings.in_dashboard;
    let mut look = BoundaryLook {
        wall: warned(settings.color),
        floor_line: warned(settings.floor_color),
        posts: warned(settings.post_color),
        marker_color: settings.marker_color,
        floor: boundary.floor,
        height: settings.height,
        walls: settings.walls,
        line: settings.line,
        sizes: settings.sizes,
        outline: settings.outline || whole,
        everywhere: if whole { 1.0 } else { 0.0 },
        devices: [[0.0; 4]; MAX_BOUNDARY_DEVICES],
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
    for (slot, (device, fade)) in look.devices.iter_mut().zip(head.into_iter().chain(controllers)) {
        let [x, z] = at(&device);
        let Some(distance) = distance_to_edge(&boundary.corners, [x, z]) else { continue };
        *slot = [x, z, closeness(distance, settings.full_distance.min(fade * 0.95), fade), settings.reach + distance.abs()];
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
        assert!(!close.markers.center);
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
        let warning = config.boundary.outside.color.linear();
        assert_ne!(inside.wall[..3], warning);
        assert_eq!((&outside.wall[..3], &outside.floor_line[..3]), (&warning[..], &warning[..]));
        assert_eq!(outside.wall[3], inside.wall[3], "as opaque as before");
    }

    #[test]
    fn the_dashboard_can_show_all_of_it() {
        let mut config = RuntimeConfig::default();
        let mut who = near(0.0);
        who.dashboard = true;
        assert!(!look_with(&config, &who).shows(), "not unless asked for");
        config.boundary.in_dashboard = true;
        let look = look_with(&config, &who);
        assert!(look.shows() && look.everywhere == 1.0 && look.outline);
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
