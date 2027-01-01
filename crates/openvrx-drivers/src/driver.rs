//! What the host knows about each installed driver, and about one run of it.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use openvrx_core::device::DeviceId;
use openvrx_core::properties::{PropertyStore, PropertyValue};
use openvrx_core::provider::ProviderContext;
use openvrx_core::time::Timestamp;

use crate::device::{look_again_at_headset, DriverDevice};
use crate::display::dirty;
use crate::find::{DriverPlaces, InstalledDriver};
use crate::interfaces::{HostObjects, PathRoot, PathValues};
use crate::marker::Markers;
use crate::openvr::numbers::{container, event, INVALID_DEVICE};
use crate::openvr::{Event, EventData};
use crate::settings::{SettingValue, Settings, SettingsError};
use crate::status::{DriverState, DriverStatus, HostEvent};
use crate::sync::{lock, read, write, Gate};

/// Events that wait for a driver that doesn't ask for them.  SteamVR keeps
/// as many.
const MOST_EVENTS: usize = 1024;
/// Lines of a driver's log that are kept for the user to read.
const KEPT_LINES: usize = 200;
/// Lines a second that a driver may write to OpenVRX's log.
const LINES_PER_SECOND: u32 = 100;
/// Different things that are logged once for a driver.
const MOST_COMPLAINTS: usize = 500;
/// What is told about a driver that isn't loaded.
pub(crate) const NOT_RUNNING: &str = "it isn't running";

/// The driver whose code the drivers' thread is in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Busy {
    pub driver: usize,
    /// The function, for messages.
    pub function: &'static str,
    pub since: Instant,
}

/// Everything the drivers of one host have in common.
pub(crate) struct Shared {
    pub places: DriverPlaces,
    /// OpenVRX's own folder for drivers' files.
    pub data: PathBuf,
    pub settings: Arc<Settings>,
    pub markers: Markers,
    /// Every installed driver.  The place in this list is the driver's
    /// number.
    pub drivers: Vec<Driver>,
    /// What drivers filed under names of their own (`IVRPaths`).
    pub path_values: PathValues,
    /// Held while a device is added: two drivers must not get the same
    /// serial number or index.
    pub adding: Mutex<()>,
    /// When the headset's display refreshed last, in nanoseconds.  0 until a
    /// driver says.
    pub last_vsync: Arc<AtomicU64>,
    /// OpenVRX is ending.
    pub exiting: AtomicBool,
    /// The user's IPD in place of the headset's.
    pub ipd: crate::ipd::IpdOverride,
    /// What trackers are worn for, in place of their drivers' kinds.
    pub roles: crate::roles::TrackerRoles,
    /// The hands of controllers that fit both.
    pub hands: crate::hands::Hands,
    /// The dead zone of thumbsticks.
    pub sticks: crate::stick::StickDeadZone,
    /// OpenVRX's tracking filters, for those who want them on drivers'
    /// devices.
    pub filters: crate::filters::DriverFilters,
    /// Lines up the base stations' room with the headset's.
    pub bridge: crate::bridge::Bridge,
    /// The identities of headsets' panels as hardware detection found them:
    /// serial number, if known, and panel.
    pub panels: Mutex<Vec<(Option<String>, openvrx_core::display::EdidId)>>,
    /// The numbers of the base stations' rooms that are set up, for
    /// [`crate::openhouse`], and the variables that were set for it.
    pub rooms: Mutex<Vec<u64>>,
    pub offered: Mutex<Vec<&'static str>>,
    /// Drivers' mailboxes, and OpenVRX's (`IVRMailbox`).
    pub mailboxes: Arc<crate::mailbox::Mailboxes>,
    /// Four sets of things that can be done, which drivers say and ask for
    /// through `IVRServerInternal`.  Steam Link's driver says those of its
    /// headset in the sets 2 and 3.
    pub capabilities: Mutex<[u64; 4]>,
    busy: Mutex<Option<Busy>>,
    events: Option<Mutex<Sender<HostEvent>>>,
}

