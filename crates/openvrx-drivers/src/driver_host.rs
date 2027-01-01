//! What the program around the drivers uses: [`DriverHost`].

use std::ffi::CString;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openvrx_core::crash_report::CrashReport;
use openvrx_core::device::DeviceId;
use openvrx_core::error::OpenVrXError;
use openvrx_core::provider::{DeviceProvider, ProviderContext};
use openvrx_core::Runtime;

use crate::bridge::{BridgeRefusal, BridgeSettings, BridgeStatus};
use crate::driver::{Driver, Shared};
use crate::find::{find_drivers, DriverPlaces, InstalledDriver};
use crate::library;
use crate::marker::{LeftOut, Note, Verdict};
use crate::provider::DriverProvider;
use crate::select::{self, DriverChoice, Facts, Reason, Rules, Situation};
use crate::settings::{SettingValue, Settings, SettingsError};
use crate::status::{DriverState, DriverStatus, HostEvent};
use crate::sync::lock;
use crate::thread::{not_running_because, DriversThread};

/// How long whoever stops a driver waits for it.
const STOP_PATIENCE: Duration = Duration::from_secs(10);
/// How long whoever ends OpenVRX waits for all drivers.
const SHUTDOWN_PATIENCE: Duration = Duration::from_secs(15);
/// How long whoever asks a driver something waits for the answer.
const ANSWER_PATIENCE: Duration = Duration::from_secs(5);
/// A call into a driver that takes longer than this is mentioned in its
/// status.
const SLOW: Duration = Duration::from_secs(3);
/// One that takes this long won't come back.  No driver that works needs as
/// long to start.
const HANGS: Duration = Duration::from_secs(20);

/// What a [`DriverHost`] needs to know.
#[derive(Debug)]
pub struct HostOptions {
    /// Where drivers are looked for.
    pub places: DriverPlaces,
    /// The folder for everything the host writes: the settings
    /// (`drivers.vrsettings`), a folder for each driver's own files in
    /// `config`, and notes about the drivers that are just starting in
    /// `running`.
    pub data_dir: PathBuf,
    /// Where the host tells what concerns the program around it.
    pub events: Option<Sender<HostEvent>>,
    /// What earlier runs of the program wrote down when they crashed.  It
    /// tells whether that was a driver's fault.
    pub crashes: Vec<CrashReport>,
}

impl HostOptions {
    /// The drivers of SteamVR and of OpenVRX, and OpenVRX's usual folders.
    pub fn discover() -> Self {
        Self {
            places: DriverPlaces::discover(),
            data_dir: openvrx_core::logging::runtime_dir().join("driver-data"),
            events: None,
            crashes: CrashReport::kept(),
        }
    }
}

/// Why something couldn't be done with a driver.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DriverError {
    /// There is no such driver.
    #[error("no driver with the name `{0}` is installed")]
    Unknown(String),
    /// It can't be loaded, at least not now.
    #[error("the driver `{driver}` can't be loaded: {reason}")]
    NotLoadable {
        /// The driver.
        driver: String,
        /// Why.
        reason: Reason,
    },
    /// It's running already.
    #[error("the driver `{0}` is running already")]
    Running(String),
    /// A setting can't be changed.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// The host's folder can't be used.
    #[error("the folder {path} for drivers' files can't be used: {problem}")]
    Folder {
        /// The folder.
        path: PathBuf,
        /// What went wrong.
        problem: String,
    },
    /// The system didn't give the drivers a thread.
    #[error("the thread for drivers can't be started: {0}")]
    Thread(String),
    /// No running driver has this device.
    #[error("no running driver has the device {0:?}")]
    NoSuchDevice(DeviceId),
    /// A driver was asked something and didn't answer.
    #[error("the driver doesn't answer")]
    NoAnswer,
    /// The host was shut down.
    #[error("the drivers were shut down")]
    ShutDown,
}

