//! Everybody who takes part and everything around them, as the frame loop
//! knows it.

use std::collections::BTreeMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{RuntimeBlock, RUNTIME_DASHBOARD_OPEN};

/// Whether the dashboard is open.
fn dashboard_open(runtime: &RuntimeBlock) -> bool {
    runtime.flags.load(std::sync::atomic::Ordering::Acquire) & RUNTIME_DASHBOARD_OPEN != 0
}

use super::camera::{self, CameraLayer, Showing};
use super::command::Change;
use super::overlays::Overlay;
use super::paint::boundary::distance_to_edge;
use super::paint::models::GpuModel;
use super::picture::{Picture, Sampled};
use super::plan::{self, Boundary, Head, Scenery};
use super::presence::Loading;
use super::reports::{Note, Reports};
use super::reveal::Reveal;
use super::sessions::{Doing, Session, Timing};
use super::settings::Settings;
use super::stage::Stage;
use crate::api::CompositorEvent;

/// Why a session can't go on when the compositor's textures are gone.
const DEVICE_LOST: &str = "the graphics device was lost";

/// Programs, overlays, the room and the surroundings.
pub struct World {
    /// The user's settings.
    pub settings: Settings,
    /// The edge of the play area.
    pub boundary: Option<Boundary>,
    /// The user's own panorama.
    pub panorama: Option<Sampled>,
    /// Render models by device.
    pub models: BTreeMap<u32, Arc<GpuModel>>,
    /// Whose world is seen.
    pub stage: Stage,
    /// The headset's camera.
    pub camera: CameraLayer,
    reveal: Reveal,
    sessions: BTreeMap<u32, Session>,
    overlays: Vec<Overlay>,
    scene: Option<u32>,
    loading: Loading,
    notes: Sender<Note>,
}

impl World {
    /// An empty one.
    pub fn new(settings: Settings, camera: CameraLayer, notes: Sender<Note>) -> Self {
        Self {
            settings,
            boundary: None,
            panorama: None,
            models: BTreeMap::new(),
            stage: Stage::default(),
            camera,
            reveal: Reveal::default(),
            sessions: BTreeMap::new(),
            overlays: Vec::new(),
            scene: None,
            loading: Loading::default(),
            notes,
        }
    }

