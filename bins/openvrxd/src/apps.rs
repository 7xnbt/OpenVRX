//! The VR applications on this PC, for everybody who asks the runtime.

mod started;
mod switching;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use openvrx_apps::{AppError, AppLibrary, Launched, LibraryOptions, RuntimeFiles};
use openvrx_config::RuntimeConfig;
use openvrx_core::events::{NotificationLevel, RuntimeEvent};
use openvrx_core::logging;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::status::{ApplicationEntry, SessionSummary};
use openvrx_sessions::lock;
use tokio::sync::broadcast;

use crate::client_files;
use crate::daemon::Daemon;
use started::Started;

/// How old the list may be when somebody looks at it, before the PC is
/// searched again.
const FRESH: Duration = Duration::from_secs(60);
/// How long Steam may take to start one again after it has ended.
const RESTART: Duration = Duration::from_secs(20);

/// The applications.
pub struct Apps {
    /// The list, and starting what is in it.
    pub library: Arc<AppLibrary>,
    files: RuntimeFiles,
    /// Set when the PC has been searched once.
    first: OnceLock<()>,
    /// Set to whether there is a list from the last time.
    recalled: OnceLock<bool>,
    searched: Mutex<Instant>,
    /// What was started and hasn't used OpenVRX yet.
    starting: Mutex<Vec<Arc<Started>>>,
    /// What starts once the game before it is gone.
    waiting: Mutex<Option<switching::Waiting>>,
    /// Held while something is started or taken back, so that nothing starts
    /// twice.
    changing: Mutex<()>,
}