impl From<DriverError> for OpenVrXError {
    fn from(error: DriverError) -> Self {
        let message = error.to_string();
        match error {
            DriverError::NotLoadable { driver, reason } => Self::DriverLoad { driver, message: reason.to_string() },
            DriverError::Unknown(driver) => Self::DriverLoad { driver, message: "it isn't installed".into() },
            DriverError::Running(_) => Self::InvalidState { actual: "running".into(), expected: "stopped".into() },
            DriverError::ShutDown => Self::InvalidState { actual: "shut down".into(), expected: "running".into() },
            DriverError::Settings(_) => Self::Config(message),
            DriverError::Folder { .. } | DriverError::Thread(_) => Self::Io(message),
            DriverError::NoSuchDevice(id) => Self::DeviceNotFound(format!("{id:?}")),
            DriverError::NoAnswer => Self::Hardware { provider: "drivers".into(), message },
        }
    }
}

/// Runs SteamVR's drivers.  A program has one for all of them.
///
/// ```no_run
/// use openvrx_drivers::{DriverHost, HostOptions, Situation};
/// # let (runtime, report) = (openvrx_core::Runtime::new(), openvrx_core::hardware::HardwareReport::default());
/// let host = DriverHost::new(HostOptions::discover())?;
/// // At the start, and whenever the hardware or the user's choice has
/// // changed.  `report` is what hardware detection found.
/// host.update(&runtime, &Situation { hardware: report.items, ..Situation::default() });
/// // … and in the end, before the runtime:
/// host.shutdown();
/// # Ok::<(), openvrx_drivers::DriverError>(())
/// ```
pub struct DriverHost {
    shared: Arc<Shared>,
    thread: DriversThread,
    /// Held during an [`update`](DriverHost::update), so that two can't
    /// start the same driver.
    updating: Mutex<()>,
}

impl DriverHost {
    /// Look for installed drivers, read the settings and start the drivers'
    /// thread.  No driver is loaded yet.
    ///
    /// Drivers that are installed later are found by the next host.
    pub fn new(options: HostOptions) -> Result<Arc<Self>, DriverError> {
        let HostOptions { places, data_dir, events, crashes } = options;
        let folder = |error: std::io::Error| DriverError::Folder { path: data_dir.clone(), problem: error.to_string() };
        // Drivers get paths in it, and have ideas of their own about the
        // current folder.
        let data_dir = std::path::absolute(&data_dir).map_err(folder)?;
        std::fs::create_dir_all(&data_dir).map_err(folder)?;
        let installed = find_drivers(&places);
        let settings = Settings::load(&places, &installed, &data_dir.join("drivers.vrsettings"));
        if let Some(programs) = places.steamvr_programs().filter(|path| path.is_dir()) {
            library::search_also_in(&programs);
        }
        let shared = Arc::new(Shared::new(places, data_dir, settings, installed, events));
        look_at_markers(&shared, &crashes);
        let thread = DriversThread::spawn(Arc::clone(&shared)).map_err(|error| DriverError::Thread(error.to_string()))?;
        Ok(Arc::new(Self { shared, thread, updating: Mutex::new(()) }))
    }

    /// What is installed.  Hardware detection wants to know that too, to
    /// tell which driver something needs.
    pub fn installed(&self) -> impl Iterator<Item = &InstalledDriver> {
        self.shared.drivers.iter().map(|driver| &driver.installed)
    }

    /// How every installed driver is doing.
    pub fn drivers(&self) -> Vec<DriverStatus> {
        let busy = self.shared.busy().filter(|busy| busy.since.elapsed() >= SLOW);
        let status = |driver: &Driver| {
            let mut status = driver.status();
            if let Some(busy) = busy.filter(|busy| busy.driver == driver.number) {
                let seconds = busy.since.elapsed().as_secs();
                status.message += &format!("; it has been in {} for {seconds} seconds, and the other drivers wait for it", busy.function);
            }
            status
        };
        self.shared.drivers.iter().map(status).collect()
    }

    /// Tell which rooms of base stations have a play area, by their numbers
    /// (`Prop_CurrentUniverseId_Uint64`).  openhouse's driver starts in one of
    /// them if it can.  It counts for drivers that start later.
    pub fn note_rooms(&self, numbers: Vec<u64>) {
        *lock(&self.shared.rooms) = numbers;
    }