impl Shared {
    pub fn new(
        places: DriverPlaces,
        data: PathBuf,
        settings: Settings,
        installed: Vec<InstalledDriver>,
        events: Option<Sender<HostEvent>>,
    ) -> Self {
        Self {
            places,
            settings: Arc::new(settings),
            markers: Markers::new(&data.join("running")),
            data,
            drivers: installed.into_iter().enumerate().map(|(number, installed)| Driver::new(number, installed)).collect(),
            path_values: PathValues::default(),
            adding: Mutex::new(()),
            last_vsync: Arc::default(),
            exiting: AtomicBool::new(false),
            ipd: crate::ipd::IpdOverride::default(),
            roles: crate::roles::TrackerRoles::default(),
            hands: crate::hands::Hands::default(),
            sticks: crate::stick::StickDeadZone::default(),
            filters: crate::filters::DriverFilters::default(),
            bridge: crate::bridge::Bridge::default(),
            panels: Mutex::default(),
            rooms: Mutex::default(),
            offered: Mutex::default(),
            mailboxes: Arc::default(),
            capabilities: Mutex::default(),
            busy: Mutex::new(None),
            events: events.map(Mutex::new),
        }
    }

    /// The driver with this name.
    pub fn driver(&self, name: &str) -> Option<&Driver> {
        self.drivers.iter().find(|driver| driver.installed.name.eq_ignore_ascii_case(name))
    }

    /// Whether a driver is enabled, as drivers are told.  One that runs is,
    /// whatever SteamVR's settings say: the user turned it on in OpenVRX.
    /// For the others the settings count and not whether they run, since
    /// drivers ask while they start, before others had their turn.
    pub fn is_enabled(&self, driver: &Driver) -> bool {
        driver.run().is_some() || self.settings.bool(&driver.installed.settings_section(), "enable").unwrap_or(true)
    }

    /// The device with this OpenVR index, if one of the drivers has it.
    pub fn device(&self, index: u32) -> Option<(&Driver, Arc<Run>, Arc<DriverDevice>)> {
        self.drivers.iter().find_map(|driver| {
            let run = driver.run()?;
            let device = run.device(index)?;
            Some((driver, run, device))
        })
    }

    /// Tell the program around the host.
    pub fn report(&self, event: HostEvent) {
        if let Some(events) = &self.events {
            // Fails when nobody listens any more, which is their choice.
            let _ = lock(events).send(event);
        }
    }

    /// The time on the drivers' clock, while one of them runs.
    pub fn now(&self) -> Option<openvrx_core::time::Timestamp> {
        self.drivers.iter().find_map(|driver| Some(driver.run()?.context.now()))
    }

    /// Run a driver's code on the drivers' thread.  If it doesn't come back,
    /// everybody who waits can be told which one is to blame.
    pub fn inside<R>(&self, driver: &Driver, function: &'static str, body: impl FnOnce() -> R) -> R {
        struct Leave<'a>(&'a Shared);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                *lock(&self.0.busy) = None;
            }
        }
        *lock(&self.busy) = Some(Busy { driver: driver.number, function, since: Instant::now() });
        let _leave = Leave(self);
        body()
    }

    /// Whose code the drivers' thread is in right now.
    pub fn busy(&self) -> Option<Busy> {
        *lock(&self.busy)
    }

    /// Change a setting, or forget it with `None`.  Every driver hears of it.
    pub fn change_setting(&self, section: &str, key: &str, value: Option<SettingValue>) -> Result<(), SettingsError> {
        let changed = match value {
            Some(value) => self.settings.set(section, key, &value)?,
            None => self.settings.remove(section, key)?,
        };
        if changed {
            self.setting_changed(section, key);
        }
        Ok(())
    }

    /// Forget every setting of a section.
    pub fn remove_section(&self, section: &str) -> Result<(), SettingsError> {
        self.settings.remove_section(section)?;
        self.setting_changed(section, "");
        Ok(())
    }

    fn setting_changed(&self, section: &str, key: &str) {
        if section == "steamvr" && matches!(key, "ipdOffset" | "preferredRefreshRate" | "") {
            look_again_at_headset(self, dirty::GEOMETRY);
        }
        if section.eq_ignore_ascii_case(crate::roles::SECTION) {
            self.roles.apply_all(self);
        }
        for driver in &self.drivers {
            if let Some(run) = driver.run() {
                driver.push_event(event::settings_changed(section), NO_DEVICE, EventData::default(), run.context.now());
            }
        }
    }

    /// Put an event into every running driver's queue.
    pub fn tell_drivers(&self, event: u32, device: u32, data: EventData, at: Timestamp) {
        for driver in &self.drivers {
            if driver.run().is_some() {
                driver.push_event(event, device, data, at);
            }
        }
    }
}