/// Open the program files of every game that connects, before it needs
/// them ([`openvrx_apps::open_ahead_of`]).  For those that OpenVRX started
/// itself this is done already.
pub async fn help_loading(daemon: Arc<Daemon>, mut events: broadcast::Receiver<RuntimeEvent>) {
    loop {
        match events.recv().await {
            // Steam itself and other onlookers connect too, and in Steam's
            // folder are all of its games.
            Ok(RuntimeEvent::ApplicationLaunched { pid: Some(pid), .. }) => {
                if daemon.sessions.sessions().iter().any(|session| session.pid == pid && session.kind == AppKind::Scene) {
                    openvrx_apps::open_ahead_of(pid);
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(missed)) => tracing::debug!(missed, "events were lost"),
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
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
            recalled: OnceLock::new(),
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
        // It would have to wait for the search otherwise.
        self.recall_once();
        self.first.get_or_init(|| self.search());
    }

    /// Wait until there is a list to go by: that of the last time, or else
    /// the first one of this time.
    fn know_some(&self) {
        if self.first.get().is_none() && !self.recall_once() {
            self.search_once();
        }
    }

    /// Look up what the last search found.  False when nothing is known.
    fn recall_once(&self) -> bool {
        *self.recalled.get_or_init(|| {
            let known = self.library.recall();
            tracing::debug!(known, "looked up the applications of the last time");
            known
        })
    }

    /// Wait until it is known whether there is an application `key`.
    fn know(&self, key: &str) {
        self.know_some();
        if self.library.application(key).is_none() {
            self.search_once();
        }
    }

    /// Do something with an application.  When that fails and the list is
    /// still that of the last time, search the PC and try once more: a game
    /// may be somewhere else now.
    fn with_known<T>(&self, key: &str, act: impl Fn(&AppLibrary) -> Result<T, AppError>) -> Result<T, String> {
        self.know(key);
        let searched = self.first.get().is_some();
        let done = act(&self.library).or_else(|error| {
            if searched {
                return Err(error);
            }
            tracing::info!(key, %error, "it doesn't work with the list of the last time, so the PC is searched first");
            self.search_once();
            act(&self.library)
        });
        done.map_err(|error| error.to_string())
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
    /// Never while a game runs or is `launching`: it reads hundreds of files,
    /// which the game would feel, and what was installed meanwhile can wait.
    fn is_old(&self, sessions: &[SessionSummary], launching: bool) -> bool {
        if launching || sessions.iter().any(|session| session.kind == AppKind::Scene) {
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

    fn entries(&self, sessions: &[SessionSummary], config: &RuntimeConfig) -> Vec<ApplicationEntry> {
        let running = |application: &openvrx_apps::Application| sessions.iter().any(|s| application.is_called(&s.app_key));
        let automatic = self.library.auto_launched();
        let starts = |application: &openvrx_apps::Application| automatic.iter().any(|key| application.is_called(key));
        let picture = |application: &openvrx_apps::Application| config.applications.get(&application.key)?.picture.clone();
        let entry = |app: &openvrx_apps::Application| app.entry(running(app), starts(app), picture(app).as_deref());
        self.library.applications().iter().map(entry).collect()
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
            daemon.apps.know_some();
            daemon.apps.entries(&daemon.sessions.sessions(), &daemon.settings.current())
        });
        if self.apps.is_old(&self.sessions.sessions(), self.sessions.is_launching()) {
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
        let launched = self.apps.with_known(key, |library| library.launch(key, self.apps.files()))?;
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
        tracing::info!(key, pid = launched.process(), "the user took back the start of an application");
        launched.end().map_err(|error| format!("It can't be ended: {error}"))?;
        lock(&self.apps.starting).retain(|l| !Arc::ptr_eq(l, &launched));
        Ok(())
    }

    /// Tell the user about an application that was started, and keep an eye
    /// on it.  Returns its process, which isn't known yet when Steam starts
    /// it.
    pub fn launched(&self, launched: Launched) -> Option<u32> {
        let launched = Started::new(launched);
        let pid = launched.process();
        match pid {
            Some(pid) => tracing::info!(key = launched.key, pid, "started an application"),
            None => tracing::info!(key = launched.key, "Steam was asked to start an application"),
        }
        // It may have been started by another of its keys than the one it was
        // asked for under.
        let key = self.apps.settings_key(&launched.key).unwrap_or_else(|| launched.key.clone());
        if let Some(pid) = pid {
            self.sessions.launch_started(&key, pid);
        }
        for note in &launched.notes {
            self.tell(note.clone());
        }
        let launched = Arc::new(launched);
        lock(&self.apps.starting).push(Arc::clone(&launched));
        self.watch(launched, key);
        pid
    }

    /// Steam can start a game once more by itself, and then without
    /// OpenVRX.  The user should know why nothing appears.  `key`: what the
    /// application is called in the library.
    fn watch(&self, launched: Arc<Started>, key: String) {
        let daemon = self.me.clone();
        let watched = Arc::clone(&launched);
        let done = daemon.clone();
        let look = move || {
            let mut start = Instant::now();
            let mut ended: Option<Instant> = None;
            while ended.map_or(start.elapsed() < launched.watched(), |ended| ended.elapsed() < RESTART) {
                std::thread::sleep(Duration::from_secs(1));
                let Some(daemon) = daemon.upgrade().filter(|daemon| !daemon.is_ending()) else { return };
                let is_started = lock(&daemon.apps.starting).iter().any(|l| Arc::ptr_eq(l, &launched));
                if !is_started {
                    return;
                }
                if let Some(pid) = launched.look() {
                    tracing::info!(key, pid, "Steam has started an application");
                    daemon.sessions.launch_started(&key, pid);
                    start = Instant::now();
                }
                // A launcher passes the key that it was given on.
                // A game of Steam wasn't given any, and goes by Steam's own.
                let is_called = |other: &str| other == launched.key || launched.by_steam() && other == key;
                let is_it = |session: &&SessionSummary| launched.process() == Some(session.pid) || is_called(&session.app_key);
                if let Some(session) = daemon.sessions.sessions().iter().find(is_it) {
                    match session.kind {
                        AppKind::Scene => daemon.apps.library.remember_world(&launched.key, true),
                        AppKind::Overlay => daemon.apps.library.remember_world(&launched.key, false),
                        _ => {}
                    }
                    return;
                }
                if !launched.has_ended() {
                    continue;
                }
                if ended.is_none() {
                    tracing::info!(key = launched.key, code = launched.exit_code(), "an application ended before it used OpenVRX");
                    ended = Some(Instant::now());
                }
                if launched.restarted_by_steam().is_some() {
                    daemon.tell(format!("Steam started {} again by itself, so it doesn't use OpenVRX.", launched.key));
                    return;
                }
            }
            if let Some(daemon) = daemon.upgrade().filter(|_| launched.process().is_none()) {
                let name = daemon.apps.library.application(&launched.key).map_or_else(|| launched.key.clone(), |application| application.name);
                daemon.tell(format!("Steam was asked to start {name}, but hasn't done it so far. Its window may say why."));
            }
        };
        let watching = move || {
            look();
            if let Some(daemon) = done.upgrade() {
                if let Some(pid) = watched.process().filter(|_| watched.has_ended()) {
                    daemon.sessions.launch_ended(pid);
                }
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
    use openvrx_apps::Place;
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
    fn the_users_picture_is_in_the_list_everybody_gets() {
        let folder = std::env::temp_dir().join(format!("openvrxd-own-picture-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let apps = Apps { library: Arc::new(AppLibrary::new(LibraryOptions::new(folder.join("home")))), ..Apps::new() };
        // Any program will do; this one runs the test.
        let key = apps.library.add(&std::env::current_exe().unwrap(), Some("Example")).unwrap().key;
        let picture = folder.join("cat.png");
        std::fs::write(&picture, b"only its name counts").unwrap();
        let mut config = RuntimeConfig::default();
        let shown = |config: &RuntimeConfig| apps.entries(&[], config).into_iter().find(|entry| entry.key == key).unwrap().image;
        assert_eq!(shown(&config), None);
        config.set_picture_of(&key, Some(picture.clone()));
        assert_eq!(shown(&config), Some(picture.to_string_lossy().into_owned()));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_known_application_starts_without_waiting_for_the_search() {
        let folder = std::env::temp_dir().join(format!("openvrxd-known-{}", std::process::id()));
        let options = || LibraryOptions { steam: Place::Nowhere, openvr_paths: Place::Nowhere, ..LibraryOptions::new(folder.join("home")) };
        let apps = || Apps { library: Arc::new(AppLibrary::new(options())), ..Apps::new() };
        let before = apps();
        let key = before.library.add(&std::env::current_exe().unwrap(), Some("Example")).unwrap().key;
        before.search_once();

        let now = apps();
        assert_eq!(now.with_known(&key, |library| Ok(library.application(&key).is_some())), Ok(true));
        assert!(now.first.get().is_none(), "nobody waited for a search");
        now.know_some();
        assert!(now.first.get().is_none());
        // What fails is tried again with a fresh list, once.
        let tries = std::cell::Cell::new(0);
        let fails = |_: &AppLibrary| {
            tries.set(tries.get() + 1);
            Err::<(), _>(AppError::Invalid("gone".into()))
        };
        assert!(now.with_known(&key, fails).is_err());
        assert_eq!((tries.get(), now.first.get().is_some()), (2, true));
        assert!(now.with_known(&key, fails).is_err());
        assert_eq!(tries.get(), 3);

        let other = apps();
        other.know("nobody.knows.it");
        assert!(other.first.get().is_some(), "it may have been installed since");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_pc_is_not_searched_again_while_a_game_runs() {
        let apps = Apps::new();
        assert!(!apps.is_old(&[], false), "the list is new");
        let Some(long_ago) = Instant::now().checked_sub(FRESH * 2) else { return };
        *lock(&apps.searched) = long_ago;
        assert!(!apps.is_old(&[session(AppKind::Overlay), session(AppKind::Scene)], false));
        assert!(!apps.is_old(&[], true), "one that loads and doesn't use OpenVRX yet");
        assert!(apps.is_old(&[session(AppKind::Overlay)], false), "as soon as it has ended");
        assert!(!apps.is_old(&[], false), "whoever was told so does it");
    }
}