    /// Remember the panels hardware detection found, for headsets whose
    /// drivers don't say which display is theirs.  [`DriverHost::update`]
    /// does it too.
    pub fn note_panels(&self, hardware: &[openvrx_core::hardware::HardwareItem]) {
        let panels: Vec<_> = hardware
            .iter()
            .filter(|item| item.kind == openvrx_core::hardware::HardwareKind::Headset)
            .filter_map(|item| Some((item.serial.clone(), item.display?)))
            .collect();
        let changed = {
            let mut known = lock(&self.shared.panels);
            let changed = *known != panels;
            *known = panels;
            changed
        };
        if changed {
            crate::device::look_again_at_headset(&self.shared, crate::display::dirty::GEOMETRY);
        }
    }

    /// Start the drivers that should run and don't, in the right order, and
    /// stop the ones that were turned off.  One that couldn't start before
    /// gets another try.  One that runs goes on when its hardware is gone,
    /// which may be back in a moment, and when SteamVR was started after it:
    /// whoever has the hardware keeps it.
    ///
    /// Drivers get ready after this has returned; stopping one can take some
    /// seconds.  Returns the same as [`choose`](DriverHost::choose),
    /// except for a driver that can't run any more a moment later: that one's
    /// choice says why.
    ///
    /// It has to be called again when SteamVR has ended while a choice says
    /// [`Reason::SteamVrRuns`] or
    /// [`kept_out_by_steamvr`](DriverHost::kept_out_by_steamvr) does.
    pub fn update(self: &Arc<Self>, runtime: &Runtime, situation: &Situation) -> Vec<DriverChoice> {
        let _one_at_a_time = lock(&self.updating);
        self.note_panels(&situation.hardware);
        let mut choices = self.choose(situation);
        for choice in &mut choices {
            let Some(driver) = self.shared.driver(&choice.name) else { continue };
            let turned_off = matches!(choice.reason, Reason::TurnedOff | Reason::TurnedOffInSteamVr);
            // One that was refused at its start is there, but stopped.
            let try_again = choice.run && matches!(driver.state(), DriverState::Failed | DriverState::Stopped);
            let mut is_there = runtime.providers().iter().any(|provider| provider.provider_id() == driver.name());
            if is_there && (turned_off || try_again) {
                runtime.remove_provider(driver.name());
                is_there = false;
            }
            if !choice.run {
                // `choose` has said so too, but this one may have been running
                // then.
                driver.explain(&choice.reason.to_string());
            } else if !is_there {
                match self.provider(driver.name()) {
                    Ok(provider) => runtime.add_provider(provider),
                    // Something has changed within this moment.
                    Err(error) => {
                        tracing::warn!("{error}");
                        if let DriverError::NotLoadable { reason, .. } = error {
                            driver.explain(&reason.to_string());
                            (choice.run, choice.reason) = (false, reason);
                        }
                    }
                }
            }
        }
        choices
    }

    /// Whether a driver isn't running only because SteamVR was when it was to
    /// start.  That can also happen after [`update`](DriverHost::update) chose
    /// it, while it waited for its turn.  Once SteamVR has ended, the next
    /// `update` starts it, or finds another reason why it doesn't run.
    pub fn kept_out_by_steamvr(&self) -> bool {
        let text = not_running_because(&Reason::SteamVrRuns);
        self.shared.drivers.iter().map(Driver::status).any(|status| status.state == DriverState::Stopped && status.message == text)
    }

