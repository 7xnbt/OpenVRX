//! Real hardware: what is plugged in, and the SteamVR drivers that run it.
//!
//! The moment a headset's cable goes in, [`HardwareWatcher`] notices, and the
//! driver for it is started.  Its devices then come and go by themselves.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_config::{BaseStationPower, DriverConfig, RuntimeConfig};
use openvrx_core::events::RuntimeEvent;
use openvrx_core::hardware::HardwareReport;
use openvrx_core::processes::ProcessWatch;
use openvrx_drivers::{steamvr_runs, DriverChoice, DriverHost, DriverState, DriverStatus, HostEvent, HostOptions, Reason, Situation};
use openvrx_hardware::{HardwareChange, HardwareWatcher, KnownDriver};
use openvrx_ipc::{LeftOutDriver, NativeDriverSummary};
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
        let (linked, copied, unchanged, failed) = (done.linked, done.copied, done.unchanged, done.failed.len());
        if failed == 0 {
            tracing::info!(from, linked, copied, unchanged, ms, "OpenVRX's copy of SteamVR's drivers is up to date");
            return;
        }
        for failure in done.failed.iter().take(10) {
            tracing::warn!(failure, "a file of SteamVR's drivers couldn't be copied; it's tried again at the next start");
        }
        // One that nothing was changed in is as good as it was.
        let used = if own_steamvr::usable().is_some() { "the copy as it was before" } else { "SteamVR's own folder" };
        tracing::warn!(from, linked, copied, unchanged, failed, ms, used, "OpenVRX's copy of SteamVR's drivers couldn't be brought up to date");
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
        // Who turns on a driver that was left out after its last starts wants
        // another try.
        for driver in self.host.installed().filter(|driver| is_wanted_again(&driver.name, &old.drivers, &new.drivers)) {
            if let Err(error) = self.host.allow_again(&driver.name) {
                tracing::warn!(driver = driver.name, %error, "it can't be allowed again");
            }
        }
        // The thread is gone only when everything ends.
        let _ = self.orders.send(Order::Choose);
    }

    /// Start a driver again that was left out after its last starts.
    pub fn try_again(&self, name: &str) -> Result<(), String> {
        self.host.allow_again(name).map_err(|error| error.to_string())?;
        tracing::info!(driver = name, "the user wants another try with this driver");
        // The thread is gone only when everything ends.
        let _ = self.orders.send(Order::Choose);
        Ok(())
    }

    /// The drivers that were left out after their last starts.
    pub fn left_out(&self) -> Vec<LeftOutDriver> {
        let choices = lock(&self.choices);
        choices.iter().filter_map(|choice| Some(LeftOutDriver { name: choice.name.clone(), text: left_out_text(choice)? })).collect()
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
        self.host.note_rooms(daemon.room.set_up_with_base_stations());
        let choices = self.host.update(&daemon.runtime, &situation);
        for choice in choices.iter().filter(|choice| choice.run) {
            tracing::info!(driver = choice.name, "runs: {}", choice.reason);
        }
        *lock(&self.choices) = choices;
        self.tell_problems(daemon);
    }

    fn tell_problems(&self, daemon: &Daemon) {
        daemon.set_problem("drivers", self.problem(self.report().headsets().next().is_some()));
        // Each on its own, since each can be tried again.
        let left_out = self.left_out();
        for driver in self.host.installed() {
            let text = left_out.iter().find(|left_out| left_out.name == driver.name).map(|left_out| left_out.text.clone());
            daemon.set_problem(format!("the driver {}", driver.name), text);
        }
        // A driver that fails has told that itself.
        daemon.note_problem("failed drivers", self.failures());
    }

    /// What the user should know about SteamVR and the drivers.
    fn problem(&self, has_headset: bool) -> Option<String> {
        let choices = lock(&self.choices);
        let steamvr_has_it = has_headset && (self.host.kept_out_by_steamvr() || leaves_out_for_steamvr(&choices, &self.host.drivers()));
        steamvr_has_it.then(|| "SteamVR is running and uses the headset. Close it to use the headset here.".to_owned())
    }

    /// Whether drivers are to be chosen again once SteamVR has ended, because
    /// one didn't start on its account.
    fn waits_for_steamvr(&self) -> bool {
        lock(&self.choices).iter().any(|choice| matches!(choice.reason, Reason::SteamVrRuns)) || self.host.kept_out_by_steamvr()
    }

    /// One round of the thread: start and stop drivers if there is a reason
    /// to, and see what they have done.
    fn round(&self, daemon: &Daemon, mut choose: bool, steamvr: &mut SteamVr, events: &Receiver<HostEvent>) {
        choose |= steamvr.look(|| self.waits_for_steamvr());
        if choose {
            self.choose(daemon);
        }
        let mut changed = false;
        for event in events.try_iter() {
            changed |= matches!(event, HostEvent::StateChanged { .. });
            handle(daemon, event);
        }
        if changed {
            self.tell_problems(daemon);
        }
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
        let describe = |driver: DriverStatus| {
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

/// What the user is told about a driver that was left out after its last
/// starts.  The desktop app's smallest window has two short lines for it.
fn left_out_text(choice: &DriverChoice) -> Option<String> {
    match choice.reason {
        Reason::Crashed => Some(format!("{} crashed twice while starting.", choice.name)),
        Reason::NeverStarted => Some(format!("OpenVRX closed several times while {} was starting.", choice.name)),
        _ => None,
    }
}

/// Whether the user has just turned a driver on, or has let OpenVRX decide
/// about it again.
fn is_wanted_again(name: &str, old: &DriverConfig, new: &DriverConfig) -> bool {
    let is_in = |names: &[String]| names.iter().any(|other| other.eq_ignore_ascii_case(name));
    let is_off = |config: &DriverConfig| !config.allow_native_drivers || is_in(&config.disabled);
    !is_off(new) && (is_off(old) || is_in(&old.enabled) != is_in(&new.enabled))
}

/// Whether a driver is left out because of SteamVR.  One that was already
/// starting when SteamVR came up may run all the same.
fn leaves_out_for_steamvr(choices: &[DriverChoice], drivers: &[DriverStatus]) -> bool {
    let runs = |name: &str| drivers.iter().any(|driver| driver.name == name && driver.loaded());
    choices.iter().any(|choice| matches!(choice.reason, Reason::SteamVrRuns) && !runs(&choice.name))
}

/// Notices when SteamVR makes another choice of drivers necessary.
struct SteamVr {
    programs: ProcessWatch,
    /// It ran at the last look.
    runs: bool,
    looked: Instant,
}

impl SteamVr {
    fn new() -> Self {
        Self { programs: ProcessWatch::default(), runs: steamvr_runs(), looked: Instant::now() }
    }

    /// Whether drivers are to be chosen again.  `waited_for` tells whether one
    /// didn't start because SteamVR was running.  Whoever refused it may have
    /// seen a SteamVR that came and went between two looks, so that counts as
    /// much as a change that is seen here.
    fn look(&mut self, waited_for: impl FnOnce() -> bool) -> bool {
        if self.looked.elapsed() < STEAMVR_INTERVAL {
            return false;
        }
        self.looked = Instant::now();
        let before = self.runs;
        // Listing the programs takes a game's time.
        if self.programs.changed() {
            self.runs = steamvr_runs();
        }
        self.runs != before || (!self.runs && waited_for())
    }
}

/// The thread.
fn work(daemon: &Weak<Daemon>, orders: &Receiver<Order>, events: &Receiver<HostEvent>) {
    let mut steamvr = SteamVr::new();
    loop {
        let choose = match orders.recv_timeout(LOOK_INTERVAL) {
            Ok(Order::Choose) => true,
            Err(RecvTimeoutError::Timeout) => false,
            Ok(Order::End) | Err(RecvTimeoutError::Disconnected) => return,
        };
        let Some(daemon) = daemon.upgrade() else { return };
        daemon.devices.round(&daemon, choose, &mut steamvr, events);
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};

    use openvrx_drivers::DriverPlaces;

    use super::*;

    /// Tells a copy of this program what to do for a test.
    const ROLE: &str = "OPENVRXD_DEVICES_TEST_ROLE";

    #[test]
    fn a_driver_that_steamvr_kept_out_is_tried_once_it_has_ended() {
        if steamvr_runs() {
            eprintln!("skipped: SteamVR runs on this PC");
            return;
        }
        play_apart("runtime");
    }

    #[test]
    fn a_driver_that_was_left_out_runs_again_when_the_user_wants() {
        play_apart("another-try");
    }

    #[test]
    fn a_driver_is_wanted_again_once_it_was_turned_on_or_left_to_openvrx() {
        let config = |allowed: bool, enabled: &[&str], disabled: &[&str]| DriverConfig {
            allow_native_drivers: allowed,
            enabled: enabled.iter().map(|name| (*name).to_owned()).collect(),
            disabled: disabled.iter().map(|name| (*name).to_owned()).collect(),
            ..DriverConfig::default()
        };
        let automatic = config(true, &["other"], &[]);
        let on = config(true, &["Mine"], &[]);
        let off = config(true, &["mine"], &["mine"]);
        let all_off = config(false, &["mine"], &[]);
        for (old, new, wanted) in [
            (&automatic, &on, true),
            (&on, &automatic, true),
            (&off, &on, true),
            (&off, &automatic, true),
            (&all_off, &on, true),
            (&on, &on, false),
            (&automatic, &automatic, false),
            (&on, &off, false),
            (&automatic, &off, false),
            (&on, &all_off, false),
            (&off, &all_off, false),
        ] {
            assert_eq!(is_wanted_again("mine", old, new), wanted, "{old:?} to {new:?}");
        }
    }

    /// The folder of the runtime comes from the environment, which all tests
    /// of a program share.  So this lets a process of its own play `role`.
    fn play_apart(role: &str) {
        let home = std::env::temp_dir().join(format!("openvrxd-{role}-{}", std::process::id()));
        let server = home.join(if cfg!(windows) { "vrserver.exe" } else { "vrserver" });
        std::fs::create_dir_all(&home).unwrap();
        let this = std::env::current_exe().unwrap();
        std::fs::copy(&this, &server).unwrap();
        let mut command = play(&this, role);
        command.env("OPENVRX_HOME", &home).env(openvrx_ipc::protocol::INSTANCE_VARIABLE, format!("{role}-{}", std::process::id()));
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
        // Only tidying up.
        let _ = std::fs::remove_dir_all(&home);
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
    }

    /// Not a test of its own: what copies of this program do for those above.
    #[test]
    #[ignore = "started by another test"]
    fn play_a_role() {
        match std::env::var(ROLE).as_deref() {
            Ok("steamvr") => std::thread::sleep(Duration::from_secs(40)),
            Ok("runtime") => runtime_beside_steamvr(),
            Ok("another-try") => another_try(),
            _ => {}
        }
    }

    fn play(program: &Path, role: &str) -> Command {
        let mut command = Command::new(program);
        command.args(["--exact", "devices::tests::play_a_role", "--ignored"]).env(ROLE, role);
        command
    }

    /// The stand-in for SteamVR, until it's dropped.
    struct Server(Child);

    impl Server {
        fn start(home: &Path) -> Self {
            let mut command = play(&home.join(if cfg!(windows) { "vrserver.exe" } else { "vrserver" }), "steamvr");
            let server = Self(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
            let start = Instant::now();
            while !steamvr_runs() {
                assert!(start.elapsed() < Duration::from_secs(20), "SteamVR's stand-in doesn't run");
                std::thread::sleep(Duration::from_millis(2));
            }
            server
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            // It may have ended already.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn install(folder: &Path, name: &str, manifest: &str) {
        let library = if cfg!(windows) { format!("bin/win64/driver_{name}.dll") } else { format!("bin/linux64/driver_{name}.so") };
        let library = folder.join(name).join(library);
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(folder.join(name).join("driver.vrdrivermanifest"), format!("{{ \"name\": \"{name}\", {manifest} }}")).unwrap();
        // Trying to load it fails, which is how the test sees that it was
        // tried, and what a driver does that fails for a reason of its own.
        std::fs::write(library, "no library").unwrap();
    }

    /// A runtime without hardware.
    fn runtime(home: &Path) -> Arc<Daemon> {
        let made_up = Some(openvrx_sim::HardwareProfile::ALL[0]);
        let config_path = home.join("openvrx.toml");
        let options = crate::options::Options { config_path, simulation: made_up, no_compositor: true, dry_run: false };
        let daemon = Daemon::new(&options).unwrap();
        daemon.runtime.start().unwrap();
        daemon
    }

    /// The drivers in this folder in place of the PC's, with the news from
    /// them and the orders for the thread.
    fn devices_with(home: &Path, drivers: PathBuf) -> (Devices, Receiver<HostEvent>, Receiver<Order>) {
        let (sender, events) = mpsc::channel();
        let places = DriverPlaces { own: vec![drivers], ..DriverPlaces::default() };
        let options = HostOptions { places, data_dir: home.join("test-data"), events: Some(sender), crashes: Vec::new() };
        let host = DriverHost::new(options).unwrap();
        let (orders, inbox) = mpsc::channel();
        let devices = Devices {
            host,
            real: true,
            watcher: Mutex::default(),
            choices: Mutex::default(),
            orders,
            inbox: Mutex::default(),
            thread: Mutex::default(),
            stations: StationPower::new(),
            resting: Mutex::default(),
        };
        (devices, events, inbox)
    }

    /// Two drivers have been left out.  Neither has a library that works, so
    /// a driver that was tried is one that failed.
    fn another_try() {
        let home = openvrx_core::logging::runtime_dir();
        let daemon = runtime(&home);
        let drivers = home.join("test-drivers");
        let running = home.join("test-data/running");
        std::fs::create_dir_all(&running).unwrap();
        for (name, crashes, unclear) in [("crashing", 2, 0), ("vanishing", 1, 3)] {
            install(&drivers, name, "\"alwaysActivate\": true");
            let library = drivers.join(name).join(if cfg!(windows) { "bin/win64" } else { "bin/linux64" });
            let about = std::fs::read_dir(library).unwrap().next().unwrap().unwrap().metadata().unwrap();
            let modified = about.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let version = openvrx_core::logging::build_id();
            let note = format!(
                r#"{{ "driver": "{name}", "stage": "start", "process": 1, "process_start": 1, "version": "{version}", "judged": true,
                "library": {{ "size": {}, "modified": {modified} }}, "failures": {{ "crashes": {crashes}, "unclear": {unclear} }} }}"#,
                about.len()
            );
            std::fs::write(running.join(format!("{name}.json")), note).unwrap();
        }
        let (devices, events, inbox) = devices_with(&home, drivers);
        let mut steamvr = SteamVr::new();
        // As the thread does.
        let mut obey = || {
            let choose = inbox.try_iter().any(|order| matches!(order, Order::Choose));
            devices.round(&daemon, choose, &mut steamvr, &events);
            choose
        };
        // The drivers' thread takes its time.
        let state = |name: &str| {
            let start = Instant::now();
            loop {
                let state = devices.host.drivers().into_iter().find(|driver| driver.name == name).unwrap().state;
                if !matches!(state, DriverState::Waiting | DriverState::Starting) || start.elapsed() > Duration::from_secs(20) {
                    return state;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        };

        devices.rescan();
        assert!(obey());
        let texts = ["crashing crashed twice while starting.", "OpenVRX closed several times while vanishing was starting."];
        assert_eq!(devices.left_out().iter().map(|driver| driver.text.as_str()).collect::<Vec<_>>(), texts);
        assert!(texts.iter().all(|text| daemon.problems().contains(&(*text).to_owned())), "{:?}", daemon.problems());
        assert_eq!([state("crashing"), state("vanishing")], [DriverState::Stopped; 2]);

        assert!(devices.try_again("unknown").is_err() && !obey());
        devices.try_again("crashing").unwrap();
        assert!(obey());
        assert_eq!([state("crashing"), state("vanishing")], [DriverState::Failed, DriverState::Stopped]);
        assert_eq!(devices.left_out().iter().map(|driver| driver.name.as_str()).collect::<Vec<_>>(), ["vanishing"]);
        assert!(!daemon.problems().iter().any(|text| text == texts[0]), "{:?}", daemon.problems());

        // It was on before, so its name isn't new.
        let mut on = RuntimeConfig::default();
        on.drivers.enabled.push("vanishing".into());
        let mut off = on.clone();
        off.drivers.disabled.push("vanishing".into());
        devices.apply_settings(&on, &off);
        assert!(obey());
        assert_eq!(devices.left_out().len(), 1);
        devices.apply_settings(&off, &on);
        assert!(obey());
        assert_eq!((state("vanishing"), devices.left_out()), (DriverState::Failed, Vec::new()));
        devices.host.shutdown();
        daemon.end();
    }

    fn runtime_beside_steamvr() {
        let home = openvrx_core::logging::runtime_dir();
        let daemon = runtime(&home);
        let drivers = home.join("test-drivers");
        install(&drivers, "kept", "\"alwaysActivate\": true, \"hmd_presence\": [\"28DE.FFFF\"]");
        install(&drivers, "broken", "\"alwaysActivate\": true");
        let (devices, events, _inbox) = devices_with(&home, drivers);

        let news = std::cell::RefCell::new((daemon.runtime.events().subscribe(), Vec::new()));
        // How often a driver was started in vain so far.
        let tries = |name: &str| {
            let (news, failed) = &mut *news.borrow_mut();
            failed.extend(std::iter::from_fn(|| news.try_recv().ok()).filter_map(|event| match event {
                RuntimeEvent::ProviderError { provider, .. } => Some(provider),
                _ => None,
            }));
            failed.iter().filter(|provider| *provider == name).count()
        };
        let rounds = |steamvr: &mut SteamVr, choose: bool, time: Duration, until: &dyn Fn() -> bool| {
            let start = Instant::now();
            devices.round(&daemon, choose, steamvr, &events);
            while start.elapsed() < time && !until() {
                std::thread::sleep(Duration::from_millis(20));
                devices.round(&daemon, false, steamvr, &events);
            }
            until()
        };
        let warned = || devices.problem(true).is_some_and(|text| text.starts_with("SteamVR is running and uses the headset."));
        let soon = STEAMVR_INTERVAL + Duration::from_secs(2);
        let mut steamvr = SteamVr::new();

        // Several that come and go between two looks, while drivers are
        // chosen because hardware was plugged in.  At first `kept` was never
        // tried before, later it has failed already.
        for time in 1..=3 {
            let server = Server::start(&home);
            steamvr.looked = Instant::now();
            assert!(rounds(&mut steamvr, true, soon, &|| tries("broken") == 2 * time - 1));
            assert_eq!(tries("kept"), time - 1);
            assert!(warned(), "{:?}", devices.problem(true));
            assert_eq!(devices.problem(false), None, "without a headset there is nothing to close it for");
            assert!(!steamvr.runs, "nobody has looked");
            drop(server);
            assert!(rounds(&mut steamvr, false, soon, &|| !warned() && tries("kept") == time), "{:?}", devices.host.drivers());
            // That was one try for each, and that's it.
            assert!(!rounds(&mut steamvr, false, 2 * soon, &|| tries("kept") > time || tries("broken") > 2 * time));
            assert!(!devices.waits_for_steamvr());
        }

        // One that stays is noticed without any order, and so is its end.
        let server = Server::start(&home);
        assert!(rounds(&mut steamvr, false, soon, &warned));
        assert!(!rounds(&mut steamvr, false, soon, &|| !warned()), "it stays as long as SteamVR does");
        drop(server);
        assert!(rounds(&mut steamvr, false, soon, &|| !warned()));
        devices.host.shutdown();
        daemon.end();
    }

    #[test]
    fn a_driver_that_runs_beside_steamvr_is_not_kept_out() {
        let choices = [DriverChoice { name: "mine".into(), run: false, reason: Reason::SteamVrRuns }];
        let status = |state| DriverStatus {
            name: "mine".into(),
            root: "mine".into(),
            source: openvrx_drivers::DriverSource::Own,
            resource_only: false,
            state,
            message: String::new(),
            interfaces: Vec::new(),
            refused_interfaces: Vec::new(),
            needs_restart: false,
            device_count: 0,
        };
        assert!(leaves_out_for_steamvr(&choices, &[status(DriverState::Stopped)]));
        // It was starting when SteamVR came up.
        assert!(!leaves_out_for_steamvr(&choices, &[status(DriverState::Running)]));
    }
}
