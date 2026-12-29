//! Real hardware: what is plugged in, and the SteamVR drivers that run it.
//!
//! The moment a headset's cable goes in, [`HardwareWatcher`] notices, and the
//! driver for it is started.  Its devices then come and go by themselves.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_config::{BaseStationPower, RuntimeConfig};
use openvrx_core::events::RuntimeEvent;
use openvrx_core::hardware::HardwareReport;
use openvrx_core::processes::ProcessWatch;
use openvrx_drivers::{steamvr_runs, DriverChoice, DriverHost, DriverState, HostEvent, HostOptions, Reason, Situation};
use openvrx_hardware::{HardwareChange, HardwareWatcher, KnownDriver};
use openvrx_ipc::NativeDriverSummary;
use openvrx_sessions::lock;

use crate::base_stations::StationPower;
use crate::daemon::Daemon;
use crate::headset_tracker;

/// How often news from the drivers is looked at.
const LOOK_INTERVAL: Duration = Duration::from_millis(250);
/// How often it is checked whether SteamVR has come or gone.
const STEAMVR_INTERVAL: Duration = Duration::from_secs(2);

/// Something for the thread to do.
enum Order {
    /// Decide again which drivers run.
    Choose,
    /// End.
    End,
}

/// The hardware and its drivers.
pub struct Devices {
    /// Runs drivers.  It is there even when none may run, for their settings.
    pub host: Arc<DriverHost>,
    /// Whether drivers may run at all.  With made-up hardware they don't.
    real: bool,
    watcher: Mutex<Option<HardwareWatcher>>,
    choices: Mutex<Vec<DriverChoice>>,
    orders: Sender<Order>,
    /// What the thread gets, until it runs.
    inbox: Mutex<Option<(Receiver<Order>, Receiver<HostEvent>)>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Base stations, on while a headset of theirs is in use.
    pub(crate) stations: StationPower,
    /// Puts them to rest while everything else ends.
    resting: Mutex<Option<JoinHandle<()>>>,
}

/// Bring OpenVRX's own copy of SteamVR's drivers up to date with SteamVR,
/// before any driver is loaded (`openvrx_assets::own_steamvr`).  The first
/// copy is made meanwhile, and used from the next start on.
fn refresh_own_steamvr() {
    use openvrx_assets::own_steamvr;
    let Some(copy) = own_steamvr::folder() else { return };
    let Some(steamvr) = openvrx_assets::steamvr::real_steamvr_folder(None) else {
        if own_steamvr::usable().is_some() {
            tracing::info!(copy = %copy.display(), "SteamVR isn't installed; OpenVRX uses its own copy of SteamVR's drivers");
        } else {
            tracing::warn!("SteamVR isn't installed and OpenVRX has no copy of its drivers yet: only drivers installed for OpenVRX can be used");
        }
        return;
    };
    let mirror = move || {
        let started = std::time::Instant::now();
        let done = own_steamvr::mirror(&steamvr, &copy);
        let (from, ms) = (steamvr.display().to_string(), started.elapsed().as_millis());
        tracing::info!(from, linked = done.linked, copied = done.copied, unchanged = done.unchanged, ms, "OpenVRX's copy of SteamVR's drivers is up to date");
        for failure in done.failed.iter().take(10) {
            tracing::warn!(failure, "a file of SteamVR's drivers couldn't be copied; it's tried again at the next start");
        }
    };
    if own_steamvr::usable().is_some() {
        mirror();
    } else {
        tracing::info!("OpenVRX makes its own copy of SteamVR's drivers; until it's done, they are used from SteamVR");
        if let Err(error) = std::thread::Builder::new().name("steamvr copy".into()).spawn(mirror) {
            tracing::warn!(%error, "OpenVRX's copy of SteamVR's drivers can't be made");
        }
    }
}

/// Where the folders of drivers found by searching are remembered.
fn found_file() -> std::path::PathBuf {
    openvrx_core::logging::runtime_dir().join("drivers-found.json")
}