/// One start of a driver: what ends with it.
pub(crate) struct Run {
    /// The runtime the driver's devices go into.
    pub context: ProviderContext,
    /// Other threads pass it to call the driver's displays.
    pub gate: Arc<Gate>,
    devices: RwLock<Vec<Arc<DriverDevice>>>,
    waiting: Mutex<VecDeque<Arc<DriverDevice>>>,
    ending: AtomicBool,
}

impl Run {
    pub fn new(context: ProviderContext) -> Self {
        Self { context, gate: Arc::default(), devices: RwLock::default(), waiting: Mutex::default(), ending: AtomicBool::new(false) }
    }

    /// No devices may be added any more.  One that is being added just now
    /// gets in, so that it's taken out with the others.
    pub fn end(&self, shared: &Shared) {
        let _nobody_adds = lock(&shared.adding);
        self.ending.store(true, Ordering::SeqCst);
    }

    pub fn ending(&self) -> bool {
        self.ending.load(Ordering::SeqCst)
    }

    /// Take a new device, and activate it when the driver's thread gets to
    /// it.
    pub fn add(&self, device: Arc<DriverDevice>) {
        write(&self.devices).push(Arc::clone(&device));
        lock(&self.waiting).push_back(device);
    }

    /// The next device to activate.
    pub fn next_waiting(&self) -> Option<Arc<DriverDevice>> {
        lock(&self.waiting).pop_front()
    }

    /// The device with this OpenVR index.
    pub fn device(&self, index: u32) -> Option<Arc<DriverDevice>> {
        read(&self.devices).iter().find(|device| device.index == index).cloned()
    }

    /// The device with this id.
    pub fn device_by_id(&self, id: DeviceId) -> Option<Arc<DriverDevice>> {
        read(&self.devices).iter().find(|device| device.id == id).cloned()
    }

    /// Every device, in the order in which they were added.
    pub fn devices(&self) -> Vec<Arc<DriverDevice>> {
        read(&self.devices).clone()
    }

    pub fn device_count(&self) -> usize {
        read(&self.devices).len()
    }

    /// Forget a device.  Its entry in the registry goes too.
    pub fn remove(&self, shared: &Shared, device: &DriverDevice) {
        write(&self.devices).retain(|other| other.id != device.id);
        self.context.unregister_device(device.id);
        shared.path_values.forget(|root| *root == PathRoot::Device(device.id));
        shared.roles.forget(device.id);
        shared.hands.forget(device.id);
        shared.sticks.forget(device.id);
        shared.filters.forget(device.id);
        shared.bridge.forget(device.id);
    }
}

/// An event that waits for a driver.
#[derive(Debug, Clone, Copy)]
struct Queued {
    event: u32,
    device: u32,
    data: EventData,
    at: Timestamp,
}

/// What is told to the user about a driver.
#[derive(Debug)]
struct Status {
    state: DriverState,
    /// Counts the times the driver was put in line.
    ticket: u64,
    /// The state in words.
    text: String,
    /// What is wrong although the driver runs, by what it's about.
    problems: BTreeMap<String, String>,
    /// Interfaces the driver says it was built with.
    interfaces: Vec<String>,
    /// Interfaces it asked for in vain.
    refused: BTreeSet<String>,
    /// It was to start, but can't in this process any more.
    needs_restart: bool,
}

/// The lines a driver wrote.
#[derive(Debug, Default)]
struct Log {
    lines: VecDeque<String>,
    /// The second that is being counted, and how many lines it has.
    second: Option<Instant>,
    count: u32,
}

