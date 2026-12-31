//! The program that loaded the library, for as long as it uses VR.
//!
//! `Init` makes a [`Program`] and `Cleanup` takes it away again; most
//! programs do both once, some several times.  Calls find it through
//! [`current`].  Whatever an interface has to remember is in its `State`,
//! which is made and dropped with the program.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_client::views::ViewSetup;
use openvrx_client::{AppIdentity, ClientError, Session};
use openvrx_core::display::{Eye, Fov};
use openvrx_ipc::session::{AppApi, AppErrorCode, AppKind, AppRequest, AppResponse, DisplayDetail, SceneApplication};
use openvrx_ipc::shared::{SharedLimits, RUNTIME_HEADSET_WORN};

use crate::abi::{calls_in_progress, error_codes};
use crate::events::Events;
use crate::interfaces::States;
use crate::textures::Textures;
use crate::types::{TrackedPose, DEVICE_COUNT};

error_codes! {
    /// Why VR can't be used (`EVRInitError`).
    pub struct InitError, failed = NOT_INITIALIZED {
        /// It can.
        NONE = 0,
        /// There is no interface of this name and version.
        INTERFACE_NOT_FOUND = 105,
        /// No headset is connected.
        HMD_NOT_FOUND = 108,
        /// `Init` hasn't been called.
        NOT_INITIALIZED = 109,
        /// The runtime isn't running, and this program doesn't start it.
        NO_SERVER_FOR_BACKGROUND_APP = 121,
        /// Something broke; the log says what.
        INTERNAL = 124,
        /// Programs can't say that this is what they are.
        INVALID_APPLICATION_TYPE = 130,
        /// Nothing starts OpenVRX when a controller is switched on.
        WATCHDOG_DISABLED = 132,
        /// `Init` was called twice.
        ALREADY_RUNNING = 143,
        /// The library and the runtime are different versions.
        MISMATCHED_RUNTIMES = 148,
        /// The runtime can't be reached or started.
        CONNECT_FAILED = 301,
        /// The runtime has no compositor.
        COMPOSITOR_CONNECT_FAILED = 306,
    }
}

impl From<&ClientError> for InitError {
    fn from(error: &ClientError) -> Self {
        match error {
            ClientError::NotRunning => Self::NO_SERVER_FOR_BACKGROUND_APP,
            ClientError::StartFailed(_) | ClientError::Disconnected(_) | ClientError::Timeout => Self::CONNECT_FAILED,
            ClientError::Incompatible(_) => Self::MISMATCHED_RUNTIMES,
            ClientError::Refused { code: AppErrorCode::NoHeadset, .. } => Self::HMD_NOT_FOUND,
            ClientError::Refused { code: AppErrorCode::NoCompositor, .. } => Self::COMPOSITOR_CONNECT_FAILED,
            ClientError::Refused { .. } | ClientError::Graphics(_) => Self::INTERNAL,
        }
    }
}

/// What a program says it is (`EVRApplicationType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApplicationType {
    /// Something else.
    Other,
    /// It draws the world.
    Scene,
    /// It draws things in other programs' worlds.
    Overlay,
    /// It looks on, and only when VR is running anyway.
    Background,
    /// It sets things up.
    Utility,
}

impl ApplicationType {
    /// From the number a program passes.  The higher ones are for parts of
    /// SteamVR and for Steam.
    pub fn from_raw(raw: i32) -> Result<Self, InitError> {
        match raw {
            0 => Ok(Self::Other),
            1 => Ok(Self::Scene),
            2 => Ok(Self::Overlay),
            3 => Ok(Self::Background),
            4 => Ok(Self::Utility),
            6 => Err(InitError::WATCHDOG_DISABLED),
            _ => Err(InitError::INVALID_APPLICATION_TYPE),
        }
    }

    /// What that is to the runtime.
    pub fn kind(self) -> AppKind {
        match self {
            Self::Scene => AppKind::Scene,
            Self::Overlay => AppKind::Overlay,
            Self::Background => AppKind::Background,
            Self::Other | Self::Utility => AppKind::Utility,
        }
    }