/// Folders of drivers that weren't registered with SteamVR: those the user
/// added, and those found in `Program Files` and Steam's game folders.  The
/// search takes seconds, so what the last one found is used, and a new one
/// runs meanwhile for the next start; only the first search is waited for.
fn unregistered_drivers(config: &RuntimeConfig, places: &openvrx_drivers::DriverPlaces) -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut folders: Vec<PathBuf> = config.drivers.folders.clone();
    for folder in &folders {
        if !folder.join("driver.vrdrivermanifest").is_file() {
            tracing::warn!(folder = %folder.display(), "a driver folder that was added has no driver.vrdrivermanifest");
        }
    }
    if !config.drivers.search {
        return folders;
    }
    let skip: Vec<PathBuf> = places.steamvr.iter().cloned().chain(openvrx_assets::steamvr::real_steamvr_folder(None)).chain(places.own.iter().cloned()).collect();
    let search = move || {
        let started = std::time::Instant::now();
        let mut where_to_look = openvrx_drivers::find::program_folders();
        where_to_look.extend(openvrx_apps::steam_game_folders());
        let found = openvrx_drivers::find::search(&where_to_look, &skip);
        let names: Vec<String> = found.iter().map(|folder| folder.display().to_string()).collect();
        tracing::info!(ms = started.elapsed().as_millis(), found = ?names, "looked for drivers that nothing registered");
        if let Err(error) = std::fs::write(found_file(), serde_json::to_string_pretty(&names).unwrap_or_default()) {
            tracing::warn!(%error, "the drivers that were found can't be remembered");
        }
        found
    };
    let remembered: Option<Vec<PathBuf>> =
        std::fs::read_to_string(found_file()).ok().and_then(|text| serde_json::from_str::<Vec<PathBuf>>(&text).ok());
    match remembered {
        Some(known) => {
            folders.extend(known.into_iter().filter(|folder| folder.join("driver.vrdrivermanifest").is_file()));
            if let Err(error) = std::thread::Builder::new().name("driver search".into()).spawn(move || drop(search())) {
                tracing::warn!(%error, "drivers that nothing registered can't be looked for");
            }
        }
        None => folders.extend(search()),
    }
    folders
}

impl Devices {
    /// Look at which drivers there are.  None is started.
    pub fn new(real: bool, config: &RuntimeConfig) -> Result<Self, String> {
        if real {
            refresh_own_steamvr();
        }
        let (sender, events) = mpsc::channel();
        let mut options = HostOptions::discover();
        if real {
            options.places.external.extend(unregistered_drivers(config, &options.places));
        }
        let host = DriverHost::new(HostOptions { events: Some(sender), ..options }).map_err(|e| e.to_string())?;
        let (orders, inbox) = mpsc::channel();
        let devices = Self {
            host,
            real,
            watcher: Mutex::default(),
            choices: Mutex::default(),
            orders,
            inbox: Mutex::new(Some((inbox, events))),
            thread: Mutex::default(),
            stations: StationPower::new(),
            resting: Mutex::default(),
        };
        devices.use_refresh_rate(config);
        devices.host.set_ipd_override(config.ipd.override_metres());
        devices.host.set_bridge(headset_tracker::for_host(&config.headset_tracker));
        devices.host.set_stick_deadzone(config.controllers.stick_deadzone);
        devices.host.set_tracking_filters(&config.tracking);
        devices.use_several(config);
        devices.offer_camera();
        Ok(devices)
    }

    /// Find the hardware and start the drivers for it.  Returns what is wrong,
    /// in words for the user.
    pub fn start(&self, daemon: &Arc<Daemon>) -> Option<String> {
        let problem = match self.watch(daemon) {
            Ok(watcher) => {
                *lock(&self.watcher) = Some(watcher);
                None
            }
            Err(error) => Some(format!("OpenVRX can't see which headsets are connected: {error}.")),
        };
        self.choose(daemon);
        let Some((orders, events)) = lock(&self.inbox).take() else { return problem };
        let weak = Arc::downgrade(daemon);
        match std::thread::Builder::new().name("devices".into()).spawn(move || work(&weak, &orders, &events)) {
            Ok(thread) => {
                *lock(&self.thread) = Some(thread);
                problem
            }
            Err(error) => Some(format!("Headsets that are connected later won't be noticed: {error}.")),
        }
    }