/// An installed driver.
pub(crate) struct Driver {
    /// Its place in the list of drivers, which its handle is made of.
    pub number: usize,
    pub installed: InstalledDriver,
    /// The driver's own property container.
    pub properties: RwLock<PropertyStore>,
    /// What OpenVRX gives to the driver's code.  Made when it's first
    /// loaded; it stays forever, because no driver can be made to forget a
    /// pointer.
    pub objects: OnceLock<&'static HostObjects>,
    /// It has asked for the poses of all devices in this run: its own may be
    /// made of them.
    pub reads_poses: AtomicBool,
    run: RwLock<Option<Arc<Run>>>,
    events: Mutex<VecDeque<Queued>>,
    status: Mutex<Status>,
    log: Mutex<Log>,
    complaints: Mutex<HashSet<String>>,
}

impl Driver {
    fn new(number: usize, installed: InstalledDriver) -> Self {
        Self {
            number,
            installed,
            properties: RwLock::default(),
            objects: OnceLock::new(),
            reads_poses: AtomicBool::new(false),
            run: RwLock::new(None),
            events: Mutex::default(),
            status: Mutex::new(Status {
                state: DriverState::Stopped,
                ticket: 0,
                text: NOT_RUNNING.into(),
                problems: BTreeMap::new(),
                interfaces: Vec::new(),
                refused: BTreeSet::new(),
                needs_restart: false,
            }),
            log: Mutex::default(),
            complaints: Mutex::default(),
        }
    }

    pub fn name(&self) -> &str {
        &self.installed.name
    }

    /// The handle the driver knows itself by, which is also its property
    /// container.
    pub fn handle(&self) -> u64 {
        container::of_driver(self.number)
    }

    /// What belongs to the driver while it's loaded.
    pub fn run(&self) -> Option<Arc<Run>> {
        read(&self.run).clone()
    }

    /// Begin a run, or end it with `None`.
    pub fn set_run(&self, run: Option<Arc<Run>>) {
        if run.is_some() {
            lock(&self.events).clear();
            lock(&self.complaints).clear();
            lock(&self.status).refused.clear();
            self.reads_poses.store(false, Ordering::Relaxed);
        }
        *write(&self.run) = run;
    }

    /// Forget what an earlier run left in the driver's container.
    pub fn clear_properties(&self, shared: &Shared) {
        *write(&self.properties) = PropertyStore::new();
        shared.path_values.forget(|root| *root == PathRoot::Driver(self.number));
    }

    /// A property of the driver itself.
    pub fn set_property(&self, property: u32, value: PropertyValue) {
        write(&self.properties).set(property, value);
    }

    /// Where the driver is in its life.
    pub fn state(&self) -> DriverState {
        lock(&self.status).state
    }

    /// The driver goes on to another part of its life.
    pub fn set_state(&self, shared: &Shared, state: DriverState, text: impl Into<String>) {
        self.go_on(shared, state, text.into(), false);
    }

    /// The driver couldn't be started, and can't before the whole runtime
    /// starts again.
    pub fn set_needs_restart(&self, shared: &Shared, text: String) {
        self.go_on(shared, DriverState::Failed, text, true);
    }

    fn go_on(&self, shared: &Shared, state: DriverState, text: String, needs_restart: bool) {
        {
            let mut status = lock(&self.status);
            if status.state == state && status.text == text && status.needs_restart == needs_restart {
                return;
            }
            status.state = state;
            status.text = text;
            status.needs_restart = needs_restart;
            status.problems.clear();
        }
        shared.report(HostEvent::StateChanged { driver: self.name().to_owned() });
    }

    /// Something doesn't work although the driver runs, or, with `None`, does
    /// again.  `about` tells one such thing from another.
    pub fn set_problem(&self, shared: &Shared, about: &str, problem: Option<String>) {
        {
            let mut status = lock(&self.status);
            if status.problems.get(about) == problem.as_ref() {
                return;
            }
            match &problem {
                Some(problem) => {
                    tracing::warn!(driver = self.name(), "{problem}");
                    status.problems.insert(about.to_owned(), problem.clone())
                }
                None => status.problems.remove(about),
            };
        }
        shared.report(HostEvent::StateChanged { driver: self.name().to_owned() });
    }

