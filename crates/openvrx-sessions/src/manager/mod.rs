//! Programs with a session: which of them draws the world, who gets input,
//! and what each of them owns.
//!
//! A program that draws the world (a *scene application*) has the user to
//! itself.  The newest one wins: when a second one opens its session, the
//! first is closed, as in SteamVR (see [`Patience`]).  Overlay programs run
//! beside it.
//!
//! The manager never waits for the compositor while it holds its own lock,
//! and the compositor only ever reports back through a queue that
//! [`SessionManager::tick`] empties, so the two can't wait for each other.

mod answers;
mod closing;
mod effects;
mod host;
mod keyboard;
mod launches;
mod limits;
mod notices;
mod overlays;
mod room;
mod sessions;
mod system_button;
mod taken;

pub use closing::Patience;
pub use host::{Host, HostResult};
pub use limits::limits_for;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use openvrx_compositor::api::{ApiError, BoundaryShape, CompositorApi, CompositorEvent, CompositorServices, Headset};
use openvrx_config::RuntimeConfig;
use openvrx_core::camera::CameraState;
use system_button::Click;
use openvrx_core::device::DeviceClass;
use openvrx_core::display::{DisplayGeometry, HeadsetDisplay};
use openvrx_core::events::RuntimeEvent;
use openvrx_core::runtime::Runtime;
use openvrx_ipc::events;
use openvrx_ipc::session::{AppErrorCode, AppKind, AppResponse, OverlayPurpose, OverlayState, SceneState};
use openvrx_ipc::shared::{
    runtime_block_name, AppEvent, MirrorBlock, RuntimeBlock, SessionState, SharedBlock, RUNTIME_DASHBOARD_OPEN, RUNTIME_PRESENTING,
    RUNTIME_STARTING,
};
use openvrx_room_setup::RoomSetup;
use tokio::sync::broadcast;

use crate::lock;
use crate::publisher::StatePublisher;
use keyboard::Keyboard;
use notices::NoticeRecord;
use overlays::Overlay;
use sessions::{stop, Session};

#[derive(Default)]
struct Inner {
    sessions: BTreeMap<u32, Session>,
    by_connection: HashMap<u64, u32>,
    overlays: BTreeMap<u32, Overlay>,
    notices: BTreeMap<u32, NoticeRecord>,
    /// Programs that were asked to quit and whose processes still run.
    leaving: Vec<closing::Leaving>,
    patience: Patience,
    /// Numbers are never used again, so a late request can't hit something
    /// else.
    last_session: u32,
    last_swapchain: u32,
    last_overlay: u32,
    last_notice: u32,
    /// The program that draws the world.
    scene: Option<u32>,
    /// What programs were told about it: how far it is, and its process.
    scene_state: (SceneState, u32),
    /// Keys somebody gave to processes, whatever these say themselves.
    identified: HashMap<u32, String>,
    dashboard_open: bool,
    /// Clicks of the system button that may become a double click.
    clicks: system_button::Clicks,
    /// The dashboard uses the controllers although it is closed.
    input_captured: bool,
    /// The connection of the program that keeps single inputs from the scene
    /// application.
    inputs_taken_by: Option<u64>,
    /// The dashboard has to look at the overlays it can point at again.
    targets_changed: bool,
    keyboard: Option<Keyboard>,
    /// Connections that look at a mirror texture.
    mirrors: BTreeSet<u64>,
    headset: Option<(Arc<dyn HeadsetDisplay>, Arc<DisplayGeometry>)>,
    /// The graphics card that programs were told to draw with.
    adapter: Option<u64>,
    config: RuntimeConfig,
    room: RoomSetup,
    boundary: BoundaryShape,
    /// The boundary as programs see it, from the standing origin.
    corners: Vec<[f32; 2]>,
}