    fn watch(&self, daemon: &Arc<Daemon>) -> Result<HardwareWatcher, String> {
        let known = self.host.installed().map(|driver| KnownDriver {
            name: driver.name.clone(),
            path: driver.root.clone(),
            hmd_presence: driver.manifest.hmd_presence.clone(),
            other_presence: driver.manifest.other_presence.clone(),
        });
        let (daemon, orders) = (Arc::downgrade(daemon), self.orders.clone());
        let first = AtomicBool::new(true);
        let on_change = move |change: &HardwareChange| {
            let is_news = !first.swap(false, Ordering::Relaxed);
            // What was there from the start is no event.
            if let Some(daemon) = daemon.upgrade().filter(|_| is_news) {
                let events = daemon.runtime.events();
                for item in &change.appeared {
                    events.publish(RuntimeEvent::HardwareConnected { key: item.key.clone(), name: item.name.clone() });
                }
                for item in &change.vanished {
                    events.publish(RuntimeEvent::HardwareDisconnected { key: item.key.clone(), name: item.name.clone() });
                }
                // The thread is gone only when everything ends.
                let _ = orders.send(Order::Choose);
            }
        };
        HardwareWatcher::start(known.collect(), on_change).map_err(|e| e.to_string())
    }

    /// Everything that is plugged in.
    pub fn report(&self) -> HardwareReport {
        lock(&self.watcher).as_ref().map(HardwareWatcher::report).unwrap_or_default()
    }

    /// Look again.
    pub fn rescan(&self) {
        if let Some(watcher) = &*lock(&self.watcher) {
            watcher.rescan();
        }
        // The thread is gone only when everything ends.
        let _ = self.orders.send(Order::Choose);
    }

    /// The user has changed the settings.
    pub fn apply_settings(&self, old: &RuntimeConfig, new: &RuntimeConfig) {
        if old.compositor.forced_refresh_hz != new.compositor.forced_refresh_hz {
            self.use_refresh_rate(new);
        }
        if old.ipd != new.ipd {
            self.host.set_ipd_override(new.ipd.override_metres());
        }
        // The headset tracker is only changed by `headset_tracker::change`,
        // which tells the host what it doesn't know already.
        if old.controllers.stick_deadzone != new.controllers.stick_deadzone {
            self.host.set_stick_deadzone(new.controllers.stick_deadzone);
        }
        if old.tracking != new.tracking {
            self.host.set_tracking_filters(&new.tracking);
        }
        if old.drivers == new.drivers {
            return;
        }
        if old.drivers.several != new.drivers.several {
            self.use_several(new);
        }
        // Who turns on a driver that was left out because it had crashed
        // wants another try.
        for name in new.drivers.enabled.iter().filter(|name| !old.drivers.enabled.contains(name)) {
            if let Err(error) = self.host.allow_again(name) {
                tracing::warn!(driver = name, %error, "it can't be allowed again");
            }
        }
        // The thread is gone only when everything ends.
        let _ = self.orders.send(Order::Choose);
    }

    /// Whether the drivers of other hardware run next to the headset's: the
    /// host reads SteamVR's `activateMultipleDrivers`.  OpenVRX's choice is
    /// kept in its own file and stands in for SteamVR's; without one,
    /// SteamVR's counts.
    fn use_several(&self, config: &RuntimeConfig) {
        let done = match config.drivers.several {
            Some(several) => self.host.set_setting("steamvr", "activateMultipleDrivers", several.into()),
            None => self.host.remove_setting("steamvr", "activateMultipleDrivers"),
        };
        if let Err(error) = done {
            tracing::warn!(%error, "the choice of several drivers at once can't be passed on");
        }
    }

    /// Drivers read whether the headset's camera may be used from SteamVR's
    /// `camera/enableCamera`.  The `lighthouse` driver does so once, when the
    /// headset starts, and refuses everything from then on when it is off.  So
    /// it is always on, and OpenVRX's own setting, which can change at any
    /// time, decides alone: without it nothing ever starts the camera
    /// ([`CameraFeed::wanted`](openvrx_core::camera::CameraFeed::wanted)).
    fn offer_camera(&self) {
        if let Err(error) = self.host.set_setting("camera", "enableCamera", true.into()) {
            tracing::warn!(%error, "drivers won't know whether the headset's camera may be used");
        }
    }

