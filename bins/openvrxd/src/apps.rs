//! The VR applications on this PC, for everybody who asks the runtime.

mod switching;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use openvrx_apps::{AppError, AppLibrary, Launched, LibraryOptions, RuntimeFiles};
use openvrx_core::events::{NotificationLevel, RuntimeEvent};
use openvrx_core::logging;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::status::{ApplicationEntry, SessionSummary};
use openvrx_sessions::lock;

use crate::client_files;
use crate::daemon::Daemon;

/// How old the list may be when somebody looks at it, before the PC is
/// searched again.
const FRESH: Duration = Duration::from_secs(60);
/// How long an application is watched after it was started.
const WATCHED: Duration = Duration::from_secs(60);
/// How long Steam may take to start one again after it has ended.
const RESTART: Duration = Duration::from_secs(20);

/// The applications.
pub struct Apps {
    /// The list, and starting what is in it.
    pub library: Arc<AppLibrary>,
    files: RuntimeFiles,
    first: OnceLock<()>,
    searched: Mutex<Instant>,
    /// What was started and hasn't used OpenVRX yet.
    starting: Mutex<Vec<Arc<Launched>>>,
    /// What starts once the game before it is gone.
    waiting: Mutex<Option<switching::Waiting>>,
    /// Held while something is started or taken back, so that nothing starts
    /// twice.
    changing: Mutex<()>,
}

impl Apps {
    /// Nothing is searched for yet.
    pub fn new() -> Self {
        let data = logging::runtime_dir();
        Self {
            files: RuntimeFiles {
                openxr_manifest: client_files::openxr_manifest(),
                openvr_folder: client_files::openvr_folder(),
                config: data.join("openvr"),
                logs: logging::log_dir(),
            },
            library: Arc::new(AppLibrary::new(LibraryOptions::new(data))),
            first: OnceLock::new(),
            searched: Mutex::new(Instant::now()),
            starting: Mutex::default(),
            waiting: Mutex::default(),
            changing: Mutex::default(),
        }
    }

    /// The files that lead programs to OpenVRX.
    pub fn files(&self) -> &RuntimeFiles {
        &self.files
    }

    /// Wait until the PC has been searched once.  Reads many files.
    fn search_once(&self) {
        self.first.get_or_init(|| self.search());
    }

    fn search(&self) {
        let start = Instant::now();
        for problem in self.library.refresh() {
            tracing::warn!("looking for applications: {problem}");
        }
        *lock(&self.searched) = Instant::now();
        tracing::info!(applications = self.library.applications().len(), took_ms = start.elapsed().as_millis() as u64, "looked for applications");
    }

    /// Whether it's time to search again.  Whoever is told so has to do it.
    /// Never while a game runs: it reads hundreds of files, which the game
    /// would feel, and what was installed meanwhile can wait.
    fn is_old(&self, sessions: &[SessionSummary]) -> bool {
        if sessions.iter().any(|session| session.kind == AppKind::Scene) {
            return false;
        }
        let mut searched = lock(&self.searched);
        let old = searched.elapsed() > FRESH;
        if old {
            *searched = Instant::now();
        }
        old
    }

    /// The key that the user's settings for a program are kept under.
    pub fn settings_key(&self, key: &str) -> Option<String> {
        self.library.application(key).map(|application| application.key)
    }

    /// Whether the program that calls itself `key` is one the runtime starts
    /// by itself.
    pub fn starts_along(&self, key: &str) -> bool {
        self.settings_key(key).is_some_and(|key| self.library.auto_launched().contains(&key))
    }

    fn entries(&self, sessions: &[SessionSummary]) -> Vec<ApplicationEntry> {
        let running = |application: &openvrx_apps::Application| sessions.iter().any(|s| application.is_called(&s.app_key));
        let automatic = self.library.auto_launched();
        let starts = |application: &openvrx_apps::Application| automatic.iter().any(|key| application.is_called(key));
        self.library.applications().iter().map(|application| application.entry(running(application), starts(application))).collect()
    }
}

impl Daemon {
    /// Look for applications, and start those the user wants with the
    /// runtime.
    pub fn start_applications(&self) {
        self.apps.search_once();
        // Programs that came earlier are known under all their names now.
        self.sessions.renew_limits();
        for key in self.apps.library.auto_launched() {
            if self.is_ending() {
                return;
            }
            if let Err(problem) = self.start_now(&key) {
                self.tell(format!("{key} can't be started with the runtime: {problem}"));
            }
        }
    }

    /// The applications, with what is running now.
    pub async fn application_list(&self) -> Result<Vec<ApplicationEntry>, String> {
        let daemon = self.me.upgrade().ok_or("the runtime has ended")?;
        let again = Arc::clone(&daemon);
        let entries = tokio::task::spawn_blocking(move || {
            daemon.apps.search_once();
            daemon.apps.entries(&daemon.sessions.sessions())
        });
        if self.apps.is_old(&self.sessions.sessions()) {
            // For the next one who asks.
            tokio::task::spawn_blocking(move || {
                again.apps.search();
                again.sessions.renew_limits();
            });
        }
        entries.await.map_err(|error| format!("looking for applications failed: {error}"))
    }