/// Everything about the programs that run in VR.
pub struct SessionManager {
    runtime: Arc<Runtime>,
    host: Arc<dyn Host>,
    publisher: Arc<StatePublisher>,
    compositor: Mutex<Option<Arc<dyn CompositorApi>>>,
    inner: Mutex<Inner>,
    /// The games that are being started.
    launches: Mutex<launches::Launches>,
    compositor_events: Mutex<mpsc::Receiver<CompositorEvent>>,
    compositor_sender: Mutex<mpsc::Sender<CompositorEvent>>,
    bus: Mutex<broadcast::Receiver<RuntimeEvent>>,
    compositor_changed: AtomicBool,
}

type Answer = Result<AppResponse, ApiError>;

fn refuse(code: AppErrorCode, message: impl Into<String>) -> ApiError {
    ApiError::new(code, message)
}

impl SessionManager {
    /// Set up the shared memory and start publishing what the devices of
    /// `runtime` do.
    pub fn new(runtime: Arc<Runtime>, host: Arc<dyn Host>, config: RuntimeConfig, room: &RoomSetup) -> io::Result<Arc<Self>> {
        let block = Arc::new(SharedBlock::<RuntimeBlock>::create_or_take_over(&runtime_block_name())?);
        let publisher = Arc::new(StatePublisher::new(block));
        let (compositor_sender, compositor_events) = mpsc::channel();
        let bus = runtime.events().subscribe();
        let manager = Arc::new(Self {
            host,
            publisher: Arc::clone(&publisher),
            compositor: Mutex::new(None),
            inner: Mutex::new(Inner { config, ..Inner::default() }),
            launches: Mutex::default(),
            compositor_events: Mutex::new(compositor_events),
            compositor_sender: Mutex::new(compositor_sender),
            bus: Mutex::new(bus),
            compositor_changed: AtomicBool::new(false),
            runtime,
        });
        publisher.set_flag(RUNTIME_STARTING, true);
        limits::allow_camera(&manager.runtime, &lock(&manager.inner).config);
        manager.set_room(room);
        publisher.refresh(manager.runtime.registry());
        publisher.beat();
        publisher.block().publish();
        manager.runtime.registry().set_observer(Some(publisher));
        Ok(manager)
    }

    /// The shared memory's keeper.
    pub fn publisher(&self) -> &Arc<StatePublisher> {
        &self.publisher
    }

    /// What a compositor needs to work with this manager.
    pub fn compositor_services(&self, mirror: Option<Arc<SharedBlock<MirrorBlock>>>) -> CompositorServices {
        let sender = Mutex::new(lock(&self.compositor_sender).clone());
        CompositorServices {
            runtime: Arc::clone(self.publisher.block()),
            mirror,
            registry: Arc::clone(self.runtime.registry()),
            events: Arc::new(move |event| {
                // Nobody listens any more when the runtime is ending.
                let _ = lock(&sender).send(event);
            }),
        }
    }

    /// Use a compositor, or none.  Sessions that drew with the last one end.
    pub fn set_compositor(&self, compositor: Option<Arc<dyn CompositorApi>>) {
        *lock(&self.compositor) = compositor.clone();
        let (config, boundary) = {
            let mut inner = lock(&self.inner);
            inner.headset = None;
            inner.mirrors.clear();
            for session in inner.sessions.values_mut().filter(|s| matches!(s.request.kind, AppKind::Scene | AppKind::Overlay)) {
                stop(session);
            }
            (inner.config.clone(), inner.boundary.clone())
        };
        if let Some(compositor) = compositor {
            compositor.configure(&config);
            compositor.set_boundary(boundary);
        }
        self.compositor_changed.store(true, Ordering::Release);
    }

    /// The compositor in use.
    pub fn compositor(&self) -> Option<Arc<dyn CompositorApi>> {
        lock(&self.compositor).clone()
    }

    /// Drivers are (or aren't) still being loaded.
    pub fn set_starting(&self, starting: bool) {
        self.publisher.set_flag(RUNTIME_STARTING, starting);
    }