    /// Decide which drivers should run.  Those come first, in the order in
    /// which they should be started.  Nothing is started by this.
    pub fn choose(&self, situation: &Situation) -> Vec<DriverChoice> {
        let settings = &self.shared.settings;
        let facts = |driver: &Driver| {
            let section = driver.installed.settings_section();
            let enabled = settings.bool(&section, "enable").unwrap_or(true);
            Facts {
                enabled,
                enabled_by_user: enabled && settings.is_changed(&section, "enable"),
                blocked: settings.bool(&section, "blocked_by_safe_mode").unwrap_or(false),
                priority: settings.int32(&section, "loadPriority").unwrap_or(0),
                left_out: self.left_out(driver),
                library: driver.installed.library().is_file(),
                running: driver.run().is_some(),
            }
        };
        let drivers: Vec<_> = self.shared.drivers.iter().map(|driver| (&driver.installed, facts(driver))).collect();
        let rules = Rules {
            steamvr_runs: select::steamvr_runs(),
            several: settings.bool("steamvr", "activateMultipleDrivers").unwrap_or(false),
            forced: settings.string("steamvr", "forcedDriver").unwrap_or_default(),
            used_last: settings.string(crate::device::LAST_KNOWN, "ActualHMDDriver").unwrap_or_default(),
        };
        let choices = select::choose(&drivers, situation, &rules);
        for choice in choices.iter().filter(|choice| !choice.run) {
            if let Some(driver) = self.shared.driver(&choice.name) {
                driver.explain(&choice.reason.to_string());
            }
        }
        choices
    }

    /// A driver as a provider for `Runtime::add_provider`.  Its id is the
    /// driver's name.  The driver is loaded when the provider is started, and
    /// unloaded when it's stopped.
    ///
    /// Whether the driver can run is checked here and again at the start: it
    /// can't if it only has resources, if its library is missing, if it took
    /// OpenVRX down several times (see [`DriverHost::allow_again`]), or while
    /// SteamVR uses the same hardware.
    pub fn provider(self: &Arc<Self>, name: &str) -> Result<Arc<dyn DeviceProvider>, DriverError> {
        let driver = self.find(name)?;
        self.check(driver)?;
        Ok(Arc::new(DriverProvider::new(Arc::clone(self), driver.number)))
    }

    /// Give a driver another chance that took OpenVRX down several times.
    pub fn allow_again(&self, name: &str) -> Result<(), DriverError> {
        let driver = self.find(name)?;
        let problem = |error: std::io::Error| DriverError::Folder { path: self.shared.data.clone(), problem: error.to_string() };
        self.shared.markers.forgive(driver.name()).map_err(problem)?;
        driver.explain("it may be started again");
        Ok(())
    }

    /// A setting as drivers see it: OpenVRX's value, SteamVR's, or the
    /// default.
    ///
    /// In the section `trackers`, which has the roles of trackers, a key
    /// without a slash at the start is the serial number of a tracker that
    /// is in use: it stands for the name SteamVR keeps that tracker's role
    /// under (see [`TrackerRole`](crate::TrackerRole)).  The same holds for
    /// [`set_setting`](DriverHost::set_setting) and
    /// [`remove_setting`](DriverHost::remove_setting).
    pub fn setting(&self, section: &str, key: &str) -> Option<SettingValue> {
        let key = self.key(section, key).ok()?;
        self.shared.settings.get(section, &key)
    }

    /// Change a setting.  Running drivers are told.  It's saved within a
    /// second or so in OpenVRX's own file, never in SteamVR's.
    pub fn set_setting(&self, section: &str, key: &str, value: SettingValue) -> Result<(), DriverError> {
        let key = self.key(section, key)?;
        Ok(self.shared.change_setting(section, &key, Some(value))?)
    }

    /// The name a setting has in the files: in the section `trackers` a
    /// tracker's serial number stands for its name there.
    fn key(&self, section: &str, key: &str) -> Result<String, DriverError> {
        if !section.eq_ignore_ascii_case(crate::roles::SECTION) || key.starts_with('/') {
            return Ok(key.to_owned());
        }
        self.shared.roles.key_of(&self.shared, key).ok_or_else(|| {
            DriverError::Settings(SettingsError::NotAllowed(format!("no tracker with the serial number `{key}` is in use")))
        })
    }

    /// Have thumbsticks rest within `radius` of their middle, from 0 for
    /// none to 0.9; see the module `stick`.  Works at once for every stick of
    /// every driver, also for those that are held still.
    pub fn set_stick_deadzone(&self, radius: f32) {
        self.shared.sticks.set(&self.shared, radius);
    }

