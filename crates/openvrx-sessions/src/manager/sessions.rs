//! Opening and closing sessions, their textures, and which of them draws the
//! world.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_compositor::api::{SessionSetup, NO_HANDLE};
use openvrx_core::events::RuntimeEvent;
use openvrx_ipc::events;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{
    AppErrorCode, AppKind, AppResponse, SceneApplication, SceneState, SessionGrant, SessionRequest, SwapchainGrant, SwapchainRequest,
};
use openvrx_ipc::shared::{NamedEvent, SessionBlock, SessionState, SharedBlock};
use openvrx_ipc::status::SessionSummary;

use super::limits::{limits_by_any_key, renew_limits, shared_limits};
use super::{closing, refuse, Answer, ApiError, Inner, SessionManager};
use crate::lock;
use crate::process::{ClientProcess, RunningProcess};

/// Swapchains a program may have at once.  Far more than any needs, but it
/// ends a program that leaks them before the PC is out of video memory.
const MAX_SWAPCHAINS: usize = 512;
/// Longest key of an application with its end, as in SteamVR.
const MAX_APP_KEY: usize = 128;
/// Processes whose given keys are remembered.
const MAX_IDENTIFIED: usize = 256;

pub(super) struct Session {
    pub(super) connection: u64,
    /// One of OpenVRX's own programs.
    pub(super) trusted: bool,
    pub(super) request: SessionRequest,
    pub(super) pid: u32,
    process: Arc<ClientProcess>,
    /// The same process to watch and to end; `None` when the system doesn't
    /// let this one look at it.
    pub(super) running: Option<Arc<RunningProcess>>,
    pub(super) block: Arc<SharedBlock<SessionBlock>>,
    /// Named events last as long as somebody has them open, and a program
    /// that draws nothing has no compositor that would.
    _events: [Arc<NamedEvent>; 2],
    /// It was asked to quit, or can't go on.
    pub(super) stopping: bool,
    /// Width and height of the images, by the swapchain's number.
    pub(super) swapchains: BTreeMap<u32, [u32; 2]>,
    /// What was typed on its keyboard last.
    pub(super) keyboard_text: String,
    /// Where it wants its keyboard, if it said so.
    pub(super) keyboard_place: Option<[[f32; 4]; 3]>,
}

/// Ask a program to quit.
pub(super) fn stop(session: &mut Session) {
    session.stopping = true;
    session.block.quit.store(1, Ordering::Release);
    session.block.state.store(SessionState::Stopping as u32, Ordering::Release);
}

/// Take back that a program is asked to quit.  Its state follows with the
/// next [`SessionManager::update_states`].
pub(super) fn go_on(session: &mut Session) {
    session.stopping = false;
    session.block.quit.store(0, Ordering::Release);
}

/// Which program draws the world, and how far it is.
pub(super) fn scene_application(inner: &Inner) -> SceneApplication {
    let describe = |session: &Session, state| SceneApplication { state, key: session.request.app_key.clone(), pid: session.pid };
    if let Some(session) = inner.scene.and_then(|id| inner.sessions.get(&id)) {
        let running = session.block.running.load(Ordering::Acquire) != 0;
        return describe(session, if running { SceneState::Running } else { SceneState::Starting });
    }
    let quitting = inner.sessions.values().rev().find(|s| s.request.kind == AppKind::Scene);
    quitting.map(|session| describe(session, SceneState::Quitting)).unwrap_or_default()
}

/// A number another program can't predict.
fn unguessable() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    // Seeded by the operating system for every process, and different for
    // every one that is made.
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

impl SessionManager {
    pub(super) fn session_of(&self, client: &ClientIdentity) -> Result<u32, ApiError> {
        let inner = lock(&self.inner);
        inner.by_connection.get(&client.connection).copied().ok_or_else(|| refuse(AppErrorCode::NoSession, "the program has no session"))
    }