    /// It can't do anything without a headset.
    fn needs_headset(self) -> bool {
        matches!(self, Self::Scene | Self::Overlay)
    }
}

/// How long the headset may take to appear once the runtime runs.
const HEADSET_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the compositor may take to start once there is a headset.
const COMPOSITOR_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `Cleanup` waits for calls on other threads.
const END_TIMEOUT: Duration = Duration::from_secs(3);
/// How long an answer about the scene application counts.  Programs ask with
/// every frame.
const SCENE_IS_KNOWN_FOR: Duration = Duration::from_millis(50);

/// Something the runtime told.  It is asked again after anything happened
/// there, and when the answer is too old.
#[derive(Debug)]
pub struct Known<T>(Mutex<Option<Answer<T>>>);

#[derive(Debug)]
struct Answer<T> {
    value: T,
    asked: Instant,
    /// Number of the newest event when it was asked.
    event: u64,
}

impl<T> Default for Known<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Known<T> {
    /// What is known, or what `ask` finds out.
    pub fn get(&self, link: &RuntimeLink, longest: Duration, ask: impl FnOnce() -> Option<T>) -> Option<T> {
        let mut known = lock(&self.0);
        // Before asking: what happens meanwhile may be missing in the answer.
        let event = link.newest_event();
        if let Some(answer) = known.as_ref().filter(|answer| answer.event == event && answer.asked.elapsed() < longest) {
            return Some(answer.value.clone());
        }
        let value = ask();
        *known = value.clone().map(|value| Answer { value, asked: Instant::now(), event });
        value
    }

    /// Ask again the next time: the program itself has changed something.
    pub fn forget(&self) {
        lock(&self.0).take();
    }
}

static CURRENT: RwLock<Option<Arc<Program>>> = RwLock::new(None);

/// Lock, whatever happened to a thread that held the lock before: no value
/// here is ever half changed.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The program, between `Init` and `Cleanup`.
pub fn current() -> Option<Arc<Program>> {
    CURRENT.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Begin to use VR: what `IVRClientCore::Init` does.
pub fn init(application_type: i32, startup: &str) -> InitError {
    // Two copies of openvr_api.dll in one process don't know of each other.
    static STARTING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = lock(&STARTING);
    if current().is_some() {
        tracing::warn!("the program starts VR although it has done so already");
        return InitError::ALREADY_RUNNING;
    }
    let application_type = match ApplicationType::from_raw(application_type) {
        Ok(application_type) => application_type,
        Err(code) => return code,
    };
    // Some programs try this every few seconds, so it has to be quick and to
    // leave nothing behind.
    if application_type == ApplicationType::Background && !RuntimeLink::is_running() {
        return InitError::NO_SERVER_FOR_BACKGROUND_APP;
    }
    crate::stay_loaded();
    let identity = AppIdentity::current();
    openvrx_client::log::init(&identity);
    tracing::info!(?application_type, "the program starts VR");
    match Program::start(application_type, identity, startup) {
        Ok(program) => {
            *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(program));
            InitError::NONE
        }
        Err(error) => {
            let code = crate::start::refusal(application_type, &error);
            tracing::error!(code = code.0, "VR can't be used: {error}");
            code
        }
    }
}