    /// Everything that isn't done on the spot.  Called every few
    /// milliseconds.
    pub fn tick(&self) {
        self.publisher.refresh(self.runtime.registry());
        self.forward_bus();
        self.handle_compositor_events();
        self.follow_headset();
        self.follow_adapter();
        self.system_button();
        self.follow_leaving(std::time::Instant::now());
        self.follow_launches();
        self.update_states();
        self.publisher.beat();
    }

    /// Open or close the dashboard on a click of the system button, and turn
    /// the camera on or off on a double click.
    fn system_button(&self) {
        let presses = self.publisher.take_system_presses();
        let now_ns = openvrx_core::time::shared_now_ns();
        let camera = self.runtime.registry().camera();
        let double = {
            let inner = lock(&self.inner);
            inner.config.camera.enabled && inner.config.camera.double_click && camera.state() != CameraState::Missing
        };
        let clicks: Vec<Click> = {
            let mut inner = lock(&self.inner);
            let mut clicks: Vec<Click> = (0..presses).filter_map(|_| inner.clicks.click(now_ns, double)).collect();
            clicks.extend(inner.clicks.wait(now_ns));
            clicks
        };
        for click in clicks {
            match click {
                Click::Dashboard => {
                    let open = self.dashboard_open();
                    if let Err(reason) = self.show_dashboard(!open) {
                        tracing::debug!(reason, "the system button did nothing");
                    }
                }
                Click::Camera => {
                    let shown = camera.toggle();
                    tracing::info!(shown, state = ?camera.state(), "a double click of the system button turned the camera {}", if shown { "on" } else { "off" });
                }
            }
        }
    }

    /// Pass the runtime's events on to programs.
    fn forward_bus(&self) {
        let mut bus = lock(&self.bus);
        loop {
            match bus.try_recv() {
                Ok(RuntimeEvent::PropertyChanged { device, property }) => {
                    if let Some(entry) = self.runtime.registry().get(device) {
                        self.publisher.property_changed(&entry, property);
                    }
                }
                Ok(_) => {}
                // Only events are lost: every value is published anyway.
                Err(broadcast::error::TryRecvError::Lagged(missed)) => tracing::debug!(missed, "runtime events were missed"),
                Err(_) => break,
            }
        }
    }

    fn handle_compositor_events(&self) {
        let received: Vec<_> = lock(&self.compositor_events).try_iter().collect();
        for event in received {
            match event {
                CompositorEvent::StatusChanged => {}
                CompositorEvent::FirstFrame { session } => {
                    if let Some(s) = lock(&self.inner).sessions.get(&session) {
                        tracing::info!(session, app = s.request.name, "its first frame is shown");
                    }
                    lock(&self.launches).shown(session, std::time::Instant::now());
                }
                CompositorEvent::Loading { session } => {
                    let inner = lock(&self.inner);
                    match session.and_then(|id| inner.sessions.get(&id)) {
                        Some(s) => tracing::info!(session, app = s.request.name, "it is loading; the surroundings are shown until it draws steadily"),
                        None => tracing::info!("no application is loading any more"),
                    }
                }
                CompositorEvent::SessionLost { session, reason } => {
                    if let Some(s) = lock(&self.inner).sessions.get_mut(&session) {
                        tracing::warn!(session, app = s.request.name, reason, "the compositor lost a session");
                        stop(s);
                    }
                }
            }
        }
    }