    /// Put the driver in line to be started.  Returns the ticket for it, or
    /// `None` if it's running or about to.
    pub fn line_up(&self, shared: &Shared) -> Option<u64> {
        let ticket = {
            let mut status = lock(&self.status);
            if !matches!(status.state, DriverState::Stopped | DriverState::Failed) {
                return None;
            }
            status.state = DriverState::Waiting;
            status.text = "it is waiting for other drivers to start".into();
            status.needs_restart = false;
            status.problems.clear();
            status.ticket += 1;
            status.ticket
        };
        shared.report(HostEvent::StateChanged { driver: self.name().to_owned() });
        Some(ticket)
    }

    /// It's the driver's turn.  Returns `false` if this ticket isn't good
    /// any more, because the driver was stopped in the meantime.
    pub fn take_turn(&self, shared: &Shared, ticket: u64) -> bool {
        {
            let mut status = lock(&self.status);
            if status.state != DriverState::Waiting || status.ticket != ticket {
                return false;
            }
            status.state = DriverState::Starting;
            status.text = "it is getting ready".into();
        }
        shared.report(HostEvent::StateChanged { driver: self.name().to_owned() });
        true
    }

    /// The driver isn't to be started after all.  Returns whether it was
    /// still waiting.
    pub fn leave_line(&self, shared: &Shared) -> bool {
        {
            let mut status = lock(&self.status);
            if status.state != DriverState::Waiting {
                return false;
            }
            status.state = DriverState::Stopped;
            status.text = NOT_RUNNING.into();
        }
        shared.report(HostEvent::StateChanged { driver: self.name().to_owned() });
        true
    }

    /// Why the driver isn't running, if nothing else is known about that.
    pub fn explain(&self, reason: &str) {
        let mut status = lock(&self.status);
        if status.state == DriverState::Stopped {
            status.text = format!("{NOT_RUNNING}: {reason}");
        }
    }

    pub fn set_interfaces(&self, interfaces: Vec<String>) {
        lock(&self.status).interfaces = interfaces;
    }

    /// The driver asked for an interface OpenVRX doesn't have.  It is logged
    /// at once: a driver that can't do without it crashes right after.
    pub fn refuse_interface(&self, name: &str) {
        let new = {
            let mut status = lock(&self.status);
            status.refused.len() < MOST_COMPLAINTS && status.refused.insert(name.to_owned())
        };
        if new {
            tracing::info!(driver = self.name(), interface = name, "a driver asks for an interface OpenVRX doesn't have");
        }
    }

    /// Everything there is to say about the driver.
    pub fn status(&self) -> DriverStatus {
        let device_count = self.run().map_or(0, |run| run.device_count());
        let status = lock(&self.status);
        let message = std::iter::once(&status.text).chain(status.problems.values()).map(String::as_str).collect::<Vec<_>>().join("; ");
        DriverStatus {
            name: self.installed.name.clone(),
            root: self.installed.root.clone(),
            source: self.installed.source,
            resource_only: self.installed.manifest.resource_only,
            state: status.state,
            message,
            interfaces: status.interfaces.clone(),
            refused_interfaces: status.refused.iter().cloned().collect(),
            needs_restart: status.needs_restart,
            device_count,
        }
    }

    /// Log once, as news, that the driver called a function, with what it
    /// was answered.  For functions that only some drivers use, so that the
    /// log shows how far such a driver got.
    pub fn first_call(&self, function: &str, answer: impl FnOnce() -> String) {
        let key = format!("first call of {function}");
        let new = {
            let mut complaints = lock(&self.complaints);
            complaints.len() < MOST_COMPLAINTS && complaints.insert(key)
        };
        if new {
            tracing::info!(driver = self.name(), function, "a driver called this for the first time: {}", answer());
        }
    }

    /// Something is wrong with what the driver does.  `about` tells one
    /// problem from another: each is logged once in a run, because most
    /// would come back a thousand times a second.
    pub fn complain(&self, about: &str, problem: impl FnOnce() -> String) {
        let new = {
            let mut complaints = lock(&self.complaints);
            !complaints.contains(about) && complaints.len() < MOST_COMPLAINTS && complaints.insert(about.to_owned())
        };
        if new {
            let problem = problem();
            tracing::warn!(driver = self.name(), "{about}: {problem} (logged once)");
        }
    }