    /// Nobody takes part.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    fn note(&self, note: Note) {
        // The receiver outlives the frame loop.
        let _ = self.notes.send(note);
    }

    /// Something is different.  `generation` is the number of the graphics
    /// device in use, and `read_until` that of the last work that may have
    /// read the images of programs.
    pub fn change(&mut self, change: Change, now_ns: u64, generation: Option<u64>, read_until: u64) {
        match change {
            Change::Open(made_on, session) => self.open(*session, generation == Some(made_on)),
            Change::Close(id) => self.close(id),
            Change::Scene(scene) => self.scene = scene,
            Change::Limits(id, limits) => {
                if let Some(session) = self.sessions.get_mut(&id) {
                    session.ledger.limits = limits;
                }
            }
            Change::Fade { session, color, seconds } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.fade.turn(color, seconds, now_ns);
                }
            }
            Change::Surroundings { session, visible, seconds } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.surroundings.turn([if visible { 1.0 } else { 0.0 }], seconds, now_ns);
                }
            }
            Change::Sky(session, sky) => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.set_sky(sky);
                }
            }
            Change::AddChain { session, number, views } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.add_chain(number, views);
                }
            }
            Change::RemoveChain { session, number } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.remove_chain(number, now_ns);
                }
            }
            Change::AddOverlay(overlay) => self.overlays.push(*overlay),
            Change::SetOverlay(id, state) => {
                if let Some(overlay) = self.overlays.iter_mut().find(|o| o.id == id) {
                    overlay.set_state(*state);
                }
            }
            Change::OverlayImage { overlay, image, fence_value, update } => {
                if let Some(overlay) = self.overlays.iter_mut().find(|o| o.id == overlay) {
                    if let Some(session) = self.sessions.get_mut(&overlay.session) {
                        session.ledger.updates.requested(overlay.id, update);
                        overlay.set_image(image, fence_value);
                    }
                }
            }
            Change::RemoveOverlay(id) => {
                if let Some(at) = self.overlays.iter().position(|o| o.id == id) {
                    let overlay = self.overlays.swap_remove(at);
                    if let Some(session) = self.sessions.get_mut(&overlay.session) {
                        session.ledger.updates.took_effect(id, read_until);
                    }
                }
            }
        }
    }

    fn open(&mut self, mut session: Session, usable: bool) {
        if !usable {
            // Its fence lives on a graphics device that is gone.
            session.ledger.give_up();
            self.note(Note::Event(CompositorEvent::SessionLost { session: session.id(), reason: DEVICE_LOST.into() }));
        }
        self.sessions.insert(session.id(), session);
    }

    fn close(&mut self, id: u32) {
        let Some(mut session) = self.sessions.remove(&id) else { return };
        self.overlays.retain(|o| o.session != id);
        if self.scene == Some(id) {
            self.scene = None;
        }
        let last = session.frame.take().filter(|_| session.ledger.setup.kind == AppKind::Scene);
        self.stage.closed(id, last);
        self.note(Note::Trash(Box::new(session)));
    }

    /// The graphics device is gone, and with it everything that was made on
    /// it.
    pub fn lose_everything(&mut self) {
        for session in self.sessions.values_mut().filter(|s| !s.ledger.is_lost()) {
            session.ledger.give_up();
            let event = CompositorEvent::SessionLost { session: session.id(), reason: DEVICE_LOST.into() };
            let _ = self.notes.send(Note::Event(event));
        }
        for session in self.sessions.values_mut() {
            session.forget_images();
        }
        self.overlays.clear();
        self.stage = Stage::default();
        self.boundary = None;
        self.panorama = None;
        self.camera.forget();
        self.models.clear();
    }

    /// See how far the programs are with their frames.  Returns whether one
    /// of them still works on one.
    pub fn watch(&mut self, now_ns: u64) -> bool {
        self.sessions.values_mut().filter(|s| !s.ledger.is_lost()).fold(false, |busy, session| session.watch(now_ns) | busy)
    }

    /// Read the newest finished frames for the refresh `vsync_ns`, before any
    /// command is carried out ([`Session::look`]).
    pub fn look(&mut self, now_ns: u64, vsync_ns: u64, refresh_ns: u64) {
        for session in self.sessions.values_mut().filter(|s| !s.ledger.is_lost()) {
            session.watch(now_ns);
            session.look(now_ns, vsync_ns, refresh_ns);
        }
    }

    /// Take over the frames and pictures that are finished, and tell the
    /// programs what became of the last ones.  `device_is_lost` says whether
    /// the compositor's own graphics device is gone.
    pub fn take_over(&mut self, now_ns: u64, lights_up_ns: u64, read_until: u64, device_is_lost: impl Fn() -> bool) {
        let notes = &self.notes;
        // The receiver outlives the frame loop.
        let tell = |event: CompositorEvent| drop(notes.send(Note::Event(event)));
        for (id, session) in &mut self.sessions {
            if session.ledger.died() {
                // Both look the same: the fence can't be reached any more.
                let reason = if device_is_lost() { DEVICE_LOST } else { "its program ended, or lost its graphics device" };
                tell(CompositorEvent::SessionLost { session: *id, reason: reason.into() });
            }
            if session.ledger.is_lost() {
                continue;
            }
            let fresh = session.take(now_ns, lights_up_ns, read_until, |setup, why| {
                drop(notes.send(Note::Warning(format!("{} (process {}): {why}; it is left out", setup.name, setup.pid))));
            });
            if fresh && session.ledger.stats.fresh == 1 {
                tell(CompositorEvent::FirstFrame { session: *id });
            }
            session.ledger.publish_stats();
        }
        for overlay in &mut self.overlays {
            let Some(session) = self.sessions.get_mut(&overlay.session).filter(|s| !s.ledger.is_lost()) else { continue };
            if overlay.take(&session.ledger.fence) {
                session.ledger.updates.took_effect(overlay.id, read_until);
            }
        }
    }

    /// Move on to `now_ns`: worlds appear and disappear, and the world gets
    /// darker behind an open dashboard.
    pub fn advance(&mut self, now_ns: u64, dashboard_open: bool) {
        let wanted = plan::wanted(&mut self.sessions, self.scene, now_ns, self.settings.fade_on_hang);
        self.stage.advance(now_ns, wanted, if dashboard_open { self.settings.dim } else { 0.0 });
        let loads = |id: &u32| self.sessions.get(id).is_some_and(|s| !s.ledger.is_lost() && s.presence.is_loading());
        if let Some(session) = self.loading.follow(self.scene.filter(loads), now_ns) {
            self.note(Note::Event(CompositorEvent::Loading { session }));
        }
    }

    /// Write down what is seen when the picture lights up.  The head pose is
    /// read last.  `headset_turns` as in [`Scenery`].
    pub fn plan(
        &mut self,
        runtime: &RuntimeBlock,
        geometry: &DisplayGeometry,
        headset_turns: bool,
        now_ns: u64,
        lights_up_ns: u64,
        picture: &mut Picture,
    ) -> Head {
        let scenery = Scenery {
            runtime,
            geometry,
            settings: &self.settings,
            panorama: self.panorama.as_ref(),
            boundary: self.boundary.as_ref(),
            models: &self.models,
            stage: &self.stage,
            scene: self.scene,
            overlays: &self.overlays,
            headset_turns,
            now_ns,
            lights_up_ns,
        };
        let head = scenery.plan(&mut self.sessions, picture);
        self.reveal.follow(picture.boundary.as_mut().map(|(_, look)| look), self.settings.walls.speed, now_ns);
        let showing = Showing { shown: self.camera.is_shown(), dashboard: dashboard_open(runtime), near_edge: self.head_near_edge(&head) };
        let floor = camera::floor(&runtime.room.load());
        self.camera.place(&self.settings.camera, showing, &head.placement, floor, lights_up_ns, &mut picture.camera);
        head
    }

    /// How close the head is to the edge of the play area, 0 to 1, as the
    /// boundary measures it.
    fn head_near_edge(&self, head: &Head) -> f32 {
        let walls = &self.settings.walls;
        let Some(boundary) = self.boundary.as_ref().filter(|_| walls.enabled) else { return 0.0 };
        let [x, _, z] = head.placement.position;
        let Some(distance) = distance_to_edge(&boundary.corners, [x, z]) else { return 0.0 };
        plan::closeness(distance, walls.full_distance.min(walls.fade_distance * 0.95), walls.fade_distance)
    }

    /// The graphics card has finished the work up to `done`: programs get
    /// back the images nothing reads any more.
    pub fn let_go(&mut self, done: u64) {
        for session in self.sessions.values_mut().filter(|s| !s.ledger.is_lost()) {
            session.ledger.let_go(done);
        }
    }

    /// Let the programs draw their next frames.
    pub fn offer_tickets(&mut self, timing: &Timing) {
        for session in self.sessions.values_mut().filter(|s| !s.ledger.is_lost()) {
            session.offer_ticket(timing, self.scene);
        }
    }

    /// How the scene application in the picture is doing, if it can be seen.
    pub fn shown(&self, now_ns: u64) -> Option<Doing> {
        let session = self.stage.session().filter(|_| self.stage.weight() > 0.0).and_then(|id| self.sessions.get(&id))?;
        Some(session.doing(now_ns))
    }

    /// Report how the programs are doing.
    pub fn report(&self, reports: &mut Reports) {
        reports.activities.retain(|id, _| self.sessions.contains_key(id));
        for (id, session) in &self.sessions {
            reports.activities.insert(*id, session.activity());
        }
    }
}