    pub(super) fn open_session(&self, client: &ClientIdentity, mut request: SessionRequest) -> Answer {
        if self.session_of(client).is_ok() {
            return Err(refuse(AppErrorCode::AlreadyExists, "the program has a session already"));
        }
        let draws = matches!(request.kind, AppKind::Scene | AppKind::Overlay);
        let compositor = if draws { Some(self.drawing_compositor()?) } else { None };
        let pid = client.pid.unwrap_or_else(std::process::id);
        let (id, limits) = {
            let mut inner = lock(&self.inner);
            if let Some(key) = inner.identified.get(&pid) {
                request.app_key = key.clone();
            }
            inner.last_session += 1;
            (inner.last_session, limits_by_any_key(&*self.host, &inner.config, &request.app_key))
        };
        let internal = |what: &'static str| move |e: io::Error| refuse(AppErrorCode::Internal, format!("cannot create {what}: {e}"));
        // Names nobody else comes up with: the block is how the runtime and
        // the program trust each other with frames.
        let name = |what: &str| format!("Local\\OpenVRX.{what}.{}.{id}.{:016x}", std::process::id(), unguessable());
        let block = Arc::new(SharedBlock::<SessionBlock>::create(&name("Session")).map_err(internal("the session's shared memory"))?);
        let frame_event = Arc::new(NamedEvent::create(&name("Frame")).map_err(internal("the session's frame event"))?);
        let image_event = Arc::new(NamedEvent::create(&name("Image")).map_err(internal("the session's image event"))?);
        block.session.store(id, Ordering::Relaxed);
        block.limits.store(shared_limits(&limits, 1));
        block.publish();

        let process = Arc::new(ClientProcess::open(pid));
        // While its connection waits for the answer, nobody else can have the
        // number.
        let running = RunningProcess::open(pid).map(Arc::new);
        let fence = match &compositor {
            Some(compositor) => {
                let setup = SessionSetup {
                    id,
                    kind: request.kind,
                    name: request.name.clone(),
                    pid,
                    block: Arc::clone(&block),
                    frame_event: Arc::clone(&frame_event),
                    image_event: Arc::clone(&image_event),
                    limits,
                };
                match compositor.open_session(setup)? {
                    NO_HANDLE => None,
                    fence => Some(process.pass(fence).inspect_err(|_| compositor.close_session(id)).map_err(internal("a fence for the program"))?),
                }
            }
            None => None,
        };
        tracing::info!(session = id, app = request.name, key = request.app_key, api = ?request.api, kind = ?request.kind, pid, "a program opened a session");
        let grant = SessionGrant {
            session: id,
            block: block.name().to_owned(),
            frame_event: frame_event.name().to_owned(),
            image_event: image_event.name().to_owned(),
            limits,
            fence,
        };
        let app_key = request.app_key.clone();
        // OpenVRX's own programs, such as its dashboard, are no applications.
        let application = client.kind == ClientKind::Application;
        let age = running.as_ref().and_then(|process| process.age());
        self.launch_opened(id, &request, pid, age);
        let scene_changed = {
            let mut inner = lock(&self.inner);
            let mut session = Session {
                connection: client.connection,
                trusted: client.kind != ClientKind::Application,
                request,
                pid,
                process,
                running,
                block,
                _events: [frame_event, image_event],
                stopping: false,
                swapchains: BTreeMap::new(),
                keyboard_text: String::new(),
                keyboard_place: None,
            };
            // Another game may be on its way.
            closing::keep_out(&mut inner, id, &mut session);
            inner.by_connection.insert(session.connection, id);
            inner.sessions.insert(id, session);
            self.choose_scene(&mut inner)
        };
        if let (Some(scene), Some(compositor)) = (scene_changed, compositor) {
            compositor.show_scene(scene);
        }
        self.displace_others(id);
        self.announce_process(events::PROCESS_CONNECTED, pid, 0);
        if application {
            self.runtime.events().publish(RuntimeEvent::ApplicationLaunched { app_key, pid: Some(pid) });
        }
        self.update_states();
        Ok(AppResponse::Session(grant))
    }