    /// An event for the driver to fetch with `PollNextEvent`.
    pub fn push_event(&self, event: u32, device: u32, data: EventData, at: Timestamp) {
        let mut events = lock(&self.events);
        if events.len() >= MOST_EVENTS {
            events.pop_front();
        }
        events.push_back(Queued { event, device, data, at });
    }

    /// The oldest event that is still waiting.
    pub fn next_event(&self, now: Timestamp) -> Option<Event> {
        let queued = lock(&self.events).pop_front()?;
        Some(Event { event_type: queued.event, device: queued.device, age_seconds: now.diff_secs(queued.at).max(0.0) as f32, data: queued.data })
    }

    /// A line for the log.
    pub fn log_line(&self, line: &str) {
        let line = line.trim_end();
        if line.is_empty() {
            return;
        }
        let counted = {
            let mut log = lock(&self.log);
            if log.lines.len() >= KEPT_LINES {
                log.lines.pop_front();
            }
            log.lines.push_back(line.to_owned());
            if log.second.is_none_or(|second| second.elapsed() >= Duration::from_secs(1)) {
                (log.second, log.count) = (Some(Instant::now()), 0);
            }
            log.count += 1;
            log.count
        };
        if counted <= LINES_PER_SECOND {
            tracing::info!(target: "openvrx_drivers::log", driver = self.name(), "{line}");
        } else if counted == LINES_PER_SECOND + 1 {
            tracing::warn!(driver = self.name(), "a driver writes too much to the log; the rest of this second is left out");
        }
    }

    /// The last lines the driver wrote, the oldest first.
    pub fn recent_log(&self) -> Vec<String> {
        lock(&self.log).lines.iter().cloned().collect()
    }
}

/// The data of an event about a property: the container and the property.
pub(crate) fn property_event(index: u32, property: u32) -> EventData {
    EventData::default().with(0, &container::of_device(index).to_le_bytes()).with(8, &property.to_le_bytes())
}

/// The device index in events that aren't about a device.
pub(crate) const NO_DEVICE: u32 = INVALID_DEVICE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::{DriverManifest, DriverSource};

    fn driver() -> Driver {
        let installed =
            InstalledDriver { name: "mine".into(), root: PathBuf::from("mine"), manifest: DriverManifest::default(), source: DriverSource::Own };
        Driver::new(3, installed)
    }

    #[test]
    fn events_come_in_order_and_know_their_age() {
        let driver = driver();
        driver.push_event(100, 1, EventData::default(), Timestamp::from_ns(1_000_000_000));
        driver.push_event(111, 0, property_event(0, 2003), Timestamp::from_ns(2_000_000_000));
        let now = Timestamp::from_ns(2_500_000_000);
        let first = driver.next_event(now).unwrap();
        assert_eq!((first.event_type, first.device, first.age_seconds), (100, 1, 1.5));
        let second = driver.next_event(now).unwrap();
        assert_eq!(second.data.0[..8], 0x1_0000_0000u64.to_le_bytes());
        assert_eq!(second.data.0[8..12], 2003u32.to_le_bytes());
        assert!(driver.next_event(now).is_none());
    }

    #[test]
    fn a_driver_that_never_asks_doesnt_fill_the_memory() {
        let driver = driver();
        for number in 0..MOST_EVENTS as u32 + 5 {
            driver.push_event(number, NO_DEVICE, EventData::default(), Timestamp::ZERO);
        }
        assert_eq!(driver.next_event(Timestamp::ZERO).unwrap().event_type, 5);
        for number in 0..KEPT_LINES + 5 {
            driver.log_line(&format!("{number}\n"));
        }
        assert_eq!(driver.recent_log().len(), KEPT_LINES);
        assert_eq!(driver.recent_log()[0], "5");
    }

    #[test]
    fn every_problem_is_mentioned_once() {
        let driver = driver();
        let mut texts = 0;
        for _ in 0..3 {
            driver.complain("poses", || {
                texts += 1;
                "wrong".into()
            });
        }
        assert_eq!(texts, 1);
        driver.refuse_interface("IVRNothing_001");
        driver.refuse_interface("IVRNothing_001");
        assert_eq!(driver.status().refused_interfaces, ["IVRNothing_001"]);
    }
}