/// Stop using VR: what `IVRClientCore::Cleanup` does.
pub fn cleanup() {
    let Some(program) = CURRENT.write().unwrap_or_else(PoisonError::into_inner).take() else { return };
    tracing::info!("the program leaves VR");
    // Graphics threads may be waiting for the next frame at this moment.
    program.ending.store(true, Ordering::Release);
    let deadline = Instant::now() + END_TIMEOUT;
    while calls_in_progress() > 0 {
        if Instant::now() >= deadline {
            tracing::warn!(calls = calls_in_progress(), "the program left VR in the middle of calls that don't end");
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // Calls that are still running have references of their own.
    drop(program);
}

/// A program that uses VR.
pub struct Program {
    /// What the interfaces remember.  First, because some of it needs the
    /// session to go away properly.
    pub states: States,
    /// Its graphics devices.
    pub textures: Textures,
    /// What happened and wasn't read yet.
    pub events: Events,
    application_type: ApplicationType,
    session: Mutex<Option<Arc<Session>>>,
    last_display: Mutex<Option<Arc<DisplayDetail>>>,
    /// The view of each eye it was told last.
    told: Mutex<[Option<Fov>; 2]>,
    scene: Known<SceneApplication>,
    ending: AtomicBool,
    link: Arc<RuntimeLink>,
}

impl Program {
    fn start(application_type: ApplicationType, identity: AppIdentity, startup: &str) -> Result<Self, ClientError> {
        let start_runtime = crate::start::may_start(application_type);
        let link = RuntimeLink::connect(&ConnectOptions::application(identity, start_runtime))?;
        if application_type.needs_headset() && link.wait_for_display(HEADSET_TIMEOUT).is_none() {
            return Err(ClientError::Refused { code: AppErrorCode::NoHeadset, message: "no headset is connected".into() });
        }
        let session = match open_session(&link, application_type.kind()) {
            Ok(session) => Some(session),
            Err(error) if application_type.needs_headset() => return Err(error),
            Err(error) => {
                // It can read devices all the same.
                tracing::warn!("no session: {error}");
                None
            }
        };
        let program = Self {
            states: States::default(),
            textures: Textures::default(),
            events: Events::new(&link),
            application_type,
            session: Mutex::new(session),
            last_display: Mutex::default(),
            told: Mutex::default(),
            scene: Known::default(),
            ending: AtomicBool::new(false),
            link,
        };
        crate::interfaces::input::started(&program, startup);
        Ok(program)
    }

    /// What it says it is.
    pub fn application_type(&self) -> ApplicationType {
        self.application_type
    }

    /// The connection to the runtime.
    pub fn link(&self) -> &Arc<RuntimeLink> {
        &self.link
    }

    /// `Cleanup` was called: whoever waits has to stop.
    pub fn is_ending(&self) -> bool {
        self.ending.load(Ordering::Acquire)
    }

    /// Its session.
    pub fn session(&self) -> Option<Arc<Session>> {
        lock(&self.session).clone()
    }

    /// Its session, for drawing overlays.  Programs of every type may do
    /// that, but the runtime wants to know: the session becomes another one
    /// when the one it had can't.
    pub fn drawing_session(&self) -> Result<Arc<Session>, ClientError> {
        let mut session = lock(&self.session);
        if let Some(session) = session.as_ref().filter(|s| matches!(s.kind(), AppKind::Scene | AppKind::Overlay)) {
            return Ok(Arc::clone(session));
        }
        // A program can have one at a time, and nothing depends on one that
        // doesn't draw.
        *session = None;
        match open_session(&self.link, AppKind::Overlay) {
            Ok(opened) => {
                *session = Some(Arc::clone(&opened));
                Ok(opened)
            }
            Err(error) => {
                *session = open_session(&self.link, self.application_type.kind()).ok();
                Err(error)
            }
        }
    }

    /// The headset's display.  When the headset is unplugged, the one it had:
    /// programs don't expect that there is nothing to draw for any more.
    pub fn display(&self) -> Option<Arc<DisplayDetail>> {
        let mut last = lock(&self.last_display);
        if let Some(display) = self.link.display() {
            *last = Some(display);
        }
        last.clone()
    }

    /// The limits the user has set for it.
    pub fn limits(&self) -> SharedLimits {
        match self.session() {
            Some(session) => session.limits(),
            None => SharedLimits { render_scale: 1.0, world_scale: 1.0, field_of_view: 1.0, ..Default::default() },
        }
    }

    /// What it has to draw.  `None` without a headset.
    pub fn views(&self) -> Option<ViewSetup> {
        self.display().map(|display| ViewSetup::new(&display.geometry, &self.limits()))
    }

    /// The view of an eye, to be told to the program.
    pub fn tell_view(&self, eye: Eye) -> Option<Fov> {
        let fov = self.views()?.fov[eye.index()];
        lock(&self.told)[eye.index()] = Some(fov);
        Some(fov)
    }

    /// What it draws.  Some programs ask for the views only once, so after
    /// the user has changed the limit they still draw the old ones.
    pub fn drawn_views(&self) -> Option<ViewSetup> {
        let mut views = self.views()?;
        for (fov, told) in views.fov.iter_mut().zip(*lock(&self.told)) {
            *fov = told.unwrap_or(*fov);
        }
        Some(views)
    }

    /// The program that draws the world, as of a moment ago.
    pub fn scene_application(&self) -> SceneApplication {
        let ask = || match self.link.app(AppRequest::GetSceneApplication) {
            Ok(AppResponse::SceneApplication(scene)) => Some(scene),
            other => {
                tracing::debug!(?other, "the runtime doesn't say what is running");
                None
            }
        };
        self.scene.get(&self.link, SCENE_IS_KNOWN_FOR, ask).unwrap_or_default()
    }

    /// The room, as the program is to see it.
    pub fn tracking(&self) -> TrackingSpace {
        TrackingSpace::new(&self.link.block().room.load(), self.limits().world_scale)
    }

    /// Where a device is, or will be, at `time_ns` of the shared clock.
    pub fn pose(&self, device: u32, space: Space, time_ns: u64) -> TrackedPose {
        self.poses(space, time_ns, device..device.saturating_add(1)).next().unwrap_or(TrackedPose::NONE)
    }

    /// The same for several devices.
    pub fn poses(&self, space: Space, time_ns: u64, devices: std::ops::Range<u32>) -> impl Iterator<Item = TrackedPose> + '_ {
        let tracking = self.tracking();
        devices.map(move |device| {
            if device < DEVICE_COUNT && self.class(device) != 0 {
                TrackedPose::new(&self.link.device_pose(device), time_ns, &tracking, space)
            } else {
                TrackedPose::NONE
            }
        })
    }

    /// `ETrackedDeviceClass` of a device; 0 when there is none.
    pub fn class(&self, device: u32) -> i32 {
        self.link.block().devices.get(device as usize).map_or(0, |d| d.class.load(Ordering::Acquire) as i32)
    }

    /// Somebody wears the headset.
    pub fn is_headset_worn(&self) -> bool {
        self.has_flag(RUNTIME_HEADSET_WORN)
    }

    /// Whether a `RUNTIME_*` flag is set.
    pub fn has_flag(&self, flag: u32) -> bool {
        self.link.block().flags.load(Ordering::Acquire) & flag != 0
    }
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program").field("application_type", &self.application_type).field("link", &self.link).finish_non_exhaustive()
    }
}

/// Open the program's session.  The compositor starts when a headset
/// appears, so right after that it may take a moment.
fn open_session(link: &Arc<RuntimeLink>, kind: AppKind) -> Result<Arc<Session>, ClientError> {
    let deadline = Instant::now() + COMPOSITOR_TIMEOUT;
    loop {
        match link.open_session(AppApi::OpenVr, kind, None) {
            Err(error) if error.code() == Some(AppErrorCode::NoCompositor) && Instant::now() < deadline && link.display().is_some() => {
                std::thread::sleep(Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_can_not_be_parts_of_steam() {
        assert_eq!(ApplicationType::from_raw(1), Ok(ApplicationType::Scene));
        assert_eq!(ApplicationType::from_raw(6), Err(InitError::WATCHDOG_DISABLED));
        for raw in [-1, 5, 7, 8, 13, 14, i32::MAX] {
            assert_eq!(ApplicationType::from_raw(raw), Err(InitError::INVALID_APPLICATION_TYPE), "{raw}");
        }
    }
}