    /// A program closed its connection.
    pub fn client_gone(&self, connection: u64) {
        self.close_session(connection);
        let last_mirror = {
            let mut inner = lock(&self.inner);
            inner.mirrors.remove(&connection) && inner.mirrors.is_empty()
        };
        if let (true, Some(compositor)) = (last_mirror, self.compositor()) {
            compositor.close_mirrors();
        }
    }

    /// End the session of a connection, if it has one.
    pub(super) fn close_session(&self, connection: u64) {
        self.give_back_inputs_of(connection);
        let (id, session, overlays, scene_changed) = {
            let mut inner = lock(&self.inner);
            let Some(id) = inner.by_connection.remove(&connection) else { return };
            let Some(session) = inner.sessions.remove(&id) else { return };
            tracing::info!(session = id, app = session.request.name, "a session ended");
            lock(&self.launches).closed(id, std::time::Instant::now());
            if inner.keyboard.as_ref().is_some_and(|k| k.session == id) {
                self.end_keyboard(&mut inner, false);
            }
            self.forget_notices_of(&mut inner, id);
            let overlays = self.remove_overlays(&mut inner, |_, o| o.session == id);
            if !inner.sessions.values().any(|s| s.pid == session.pid) {
                inner.identified.remove(&session.pid);
            }
            let scene_changed = self.choose_scene(&mut inner);
            (id, session, overlays, scene_changed)
        };
        self.forget_overlays(&overlays);
        if let Some(compositor) = self.compositor() {
            if let Some(scene) = scene_changed {
                compositor.show_scene(scene);
            }
            compositor.close_session(id);
        }
        self.announce_process(events::PROCESS_DISCONNECTED, session.pid, 0);
        if !session.trusted {
            self.runtime.events().publish(RuntimeEvent::ApplicationExited { app_key: session.request.app_key });
        }
        self.update_states();
    }

    /// Pick the program that draws the world, and return it if it is another
    /// one than before.
    pub(super) fn choose_scene(&self, inner: &mut Inner) -> Option<Option<u32>> {
        let newest = inner.sessions.iter().rev().find(|(_, s)| s.request.kind == AppKind::Scene && !s.stopping).map(|(id, _)| *id);
        if newest == inner.scene {
            return None;
        }
        let pid = |id: Option<u32>| id.and_then(|id| inner.sessions.get(&id)).map_or(0, |s| s.pid);
        self.announce_process(events::SCENE_APPLICATION_CHANGED, pid(newest), pid(inner.scene));
        inner.scene = newest;
        Some(newest)
    }

    /// The programs that have a session, OpenVRX's own among them.
    pub fn sessions(&self) -> Vec<SessionSummary> {
        self.summaries(|_| true)
    }

    /// The applications that have a session, as the user is shown them:
    /// OpenVRX's own programs, such as its dashboard, are left out.
    pub fn application_sessions(&self) -> Vec<SessionSummary> {
        self.summaries(|session| !session.trusted)
    }

    /// What the program on a connection says it is, and its key; `None` while
    /// it has no session.
    pub fn program_on(&self, connection: u64) -> Option<(AppKind, String)> {
        let inner = lock(&self.inner);
        let session = inner.sessions.get(inner.by_connection.get(&connection)?)?;
        Some((session.request.kind, session.request.app_key.clone()))
    }

    fn summaries(&self, shown: impl Fn(&Session) -> bool) -> Vec<SessionSummary> {
        let mut summaries: Vec<SessionSummary> = lock(&self.inner)
            .sessions
            .iter()
            .filter(|(_, session)| shown(session))
            .map(|(id, session)| SessionSummary {
                session: *id,
                api: session.request.api,
                kind: session.request.kind,
                name: session.request.name.clone(),
                app_key: session.request.app_key.clone(),
                pid: session.pid,
                state: SessionState::from_raw(session.block.state.load(Ordering::Acquire)),
                fps: 0.0,
                render_size: [0; 2],
            })
            .collect();
        if let Some(compositor) = self.compositor() {
            for summary in &mut summaries {
                let activity = compositor.activity(summary.session);
                (summary.fps, summary.render_size) = (activity.fps, activity.render_size);
            }
        }
        summaries
    }