    /// Drivers read the rate the display is to run at from SteamVR's setting.
    fn use_refresh_rate(&self, config: &RuntimeConfig) {
        let done = match i32::try_from(config.compositor.forced_refresh_hz) {
            Ok(0) | Err(_) => self.host.remove_setting("steamvr", "preferredRefreshRate"),
            Ok(rate) => self.host.set_setting("steamvr", "preferredRefreshRate", rate.into()),
        };
        if let Err(error) = done {
            tracing::warn!(%error, "drivers won't know the refresh rate that is wanted");
        }
    }

    /// Start and stop drivers as the hardware and the settings want it.  Can
    /// take seconds.
    fn choose(&self, daemon: &Daemon) {
        if !self.real {
            return;
        }
        let config = daemon.settings.current();
        let turned_off = if config.drivers.allow_native_drivers {
            config.drivers.disabled.clone()
        } else {
            self.host.installed().map(|driver| driver.name.clone()).collect()
        };
        let situation = Situation { hardware: self.report().items, turned_on: config.drivers.enabled.clone(), turned_off };
        let choices = self.host.update(&daemon.runtime, &situation);
        for choice in choices.iter().filter(|choice| choice.run) {
            tracing::info!(driver = choice.name, "runs: {}", choice.reason);
        }
        *lock(&self.choices) = choices;
        self.tell_problems(daemon);
    }

    fn tell_problems(&self, daemon: &Daemon) {
        daemon.set_problem("drivers", self.problem());
        // A driver that fails has told that itself.
        daemon.note_problem("failed drivers", self.failures());
    }

    /// What the user should know about the drivers.
    fn problem(&self) -> Option<String> {
        let has_headset = self.report().headsets().next().is_some();
        let choices = lock(&self.choices);
        let mut texts = Vec::new();
        if has_headset && choices.iter().any(|choice| matches!(choice.reason, Reason::SteamVrRuns)) {
            texts.push("SteamVR is running and uses the headset. Close it to use the headset here.".to_owned());
        }
        let crashed = choices.iter().filter(|choice| matches!(choice.reason, Reason::Crashed));
        texts.extend(crashed.map(|choice| format!("The driver {} was left out: {}", choice.name, choice.reason)));
        (!texts.is_empty()).then(|| texts.join(" "))
    }

    /// The drivers that don't work, and why.  One that only misses its headset
    /// is all right; the list of drivers says so.
    fn failures(&self) -> Option<String> {
        let failed = self.host.drivers().into_iter().filter(|driver| {
            driver.state == DriverState::Failed && !openvrx_drivers::without_headset(&driver.message.to_string())
        });
        let texts: Vec<String> = failed.map(|driver| match driver.message.to_string() {
            _ if driver.needs_restart => format!("The driver {} can only start again after a restart of the runtime.", driver.name),
            message if message.is_empty() => format!("The driver {} doesn't work.", driver.name),
            message => format!("The driver {} doesn't work: {message}", driver.name),
        }).collect();
        (!texts.is_empty()).then(|| texts.join(" "))
    }

    /// The drivers for the list in the desktop app.
    pub fn summary(&self) -> Vec<NativeDriverSummary> {
        let libraries: Vec<_> = self.host.installed().map(|driver| (driver.name.clone(), driver.library())).collect();
        let choices = lock(&self.choices);
        let describe = |driver: openvrx_drivers::DriverStatus| {
            let library = libraries.iter().find(|(name, _)| *name == driver.name).map(|(_, library)| library);
            let loaded = driver.loaded();
            NativeDriverSummary {
                binary: library.and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                directory: driver.root.display().to_string(),
                loaded,
                selected: choices.iter().any(|choice| choice.name == driver.name && choice.run),
                interfaces: driver.interfaces,
                refused: driver.refused_interfaces,
                error: Some(driver.message.to_string()).filter(|message| !loaded && !message.is_empty()),
                needs_restart: driver.needs_restart,
                unused: choices.iter().any(|choice| {
                    let harmless = matches!(choice.reason, Reason::TurnedOff | Reason::TurnedOffInSteamVr | Reason::OtherDriver(_));
                    choice.name == driver.name && harmless
                }),
                name: driver.name,
            }
        };
        self.host.drivers().into_iter().map(describe).collect()
    }