    /// Tell the compositor when the headset's display comes, changes or
    /// goes.
    fn follow_headset(&self) {
        let Some(compositor) = self.compositor() else { return };
        let entry = self.runtime.registry().get_by_index(0).filter(|e| e.connected() && e.descriptor().class == DeviceClass::HeadMountedDisplay);
        let current = entry.as_ref().and_then(|e| e.display()).map(|display| {
            let geometry = display.geometry();
            (display, geometry)
        });
        let first = self.compositor_changed.swap(false, Ordering::AcqRel);
        // Only the eyes are somewhere else: the IPD knob is being turned.
        let only_places = {
            let mut inner = lock(&self.inner);
            let same = match (&inner.headset, &current) {
                (None, None) => true,
                (Some((a, ga)), Some((b, gb))) => Arc::ptr_eq(a, b) && (Arc::ptr_eq(ga, gb) || ga == gb),
                _ => false,
            };
            if same && !first {
                return;
            }
            let before = std::mem::replace(&mut inner.headset, current.clone());
            !first && before.zip(current.as_ref()).is_some_and(|((a, ga), (b, gb))| Arc::ptr_eq(&a, b) && ga.is_same_but_for_places(gb))
        };
        let headset = match (current, entry) {
            (Some((display, geometry)), Some(entry)) => {
                let name = entry.descriptor().model;
                match geometry.validate() {
                    Ok(()) if only_places => {
                        tracing::debug!(headset = name, ipd = geometry.ipd(), "the eyes of the headset have moved");
                        Some(Headset { name, display })
                    }
                    Ok(()) => {
                        tracing::info!(headset = name, size = ?geometry.recommended_size, hz = geometry.refresh_hz, "a headset's display is there");
                        Some(Headset { name, display })
                    }
                    Err(reason) => {
                        tracing::error!(headset = name, reason, "the headset's driver describes its display in a way that can't be right");
                        None
                    }
                }
            }
            _ => None,
        };
        compositor.set_headset(headset);
    }

    /// The compositor chooses the graphics card, and programs read it with
    /// the headset's display.
    fn follow_adapter(&self) {
        let adapter = self.compositor().and_then(|compositor| compositor.adapter_luid());
        if std::mem::replace(&mut lock(&self.inner).adapter, adapter) != adapter {
            self.publisher.display_changed();
        }
    }

    /// Work out what every program may do, and tell those it changed for.
    fn update_states(&self) {
        let presenting = self.publisher.block().flags.load(Ordering::Acquire) & RUNTIME_PRESENTING != 0;
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let mut changed_overlays = Vec::new();
        if !has_dashboard(inner) {
            // It may have ended while it was open.
            if inner.dashboard_open {
                changed_overlays = self.set_dashboard_open(inner, false);
            }
            inner.input_captured = false;
            self.end_keyboard(inner, false);
        }
        // What the dashboard took from the game isn't needed once it is open.
        // It goes back only after the game has lost its input, and with a tick
        // in between: a trigger that is held right now would reach a game that
        // has just looked whether its input is there.
        if inner.dashboard_open && self.publisher.block().focused_session.load(Ordering::Acquire) == 0 {
            self.give_inputs_back(inner);
        }
        let input_is_elsewhere = inner.dashboard_open || inner.input_captured || inner.keyboard.is_some();
        let mut focused = 0;
        for (id, session) in &inner.sessions {
            let state = match session.request.kind {
                _ if session.stopping => SessionState::Stopping,
                AppKind::Background | AppKind::Utility => SessionState::Ready,
                _ if !presenting => SessionState::Idle,
                AppKind::Overlay => SessionState::Focused,
                AppKind::Scene if inner.scene != Some(*id) => SessionState::Idle,
                AppKind::Scene if session.block.running.load(Ordering::Acquire) == 0 => SessionState::Ready,
                AppKind::Scene if input_is_elsewhere => SessionState::Visible,
                AppKind::Scene => SessionState::Focused,
            };
            if state == SessionState::Focused && session.request.kind == AppKind::Scene {
                focused = *id;
            }
            let old = session.block.state.swap(state as u32, Ordering::AcqRel);
            if old != state as u32 {
                tracing::debug!(session = id, from = ?SessionState::from_raw(old), to = ?state, "the session's state changed");
            }
        }
        let old = self.publisher.block().focused_session.swap(focused, Ordering::AcqRel);
        if old != focused {
            let pid = |id: u32| inner.sessions.get(&id).map_or(0, |s| s.pid);
            self.announce_process(events::INPUT_FOCUS_CHANGED, pid(focused), pid(old));
        }
        let scene = sessions::scene_application(inner);
        if inner.scene_state != (scene.state, scene.pid) {
            inner.scene_state = (scene.state, scene.pid);
            self.publisher.announce_kind(events::SCENE_APPLICATION_STATE_CHANGED);
        }
        if std::mem::take(&mut inner.targets_changed) {
            self.tell_dashboard(inner, events::POINTER_TARGETS_CHANGED, 0);
        }
        drop(guard);
        self.apply_overlays(changed_overlays);
    }