    /// Run the poses of drivers' headsets, controllers and trackers through
    /// the tracking filters the user chose for each of them.  Those without
    /// one are used exactly as their drivers report them.  Works from the next
    /// pose on, for devices that come later too.
    pub fn set_tracking_filters(&self, config: &openvrx_tracking::TrackingConfig) {
        self.shared.filters.set(config);
    }

    /// What the tracking filter of a driver's device measured, while it has
    /// one.
    pub(crate) fn tracking_quality(&self, id: DeviceId) -> Option<openvrx_core::device::TrackingQualityInfo> {
        self.shared.filters.quality(id)
    }

    /// Line up the base stations' room with the headset's by a lighthouse
    /// device that is fixed to the headset, or don't.  Works from the next
    /// pose on.  How the device is fixed is found out while the user moves,
    /// beginning with the calibration in the settings if there is one, and
    /// gets better all the time: [`HostEvent::BridgeCalibrated`] says so.
    pub fn set_bridge(&self, settings: BridgeSettings) {
        self.shared.bridge.set(&self.shared, settings);
    }

    /// Why [`set_bridge`](Self::set_bridge) would do nothing: a driver that
    /// does the same runs.
    pub fn bridge_refusal(&self) -> Option<BridgeRefusal> {
        self.shared.bridge.refusal(&self.shared)
    }

    /// Turn it on with this device, and find out anew how that is fixed to
    /// the headset.  Until that is known, what was known before is used;
    /// [`bridge_status`](Self::bridge_status) tells how it goes.
    pub fn calibrate_bridge(&self, serial: &str) -> Result<(), BridgeRefusal> {
        self.shared.bridge.calibrate(&self.shared, serial)
    }

    /// Give up finding that out, and go on with what was known before.
    /// Without that it is turned off.
    pub fn cancel_bridge_calibration(&self) {
        self.shared.bridge.cancel(&self.shared);
    }

    /// What the bridge between the rooms does.
    pub fn bridge_status(&self) -> BridgeStatus {
        self.shared.bridge.status(&self.shared)
    }

    /// Draw the headset's eyes `metres` apart, in place of what the headset
    /// reports, or with `None` at the headset's own distance again.  Works
    /// at once, also before the headset is there.  Programs read the new
    /// distance as the headset's IPD and hear that it changed.
    pub fn set_ipd_override(&self, metres: Option<f32>) {
        self.shared.ipd.set(&self.shared, metres);
    }

    /// The headset's own distance between the lenses in metres, as its
    /// driver reports it, also while [`set_ipd_override`](Self::set_ipd_override)
    /// stands in for it.  `None` without a headset of a driver.
    pub fn headset_ipd(&self) -> Option<f32> {
        self.shared.device(crate::ipd::HEADSET).filter(|(_, _, device)| device.class == openvrx_core::device::DeviceClass::HeadMountedDisplay)?;
        self.shared.ipd.headset()
    }

    /// Go back to a setting's default.
    pub fn remove_setting(&self, section: &str, key: &str) -> Result<(), DriverError> {
        let key = self.key(section, key)?;
        Ok(self.shared.change_setting(section, &key, None)?)
    }

    /// The last lines a driver wrote to its log, the oldest first.
    pub fn recent_log(&self, name: &str) -> Result<Vec<String>, DriverError> {
        Ok(self.find(name)?.recent_log())
    }

    /// Have a device turn itself off, as the user does in SteamVR's menu.
    /// What happens is up to its driver.
    pub fn turn_off(&self, device: DeviceId) -> Result<(), DriverError> {
        self.has_device(device)?;
        if !self.thread.sleep(device) {
            return Err(DriverError::ShutDown);
        }
        Ok(())
    }

    /// Send a device's driver a request in a language of its own, and wait
    /// for the answer.  Not to be called from a driver's thread.
    pub fn debug_request(&self, device: DeviceId, request: &str) -> Result<String, DriverError> {
        self.has_device(device)?;
        // What comes after a zero would be lost anyway.
        let request = CString::new(request.split('\0').next().unwrap_or_default()).unwrap_or_default();
        self.thread.ask(device, request, ANSWER_PATIENCE).ok_or(DriverError::NoAnswer)
    }