    /// Whether a driver is one of those that run.
    pub fn is_chosen(&self, name: &str) -> bool {
        lock(&self.choices).iter().any(|choice| choice.name == name && choice.run)
    }

    /// Begin to put the base stations to rest as the user chose.  It goes on
    /// in the background until [`Self::end_with`].
    pub fn begin_rest(&self, wanted: BaseStationPower) {
        if self.real {
            *lock(&self.resting) = self.stations.start_resting(wanted);
        }
    }

    /// Stop the drivers, asking them to turn their devices off or not
    /// (SteamVR's "Turn off controllers when exiting SteamVR"), and wait for
    /// the base stations that [`Self::begin_rest`] told to rest.  The
    /// compositor must have let go of the display.
    pub fn end_with(&self, power: &openvrx_config::PowerConfig) {
        let turn_off = power.turn_off_on_exit;
        // Nobody may hear of changes any more when the thread is gone.
        let watcher = lock(&self.watcher).take();
        drop(watcher);
        let _ = self.orders.send(Order::End);
        let thread = lock(&self.thread).take();
        if thread.is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("the thread for devices failed");
        }
        if turn_off {
            self.host.shutdown();
        } else {
            // The same as before a restart: the drivers aren't asked to put
            // their devices to sleep.
            self.host.shutdown_to_restart();
        }
        let resting = lock(&self.resting).take();
        if resting.is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("putting the base stations to rest failed");
        }
    }
}

/// The thread.
fn work(daemon: &Weak<Daemon>, orders: &Receiver<Order>, events: &Receiver<HostEvent>) {
    let mut programs = ProcessWatch::default();
    let mut steamvr = steamvr_runs();
    let mut looked = Instant::now();
    loop {
        let mut choose = match orders.recv_timeout(LOOK_INTERVAL) {
            Ok(Order::Choose) => true,
            Err(RecvTimeoutError::Timeout) => false,
            Ok(Order::End) | Err(RecvTimeoutError::Disconnected) => return,
        };
        let Some(daemon) = daemon.upgrade() else { return };
        if looked.elapsed() >= STEAMVR_INTERVAL {
            looked = Instant::now();
            // Listing the programs takes a game's time.
            let runs = if programs.changed() { steamvr_runs() } else { steamvr };
            choose |= runs != steamvr;
            steamvr = runs;
        }
        if choose {
            daemon.devices.choose(&daemon);
        }
        let mut changed = false;
        for event in events.try_iter() {
            changed |= matches!(event, HostEvent::StateChanged { .. });
            handle(&daemon, event);
        }
        if changed {
            daemon.devices.tell_problems(&daemon);
        }
        if daemon.devices.real {
            daemon.devices.stations.look(&daemon);
        }
    }
}

/// Do what follows from what a driver, or its host, did.
pub(crate) fn handle(daemon: &Daemon, event: HostEvent) {
    match event {
        HostEvent::StateChanged { driver } => tracing::debug!(driver, "its state has changed"),
        HostEvent::RestartRequested { driver, reason, .. } => {
            daemon.set_problem("restart", Some(format!("The driver {driver} wants OpenVRX to be started again: {reason}")));
        }
        HostEvent::QuitRequested { driver } => {
            tracing::info!(driver, "a driver wants the runtime to end");
            daemon.stop();
        }
        // The dashboard shows it in the headset, as SteamVR does.
        HostEvent::HeadsetIpd { metres } => daemon.sessions.headset_ipd_changed(metres),
        HostEvent::BridgeCalibrated { .. } => headset_tracker::keep(daemon),
        // The Steam client tells the headset how to reach Steam Link's
        // driver, as with SteamVR.  The text holds a key: it isn't logged.
        HostEvent::SteamLinkReady { driver, connection } => {
            if let Err(error) = openvrx_drivers::steam::hand_to_steam(&connection) {
                tracing::warn!(driver, %error, "Steam can't be told how a Steam Link headset reaches the PC");
            }
        }
        other => tracing::debug!(?other, "news from a driver"),
    }
}