    fn announce_process(&self, kind: u32, pid: u32, old_pid: u32) {
        let mut data = [0; 8];
        (data[0], data[1]) = (pid, old_pid);
        self.publisher.announce(AppEvent { kind, device: u32::MAX, data, ..Default::default() });
    }

    /// Tell only the dashboard that something happened.
    fn tell_dashboard(&self, inner: &Inner, kind: u32, number: u32) {
        let mut data = [0; 8];
        data[0] = number;
        let dashboards: BTreeSet<u32> = inner.overlays.values().filter(|o| o.purpose == OverlayPurpose::Dashboard).map(|o| o.session).collect();
        for session in dashboards {
            self.publisher.announce(AppEvent { kind, device: u32::MAX, session, data, ..Default::default() });
        }
    }

    /// The headset's own IPD knob or slider was moved to `metres`: the
    /// dashboard shows the new distance for a moment
    /// ([`events::HEADSET_IPD_CHANGED`]).
    pub fn headset_ipd_changed(&self, metres: f32) {
        let inner = lock(&self.inner);
        self.tell_dashboard(&inner, events::HEADSET_IPD_CHANGED, metres.to_bits());
    }

    /// Whether the dashboard is open.
    pub fn dashboard_open(&self) -> bool {
        lock(&self.inner).dashboard_open
    }

    /// Open or close the dashboard.
    pub fn show_dashboard(&self, visible: bool) -> Result<(), String> {
        let changed = {
            let mut inner = lock(&self.inner);
            if visible && !has_dashboard(&inner) {
                return Err("the dashboard isn't running".into());
            }
            if inner.dashboard_open == visible {
                return Ok(());
            }
            self.set_dashboard_open(&mut inner, visible)
        };
        self.apply_overlays(changed);
        Ok(())
    }

    /// Returns the overlays that look different now, for
    /// [`Self::apply_overlays`].
    fn set_dashboard_open(&self, inner: &mut Inner, open: bool) -> Vec<(u32, OverlayState)> {
        let mut changed = Vec::new();
        if !open {
            // `update_states` does it while the dashboard is open.
            self.give_inputs_back(inner);
        }
        for (id, overlay) in &inner.overlays {
            let (old, new) = (overlay.effective(inner.dashboard_open), overlay.effective(open));
            if old != new {
                self.announce_overlay(if new.visible { events::OVERLAY_SHOWN } else { events::OVERLAY_HIDDEN }, overlay.session, *id);
                inner.targets_changed |= overlay.input.mouse;
                changed.push((*id, new));
            }
        }
        inner.dashboard_open = open;
        self.publisher.set_flag(RUNTIME_DASHBOARD_OPEN, open);
        self.publisher.announce_kind(if open { events::DASHBOARD_OPENED } else { events::DASHBOARD_CLOSED });
        changed
    }

    /// Stop publishing.  Afterwards programs find no runtime.
    pub fn close(&self) {
        self.quit_all();
        self.runtime.registry().set_observer(None);
        self.publisher.close();
        self.set_compositor(None);
    }
}

impl Drop for SessionManager {
    fn drop(&mut self) {
        self.runtime.registry().set_observer(None);
        self.publisher.close();
    }
}

fn has_dashboard(inner: &Inner) -> bool {
    inner.overlays.values().any(|o| o.purpose == OverlayPurpose::Dashboard)
}

/// Whether the numbers a program sent are numbers.  One that isn't would
/// travel on into the compositor's matrices.
fn are_numbers<'a>(numbers: impl IntoIterator<Item = &'a f32>) -> bool {
    numbers.into_iter().all(|n| n.is_finite())
}
