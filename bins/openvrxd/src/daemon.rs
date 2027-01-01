//! The parts of the runtime, and how they get to know of each other's
//! changes.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use openvrx_config::RuntimeConfig;
use openvrx_core::events::{NotificationLevel, RuntimeEvent};
use openvrx_core::logging;
use openvrx_core::runtime::Runtime;
use openvrx_sessions::{lock, SessionManager};
use tokio::sync::Notify;

use crate::apps::Apps;
use crate::compositor;
use crate::dashboard::{DashboardProcess, Program};
use crate::devices::Devices;
use crate::host::DaemonHost;
use crate::housekeeping::Housekeeping;
use crate::options::Options;
use crate::room::{self, RoomKeeper};
use crate::settings::Settings;
use crate::simulation::Simulation;
use crate::timing::LoopTiming;

/// How long programs may take to leave when the runtime ends.
const FAREWELL: Duration = Duration::from_secs(3);

/// The runtime.
pub struct Daemon {
    pub(crate) started: Instant,
    pub(crate) runtime: Arc<Runtime>,
    pub(crate) sessions: Arc<SessionManager>,
    pub(crate) room: Arc<RoomKeeper>,
    pub(crate) settings: Settings,
    pub(crate) timing: Arc<LoopTiming>,
    /// Real hardware and its drivers.
    pub(crate) devices: Devices,
    /// Made-up hardware, when that was asked for.
    pub(crate) simulation: Option<Simulation>,
    /// Pairing with the `lighthouse` driver's dongles.
    pub(crate) pairing: crate::pairing::Pairing,
    /// Held while the settings of the headset tracker are changed, or all
    /// others around them.
    pub(crate) headset_tracker: Mutex<()>,
    /// VR applications on this PC.
    pub(crate) apps: Apps,
    /// Itself, for work that goes on in the background.
    pub(crate) me: Weak<Self>,
    draws: bool,
    dashboard: Mutex<Option<DashboardProcess>>,
    /// What the user should know, by topic.
    problems: Mutex<Vec<(Cow<'static, str>, String)>>,
    stop: Notify,
    ending: AtomicBool,
}

impl Daemon {
    /// Put the parts together.  Nothing runs yet.
    pub fn new(options: &Options) -> Result<Arc<Self>, String> {
        logging::ensure_runtime_dirs().map_err(|e| format!("cannot create {}: {e}", logging::runtime_dir().display()))?;
        let settings = Settings::load(&options.config_path);
        let config = settings.current();
        let runtime = Arc::new(Runtime::new());
        let room = RoomKeeper::load(Arc::clone(&runtime), room::default_path());
        let devices = Devices::new(options.simulation.is_none(), &config).map_err(|e| format!("cannot look for drivers: {e}"))?;
        let host = Arc::new(DaemonHost { room: Arc::clone(&room), daemon: OnceLock::new() });
        let sessions = SessionManager::new(Arc::clone(&runtime), Arc::clone(&host) as _, RuntimeConfig::clone(&config), &room.current())
            .map_err(|e| format!("cannot set up the memory shared with programs: {e}"))?;
        room.connect(&sessions);
        let started = Instant::now();
        let pairing = crate::pairing::Pairing::new(devices.host.mailboxes());
        let daemon = Arc::new_cyclic(|me| Self {
            me: Weak::clone(me),
            started,
            runtime,
            sessions,
            room,
            timing: Arc::new(LoopTiming::new(started)),
            simulation: options.simulation.map(|profile| Simulation::new(profile, &config.tracking)),
            devices,
            pairing,
            headset_tracker: Mutex::default(),
            apps: Apps::new(),
            draws: !options.no_compositor,
            dashboard: Mutex::new(None),
            problems: Mutex::default(),
            stop: Notify::new(),
            ending: AtomicBool::new(false),
            settings,
        });
        host.daemon.get_or_init(|| Arc::downgrade(&daemon));
        daemon.set_problem("settings", daemon.settings.problem().map(str::to_owned));
        daemon.set_problem("room", daemon.room.problem());
        Ok(daemon)
    }

    /// Start the thread for everything regular.
    pub fn start_housekeeping(self: &Arc<Self>) -> Result<Housekeeping, String> {
        let daemon = Arc::clone(self);
        Housekeeping::start(Arc::clone(&self.runtime), Arc::clone(&self.sessions), self.room.watch(), Arc::clone(&self.timing), move || daemon.stop())
            .map_err(|e| format!("cannot start the housekeeping thread: {e}"))
    }

    /// Start what draws.  Without it everything else works.
    pub fn start_compositor(&self) {
        if !self.draws {
            return;
        }
        match compositor::start(&self.sessions) {
            Ok(remark) => self.set_problem("compositor", remark),
            Err(problem) => self.set_problem("compositor", Some(problem)),
        }
    }