    /// Ask a program to quit.
    pub fn quit_session(&self, session: u32) -> Result<(), String> {
        let mut inner = lock(&self.inner);
        closing::note_asked(&mut inner, session);
        let record = inner.sessions.get_mut(&session).ok_or_else(|| format!("there is no session {session}"))?;
        tracing::info!(session, app = record.request.name, "asking a program to quit");
        stop(record);
        Ok(())
    }

    /// The runtime ends: ask every program to quit.  Returns how many there
    /// are.
    pub fn quit_all(&self) -> usize {
        let mut inner = lock(&self.inner);
        closing::leave_all_alone(&mut inner);
        inner.sessions.values_mut().for_each(stop);
        inner.sessions.len()
    }

    /// Say which application a process is.  It may not have a session yet.
    pub(super) fn identify(&self, pid: u32, key: &str) -> Answer {
        if key.is_empty() || key.len() >= MAX_APP_KEY {
            return Err(refuse(AppErrorCode::Invalid, "an application needs a key, which may not be longer than 127 bytes"));
        }
        let changed = {
            let mut guard = lock(&self.inner);
            let inner = &mut *guard;
            if inner.identified.len() >= MAX_IDENTIFIED {
                let sessions = &inner.sessions;
                inner.identified.retain(|pid, _| sessions.values().any(|s| s.pid == *pid));
            }
            inner.identified.insert(pid, key.to_owned());
            for session in inner.sessions.values_mut().filter(|s| s.pid == pid && s.request.app_key != key) {
                tracing::info!(app = session.request.app_key, key, "a program has another key now");
                session.request.app_key = key.to_owned();
            }
            renew_limits(&*self.host, inner)
        };
        self.apply_limits(changed);
        Ok(AppResponse::Done)
    }

    pub(super) fn create_swapchain(&self, client: &ClientIdentity, request: SwapchainRequest) -> Answer {
        let id = self.session_of(client)?;
        let compositor = self.drawing_compositor()?;
        let (number, process) = {
            let mut inner = lock(&self.inner);
            inner.last_swapchain += 1;
            let number = inner.last_swapchain;
            let session = inner.sessions.get_mut(&id).ok_or_else(|| refuse(AppErrorCode::NoSession, "the session is closed"))?;
            if session.swapchains.len() >= MAX_SWAPCHAINS {
                return Err(refuse(AppErrorCode::Invalid, format!("the program already has {MAX_SWAPCHAINS} swapchains")));
            }
            (number, Arc::clone(&session.process))
        };
        let images = compositor.create_swapchain(id, number, &request)?;
        if let Some(session) = lock(&self.inner).sessions.get_mut(&id) {
            session.swapchains.insert(number, [request.width, request.height]);
        }
        let handles = images.handles.iter().map(|h| process.pass(*h)).collect::<io::Result<_>>();
        let handles = handles.map_err(|error| {
            if let Some(session) = lock(&self.inner).sessions.get_mut(&id) {
                session.swapchains.remove(&number);
            }
            compositor.destroy_swapchain(id, number);
            refuse(AppErrorCode::Internal, format!("cannot give the program its textures: {error}"))
        })?;
        Ok(AppResponse::Swapchain(SwapchainGrant {
            swapchain: number,
            images: handles,
            texture_format: images.texture_format,
        }))
    }

    pub(super) fn destroy_swapchain(&self, client: &ClientIdentity, swapchain: u32) -> Answer {
        let id = self.session_of(client)?;
        let known = lock(&self.inner).sessions.get_mut(&id).is_some_and(|s| s.swapchains.remove(&swapchain).is_some());
        if !known {
            return Err(no_swapchain(swapchain));
        }
        self.drawing_compositor()?.destroy_swapchain(id, swapchain);
        Ok(AppResponse::Done)
    }
}

pub(super) fn no_swapchain(swapchain: u32) -> ApiError {
    refuse(AppErrorCode::NotFound, format!("there is no swapchain {swapchain}"))
}