    /// Change something about the list, which may have to wait for files.
    pub async fn with_library(&self, change: impl FnOnce(&AppLibrary) -> Result<(), AppError> + Send + 'static) -> Result<(), String> {
        let library = Arc::clone(&self.apps.library);
        let changed = tokio::task::spawn_blocking(move || change(&library)).await;
        changed.map_err(|error| format!("that failed: {error}"))?.map_err(|error| error.to_string())
    }

    /// Start an application, whatever else runs.  Takes a moment.
    fn start_now(&self, key: &str) -> Result<(), String> {
        self.apps.search_once();
        let launched = self.apps.library.launch(key, self.apps.files()).map_err(|error| error.to_string())?;
        self.launched(launched);
        Ok(())
    }

    /// Take back the start of an application.  One that uses OpenVRX already
    /// is asked to quit, so that it can save; before that there is nobody to
    /// ask, and its process is ended.
    pub fn cancel(&self, key: &str) -> Result<(), String> {
        let _changing = lock(&self.apps.changing);
        if self.stop_waiting(key) {
            return Ok(());
        }
        let application = self.apps.library.application(key);
        let is_it = |other: &str| other == key || application.as_ref().is_some_and(|a| a.is_called(other));
        if let Some(session) = self.sessions.sessions().iter().find(|s| is_it(&s.app_key)) {
            return self.sessions.quit_session(session.session);
        }
        let launched = lock(&self.apps.starting).iter().rev().find(|l| is_it(&l.key)).cloned();
        let launched = launched.ok_or("It isn't being started any more.")?;
        tracing::info!(key, pid = launched.pid, "the user took back the start of an application");
        launched.end().map_err(|error| format!("It can't be ended: {error}"))?;
        lock(&self.apps.starting).retain(|l| !Arc::ptr_eq(l, &launched));
        Ok(())
    }

    /// Tell the user about an application that was started, and keep an eye
    /// on it.  Returns its process.
    pub fn launched(&self, launched: Launched) -> u32 {
        let pid = launched.pid;
        tracing::info!(key = launched.key, pid, "started an application");
        for note in &launched.notes {
            self.tell(note.clone());
        }
        let launched = Arc::new(launched);
        lock(&self.apps.starting).push(Arc::clone(&launched));
        self.watch(launched);
        pid
    }

    /// Steam can start a game once more by itself, and then without
    /// OpenVRX.  The user should know why nothing appears.
    fn watch(&self, launched: Arc<Launched>) {
        let daemon = self.me.clone();
        let watched = Arc::clone(&launched);
        let done = daemon.clone();
        let look = move || {
            let start = Instant::now();
            let mut ended: Option<Instant> = None;
            while ended.map_or(start.elapsed() < WATCHED, |ended| ended.elapsed() < RESTART) {
                std::thread::sleep(Duration::from_secs(1));
                let Some(daemon) = daemon.upgrade().filter(|daemon| !daemon.is_ending()) else { return };
                let is_started = lock(&daemon.apps.starting).iter().any(|l| Arc::ptr_eq(l, &launched));
                if !is_started {
                    return;
                }
                // A launcher passes the key that it was given on.
                let is_it = |session: &&SessionSummary| session.pid == launched.pid || session.app_key == launched.key;
                if let Some(session) = daemon.sessions.sessions().iter().find(is_it) {
                    match session.kind {
                        AppKind::Scene => daemon.apps.library.remember_world(&launched.key, true),
                        AppKind::Overlay => daemon.apps.library.remember_world(&launched.key, false),
                        _ => {}
                    }
                    return;
                }
                let Some(code) = launched.exit_code() else { continue };
                if ended.is_none() {
                    tracing::info!(key = launched.key, code, "an application ended before it used OpenVRX");
                    ended = Some(Instant::now());
                }
                if launched.restarted_by_steam().is_some() {
                    daemon.tell(format!("Steam started {} again by itself, so it doesn't use OpenVRX.", launched.key));
                    return;
                }
            }
        };
        let watching = move || {
            look();
            if let Some(daemon) = done.upgrade() {
                lock(&daemon.apps.starting).retain(|l| !Arc::ptr_eq(l, &watched));
            }
        };
        if let Err(error) = std::thread::Builder::new().name("new-application".into()).spawn(watching) {
            tracing::warn!(%error, "a started application can't be watched");
        }
    }

    fn tell(&self, text: String) {
        tracing::warn!("{text}");
        self.runtime.events().publish(RuntimeEvent::Notification { level: NotificationLevel::Warning, text });
    }
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::session::AppApi;
    use openvrx_ipc::shared::SessionState;

    use super::*;

    fn session(kind: AppKind) -> SessionSummary {
        SessionSummary {
            session: 1,
            api: AppApi::OpenVr,
            kind,
            name: "Example".into(),
            app_key: "example".into(),
            pid: 1,
            state: SessionState::Focused,
            fps: 90.0,
            render_size: [1000, 1000],
        }
    }

    #[test]
    fn the_pc_is_not_searched_again_while_a_game_runs() {
        let apps = Apps::new();
        assert!(!apps.is_old(&[]), "the list is new");
        let Some(long_ago) = Instant::now().checked_sub(FRESH * 2) else { return };
        *lock(&apps.searched) = long_ago;
        assert!(!apps.is_old(&[session(AppKind::Overlay), session(AppKind::Scene)]));
        assert!(apps.is_old(&[session(AppKind::Overlay)]), "as soon as it has ended");
        assert!(!apps.is_old(&[]), "whoever was told so does it");
    }
}