    /// Start the devices.  Programs may connect before this is done; they
    /// see that the runtime is still starting.
    pub fn start_devices(self: &Arc<Self>) {
        if let Some(simulation) = &self.simulation {
            simulation.add_to(&self.runtime);
        }
        if let Err(error) = self.runtime.start() {
            self.set_problem("devices", Some(format!("The devices can't be started: {error}")));
        }
        self.set_problem("hardware", self.devices.start(self));
        self.sessions.set_starting(false);
        tracing::info!(providers = self.runtime.provider_count(), devices = self.runtime.registry().len(), "devices started");
    }

    /// Keep the dashboard running.
    pub fn start_dashboard(self: &Arc<Self>, program: Program) {
        if self.is_ending() {
            return;
        }
        let daemon = Arc::downgrade(self);
        let failed = move |problem: String| {
            if let Some(daemon) = daemon.upgrade() {
                daemon.set_problem("dashboard", Some(problem));
            }
        };
        match DashboardProcess::start(program, failed) {
            Ok(process) => *lock(&self.dashboard) = Some(process),
            Err(error) => self.set_problem("dashboard", Some(format!("The dashboard can't be started: {error}"))),
        }
    }

    /// Use new settings.
    pub fn apply_settings(&self, new: RuntimeConfig) -> Result<(), String> {
        self.settings.replace(new, |old, new| {
            if old.tracking != new.tracking {
                if let Some(simulation) = &self.simulation {
                    simulation.set_tracking(&new.tracking);
                }
            }
            self.devices.apply_settings(old, new);
            self.sessions.set_config(new);
        })?;
        // The file is whole again.
        self.set_problem("settings", None);
        self.runtime.events().publish(RuntimeEvent::SettingsChanged);
        Ok(())
    }

    /// Make the headset's position the seated origin.
    pub fn reset_seated_origin(&self) -> Result<(), String> {
        self.sessions.reset_seated_origin().map_err(|e| e.to_string())
    }

    /// Save what programs changed about the room.
    pub fn save_room(&self) {
        self.room.save_changes();
        self.set_problem("room", self.room.problem());
    }

    /// Note what the user should know about `topic`, or that it's all right
    /// again.
    pub fn set_problem(&self, topic: impl Into<Cow<'static, str>>, problem: Option<String>) {
        if let Some(text) = self.note_problem(topic, problem) {
            self.runtime.events().publish(RuntimeEvent::Notification { level: NotificationLevel::Warning, text });
        }
    }

    /// The same without a message that pops up.  Returns the problem if it is
    /// a new one.
    pub fn note_problem(&self, topic: impl Into<Cow<'static, str>>, problem: Option<String>) -> Option<String> {
        let topic = topic.into();
        let news = {
            let mut problems = lock(&self.problems);
            let old = problems.iter().position(|(t, _)| *t == topic).map(|at| problems.remove(at).1);
            if let Some(problem) = &problem {
                problems.push((topic.clone(), problem.clone()));
            }
            problem.filter(|p| Some(p) != old.as_ref())
        };
        if let Some(text) = &news {
            tracing::warn!(%topic, "{text}");
        }
        news
    }

    /// Everything the user should know at the moment.
    pub fn problems(&self) -> Vec<String> {
        let no_card = lock(&self.problems).iter().any(|(_, text)| text.starts_with(compositor::NO_CARD));
        if no_card && compositor::draws_on_a_card(&self.sessions) {
            self.set_problem("compositor", None);
        }
        lock(&self.problems).iter().map(|(_, text)| text.clone()).collect()
    }

    /// End the runtime.
    pub fn stop(&self) {
        // The permit stays if nobody is waiting yet.
        self.stop.notify_one();
    }

    /// Wait until somebody wants the runtime to end.
    pub async fn stopped(&self) {
        self.stop.notified().await;
    }

    /// It is about to end.
    pub fn is_ending(&self) -> bool {
        self.ending.load(Ordering::Acquire)
    }

    /// Ask the programs to leave, and wait a while for them.  Requests are
    /// still answered.
    pub async fn say_goodbye(&self) {
        self.ending.store(true, Ordering::Release);
        // It leaves too, and must not be started again meanwhile.
        if let Some(dashboard) = &*lock(&self.dashboard) {
            dashboard.let_go();
        }
        // Takes some seconds, which the programs may need as well.
        self.devices.begin_rest(self.settings.current().power.base_stations);
        self.runtime.events().publish(RuntimeEvent::ShuttingDown);
        let programs = self.sessions.quit_all();
        if programs == 0 {
            return;
        }
        tracing::info!(programs, "waiting for programs to leave");
        let deadline = Instant::now() + FAREWELL;
        while Instant::now() < deadline {
            if self.sessions.sessions().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        for session in self.sessions.sessions() {
            tracing::warn!(app = session.name, pid = session.pid, "it is still running");
        }
    }

    /// Stop everything, in an order in which nothing is missed by others.
    pub fn end(&self) {
        drop(lock(&self.dashboard).take());
        if let Some(compositor) = self.sessions.compositor() {
            self.sessions.set_compositor(None);
            compositor.shutdown();
        }
        self.devices.end_with(&self.settings.current().power);
        self.runtime.shutdown();
        self.sessions.close();
        self.save_room();
        tracing::info!("everything has stopped");
    }
}