    /// The mailboxes drivers and OpenVRX send each other messages through,
    /// as in SteamVR (`IVRMailbox`).  Valve's `lighthouse` driver pairs
    /// devices with its wireless receivers through one.
    pub fn mailboxes(&self) -> Arc<crate::mailbox::Mailboxes> {
        Arc::clone(&self.shared.mailboxes)
    }

    /// Somebody wants OpenVRX to end.  If the system or the user doesn't wait
    /// until it has, that isn't the fault of a driver that is just starting,
    /// unless that takes far too long already.
    pub fn note_ending(&self) {
        let hanging = self.shared.busy().filter(|busy| busy.since.elapsed() >= HANGS).map(|busy| self.driver(busy.driver).name());
        let drivers = self.shared.drivers.iter().map(Driver::name);
        if let Err(error) = self.shared.markers.note_ending(drivers, hanging) {
            tracing::warn!(%error, "if OpenVRX is ended by force now, the next start may blame a driver for it");
        }
    }

    /// OpenVRX waits no longer for its end and does without it.  If a driver
    /// holds it up that hasn't started yet, that counts as a failed start.
    pub fn note_forced_end(&self) {
        let Some(busy) = self.shared.busy() else { return };
        let driver = self.driver(busy.driver).name();
        if let Err(error) = self.shared.markers.note_hanging(driver) {
            tracing::warn!(driver, %error, "the next start won't know that this driver hung");
        }
    }

    /// Stop all drivers, the last one that was started first, and end their
    /// thread.  Drivers may turn their devices off.  To be called before the runtime is shut down,
    /// which would stop them one by one.  Nothing can be started afterwards.
    pub fn shutdown(&self) {
        self.end(false);
    }

    /// The same when OpenVRX is about to start again: the devices stay on.
    pub fn shutdown_to_restart(&self) {
        self.end(true);
    }

    fn end(&self, restart: bool) {
        if !self.thread.shutdown(restart, SHUTDOWN_PATIENCE) {
            tracing::error!("the drivers haven't ended after {} seconds{}", SHUTDOWN_PATIENCE.as_secs(), self.culprit());
        }
    }

    pub(crate) fn driver(&self, number: usize) -> &Driver {
        &self.shared.drivers[number]
    }

    pub(crate) fn start(&self, number: usize, context: &ProviderContext) -> Result<(), DriverError> {
        if self.shared.exiting.load(Ordering::SeqCst) {
            return Err(DriverError::ShutDown);
        }
        let driver = self.driver(number);
        if let Err(error) = self.check(driver) {
            let steamvr_runs = matches!(error, DriverError::NotLoadable { reason: Reason::SteamVrRuns, .. });
            // In line it can't be started by anybody else meanwhile.  One that
            // runs isn't let in.
            if steamvr_runs && driver.line_up(&self.shared).is_some() {
                driver.set_state(&self.shared, DriverState::Stopped, not_running_because(&Reason::SteamVrRuns));
            }
            return Err(error);
        }
        let ticket = driver.line_up(&self.shared).ok_or_else(|| DriverError::Running(driver.name().to_owned()))?;
        if !self.thread.start(number, ticket, context.clone()) {
            driver.leave_line(&self.shared);
            return Err(DriverError::ShutDown);
        }
        Ok(())
    }

    pub(crate) fn stop(&self, number: usize) {
        let driver = self.driver(number);
        if driver.leave_line(&self.shared) || matches!(driver.state(), DriverState::Stopped | DriverState::Failed) {
            return;
        }
        if !self.thread.stop(number, STOP_PATIENCE) {
            let seconds = STOP_PATIENCE.as_secs();
            tracing::error!(driver = driver.name(), "the driver hasn't stopped after {seconds} seconds{}", self.culprit());
        }
    }

    /// Who holds up the drivers' thread, for a message.
    fn culprit(&self) -> String {
        let Some(busy) = self.shared.busy() else {
            return String::new();
        };
        format!(": `{}` has been in {} for {} seconds", self.driver(busy.driver).name(), busy.function, busy.since.elapsed().as_secs())
    }

    fn find(&self, name: &str) -> Result<&Driver, DriverError> {
        self.shared.driver(name).ok_or_else(|| DriverError::Unknown(name.to_owned()))
    }

    fn has_device(&self, device: DeviceId) -> Result<(), DriverError> {
        let has = |driver: &Driver| driver.run().is_some_and(|run| run.device_by_id(device).is_some());
        self.shared.drivers.iter().any(has).then_some(()).ok_or(DriverError::NoSuchDevice(device))
    }

    /// Why a driver isn't started any more, if its last starts went wrong.
    fn left_out(&self, driver: &Driver) -> Option<Reason> {
        left_out(&self.shared, driver)
    }

    /// Whether a driver can be loaded.  Whether it should be is a question
    /// for [`DriverHost::choose`].
    fn check(&self, driver: &Driver) -> Result<(), DriverError> {
        let installed = &driver.installed;
        let reason = if installed.manifest.resource_only {
            Reason::ResourceOnly
        } else if let Some(reason) = self.left_out(driver) {
            reason
        } else if !installed.library().is_file() {
            Reason::LibraryMissing(installed.library())
        } else if select::needs_hardware(installed) && select::steamvr_runs() {
            Reason::SteamVrRuns
        } else {
            return Ok(());
        };
        Err(DriverError::NotLoadable { driver: driver.name().to_owned(), reason })
    }
}

impl Drop for DriverHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn left_out(shared: &Shared, driver: &Driver) -> Option<Reason> {
    let left_out = shared.markers.left_out(driver.name(), &driver.installed.library())?;
    Some(match left_out {
        LeftOut::Crashed => Reason::Crashed,
        LeftOut::Unclear => Reason::NeverStarted,
    })
}

/// See what the last process left behind, and count it against the drivers
/// whose fault it was that OpenVRX ended, or may have been.
fn look_at_markers(shared: &Shared, crashes: &[CrashReport]) {
    let left_by = |driver| Some((driver, shared.markers.left(Driver::name(driver))?));
    let left: Vec<(&Driver, Note)> = shared.drivers.iter().filter_map(left_by).collect();
    for (driver, note) in &left {
        let (name, library) = (driver.name(), driver.installed.library());
        let done = if !note.is_about(&library) {
            tracing::info!(driver = name, "how this driver started before is forgotten: it or OpenVRX is another version since");
            shared.markers.clear(name)
        } else if note.judged {
            Ok(())
        } else {
            let mut failures = note.failures;
            match note.verdict(&library, left.iter().map(|(_, note)| note), crashes) {
                Verdict::Crashed => {
                    failures.crashes += 1;
                    tracing::error!(driver = name, times = failures.crashes, "this driver crashed while it was starting");
                }
                Verdict::Unclear => {
                    failures.unclear += 1;
                    tracing::warn!(driver = name, times = failures.unclear, "OpenVRX ended while this driver was starting; nobody knows why");
                }
                Verdict::SomethingElse => {
                    tracing::info!(driver = name, "OpenVRX crashed while this driver was starting, but not in this driver")
                }
                Verdict::WasToEnd => tracing::info!(driver = name, "OpenVRX was to end while this driver was starting"),
                Verdict::OtherStarted => {
                    tracing::info!(driver = name, "OpenVRX ended soon after this driver had started, but another one was starting then")
                }
                // It worked until then, so it's no reason to do without it.
                Verdict::Stopping => tracing::warn!(driver = name, "OpenVRX ended while this driver was being stopped"),
            }
            shared.markers.judge(note, failures)
        };
        if let Err(error) = done {
            tracing::warn!(driver = name, %error, "this will be reported again");
        }
        if let Some(reason) = left_out(shared, driver) {
            tracing::error!(driver = name, "{reason}; it's left out until somebody allows it again, or it or OpenVRX is updated");
            driver.explain(&reason.to_string());
        }
    }
}
