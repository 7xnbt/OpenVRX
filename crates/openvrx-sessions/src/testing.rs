//! A whole runtime inside a test program.
//!
//! [`TestRuntime`] serves real programs over the real pipe and shared memory.
//! Only the ends are made up: its headset and controllers do what the test
//! tells them, and its compositor shows nothing.  The runtime the user may be
//! running is neither disturbed nor found, because everything gets another
//! name ([`INSTANCE_VARIABLE`]).
//!
//! On Linux its compositor hands out tickets and takes frames, but no textures:
//! there are none yet.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_compositor::api::{ApiError, CompositorApi};
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_compositor::headless::HeadlessCompositor;
use openvrx_config::RuntimeConfig;
use openvrx_core::components::{ComponentKind, HapticEvent};
use openvrx_core::device::{DeviceClass, DeviceDescriptor, DeviceId, DeviceSnapshot, Handedness};
use openvrx_core::error::OpenResult;
use openvrx_core::pose::Pose;
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::provider::{DeviceProvider, ProviderContext, ProviderInfo};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::runtime::{Runtime, RuntimeState};
use openvrx_ipc::protocol::{endpoint, BenchmarkLine, Endpoint, INSTANCE_VARIABLE};
use openvrx_ipc::room::RoomStatus;
use openvrx_ipc::server::{serve, ClientIdentity, ServerHub, Service};
use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse, InstalledDriver, RegisteredApplication, SettingValue};
use openvrx_ipc::status::{ApplicationEntry, CompositorStatus, SessionSummary};
use openvrx_ipc::tools::{HeadsetTrackerState, HeadsetTrackerStatus, ToolRequest, ToolResponse};
use openvrx_room_setup::{RoomSetup, SetupPlace, Turns};
use openvrx_sim::SimulatedDisplay;

use crate::{lock, Host, HostResult, SessionManager};

/// The headset's index.
pub const HEADSET: u32 = 0;
/// The left controller's index.
pub const LEFT: u32 = 1;
/// The right controller's index.
pub const RIGHT: u32 = 2;

const PROVIDER: &str = "test";

/// Everything a controller like the Index ones has.
const CONTROLLER: &[(&str, ComponentKind)] = &[
    ("/input/system/click", ComponentKind::Boolean),
    ("/input/system/touch", ComponentKind::Boolean),
    ("/input/trigger/click", ComponentKind::Boolean),
    ("/input/trigger/touch", ComponentKind::Boolean),
    ("/input/trigger/value", ComponentKind::ScalarOneSided),
    ("/input/trackpad/x", ComponentKind::ScalarTwoSided),
    ("/input/trackpad/y", ComponentKind::ScalarTwoSided),
    ("/input/trackpad/touch", ComponentKind::Boolean),
    ("/input/trackpad/force", ComponentKind::ScalarOneSided),
    ("/input/grip/touch", ComponentKind::Boolean),
    ("/input/grip/force", ComponentKind::ScalarOneSided),
    ("/input/grip/value", ComponentKind::ScalarOneSided),
    ("/input/thumbstick/click", ComponentKind::Boolean),
    ("/input/thumbstick/touch", ComponentKind::Boolean),
    ("/input/thumbstick/x", ComponentKind::ScalarTwoSided),
    ("/input/thumbstick/y", ComponentKind::ScalarTwoSided),
    ("/input/a/click", ComponentKind::Boolean),
    ("/input/a/touch", ComponentKind::Boolean),
    ("/input/b/click", ComponentKind::Boolean),
    ("/input/b/touch", ComponentKind::Boolean),
    ("/pose/raw", ComponentKind::Pose),
    ("/pose/tip", ComponentKind::Pose),
    ("/output/haptic", ComponentKind::Haptic),
];

/// A vibration somebody asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vibration {
    /// Index of the device.
    pub device: u32,
    /// Component, if one was named.
    pub component: Option<u32>,
    /// The vibration.
    pub event: HapticEvent,
}

/// The "driver" of the made-up devices.
struct TestDevices {
    display: Arc<SimulatedDisplay>,
    sticks: bool,
    context: Mutex<Option<ProviderContext>>,
    devices: Mutex<HashMap<u32, Arc<DeviceEntry>>>,
    vibrations: Mutex<Vec<Vibration>>,
}

impl ProviderInfo for TestDevices {
    fn provider_id(&self) -> &str {
        PROVIDER
    }
    fn display_name(&self) -> &str {
        "Test devices"
    }
    fn version(&self) -> (u16, u16, u16) {
        (1, 0, 0)
    }
    fn is_simulation(&self) -> bool {
        true
    }
}

impl TestDevices {
    fn add(&self, context: &ProviderContext, serial: &str, class: DeviceClass, handedness: Option<Handedness>) -> OpenResult<()> {
        let descriptor = DeviceDescriptor {
            id: DeviceId::INVALID,
            class,
            serial: serial.into(),
            model: if class == DeviceClass::HeadMountedDisplay { "Test headset" } else { "Test controller" }.into(),
            manufacturer: "OpenVRX".into(),
            tracking_system: PROVIDER.into(),
            provider: PROVIDER.into(),
            firmware: "1".into(),
            interfaces: vec![],
            autospawn: true,
            handedness,
            appearance: Default::default(),
        };
        let entry = context.register_device(descriptor)?;
        if class == DeviceClass::HeadMountedDisplay {
            context.publish_display(entry.id(), Some(Arc::clone(&self.display) as _));
        } else {
            context.set_property(entry.id(), prop::CONTROLLER_TYPE, PropertyValue::string("knuckles"));
            let profile = "{indexcontroller}/input/index_controller_profile.json";
            context.set_property(entry.id(), prop::INPUT_PROFILE_PATH, PropertyValue::string(profile));
            for (path, kind) in CONTROLLER.iter().filter(|(path, _)| self.sticks || !path.starts_with("/input/thumbstick/")) {
                entry.components().create(path, *kind);
            }
        }
        // Standing still must not look like a cable that was pulled out.
        context.set_connected(entry.id(), true);
        let index = entry.tracked_index().unwrap_or(u32::MAX);
        lock(&self.devices).insert(index, entry);
        Ok(())
    }
}

impl DeviceProvider for TestDevices {
    fn start(&self, context: &ProviderContext) -> OpenResult<()> {
        *lock(&self.context) = Some(context.clone());
        self.add(context, "TEST-HMD", DeviceClass::HeadMountedDisplay, None)?;
        self.add(context, "TEST-LEFT", DeviceClass::Controller, Some(Handedness::Left))?;
        self.add(context, "TEST-RIGHT", DeviceClass::Controller, Some(Handedness::Right))
    }

    fn stop(&self) {}

    fn supports_class(&self, _class: DeviceClass) -> bool {
        true
    }

    /// The headset's driver repeats what it is told, and the others can't be
    /// asked.
    fn debug_request(&self, id: DeviceId, request: &str) -> Option<String> {
        let is_headset = lock(&self.devices).get(&HEADSET).is_some_and(|headset| headset.id() == id);
        is_headset.then(|| format!("you said: {request}"))
    }

    fn trigger_haptic(&self, id: DeviceId, component: Option<u32>, event: HapticEvent) -> bool {
        let device = lock(&self.devices).iter().find(|(_, e)| e.id() == id).map(|(index, _)| *index);
        match device {
            Some(device) if device != HEADSET => {
                lock(&self.vibrations).push(Vibration { device, component, event });
                true
            }
            _ => false,
        }
    }
}

/// The part of the daemon that programs need.
struct TestService {
    runtime: Arc<Runtime>,
    manager: Arc<SessionManager>,
    compositor: Arc<HeadlessCompositor>,
    host: Arc<TestHost>,
    desk: Arc<Desk>,
}

/// What the daemon's own programs, like the dashboard, see and change.
struct Desk {
    config: Mutex<RuntimeConfig>,
    /// The applications, or why there is no list of them.
    library: Mutex<Result<Vec<ApplicationEntry>, String>>,
    asked: Mutex<Asked>,
    /// Who sets the room up.
    turns: Mutex<Turns>,
    headset_tracker: Mutex<HeadsetTrackerStatus>,
}

/// What the daemon's own programs asked for.  Nothing of it happens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    /// Keys of applications that were to be started.
    pub started: Vec<String>,
    /// Devices that were to vibrate, by their ids.
    pub identified: Vec<u32>,
    /// What was to be done with the headset tracker.
    pub headset_tracker: Vec<ToolRequest>,
    /// The runtime was to end.
    pub shutdown: bool,
}

#[openvrx_ipc::async_trait::async_trait]
impl Service for TestService {
    async fn status(&self) -> (RuntimeState, usize, f32, String) {
        (self.runtime.state(), self.runtime.registry().len(), 0.0, "test".into())
    }
    async fn devices(&self) -> Vec<DeviceSnapshot> {
        self.runtime.registry().snapshot()
    }
    async fn config_toml(&self) -> Result<String, String> {
        toml::to_string(&*lock(&self.desk.config)).map_err(|error| error.to_string())
    }
    async fn set_config_toml(&self, toml: &str) -> Result<(), String> {
        let config = openvrx_config::parse(toml).map_err(|error| error.to_string())?;
        config.validate().map_err(|error| error.to_string())?;
        self.manager.set_config(&config);
        *lock(&self.desk.config) = config;
        Ok(())
    }
    async fn room_setup_toml(&self) -> Result<String, String> {
        toml::to_string(&*lock(&self.host.room)).map_err(|error| error.to_string())
    }
    async fn set_room_setup_toml(&self, toml: &str) -> Result<(), String> {
        let room: RoomSetup = toml::from_str(toml).map_err(|error| error.to_string())?;
        *lock(&self.host.room) = room.clone();
        self.manager.set_room(&room);
        Ok(())
    }
    async fn room_status(&self) -> RoomStatus {
        let turns = lock(&self.desk.turns);
        RoomStatus { set_up_by: turns.holder(), left: turns.is_left(), space: None, dashboard: self.manager.dashboard_open() }
    }
    async fn draw_room(&self, line: Vec<[f32; 2]>, floor: Option<f32>, wrong: bool, by: Option<SetupPlace>) -> Result<(), String> {
        if lock(&self.desk.turns).may_draw(by) {
            self.manager.draw_room((!line.is_empty()).then_some(crate::DrawnLine { points: line, floor, wrong }));
        }
        Ok(())
    }
    async fn set_up_room(&self, by: SetupPlace, under_way: bool, take_over: bool, left: bool) -> Result<(), String> {
        let (mut turns, now) = (lock(&self.desk.turns), Instant::now());
        turns.leave(left.then_some(now));
        turns.tell(by, under_way, take_over, now);
        Ok(())
    }
    async fn compositor(&self) -> CompositorStatus {
        self.compositor.status()
    }
    async fn applications(&self) -> Result<Vec<ApplicationEntry>, String> {
        lock(&self.desk.library).clone()
    }
    async fn launch_application(&self, key: &str) -> Result<(), String> {
        let library = lock(&self.desk.library).clone()?;
        let entry = library.iter().find(|a| a.key == key).ok_or_else(|| format!("there is no application {key}"))?;
        if let Some(problem) = &entry.problem {
            return Err(problem.clone());
        }
        lock(&self.desk.asked).started.push(key.to_owned());
        Ok(())
    }
    async fn identify_device(&self, device: u32) -> Result<(), String> {
        lock(&self.desk.asked).identified.push(device);
        Ok(())
    }
    async fn rescan_devices(&self) -> Result<(), String> {
        Ok(())
    }
    async fn run_benchmarks(&self) -> Result<Vec<BenchmarkLine>, String> {
        Err("not part of the test".into())
    }
    async fn shutdown(&self) -> Result<(), String> {
        lock(&self.desk.asked).shutdown = true;
        Ok(())
    }
    async fn set_device_activated(&self, _device: u32, _activated: bool) -> Result<(), String> {
        Err("not part of the test".into())
    }
    async fn sessions(&self) -> Vec<SessionSummary> {
        self.manager.application_sessions()
    }
    async fn quit_session(&self, session: u32) -> Result<(), String> {
        self.manager.quit_session(session)
    }
    async fn closing(&self) -> Vec<openvrx_ipc::switching::Closing> {
        self.manager.closing_by_user()
    }
    async fn end_application(&self, pid: u32) -> Result<(), String> {
        self.manager.end_by_user(pid)
    }
    async fn show_dashboard(&self, visible: bool) -> Result<(), String> {
        self.manager.show_dashboard(visible)
    }
    /// Only the headset tracker, which never gets further than the beginning
    /// of a calibration.
    async fn tool(&self, request: ToolRequest) -> Result<Option<ToolResponse>, String> {
        let mut status = lock(&self.desk.headset_tracker);
        match &request {
            ToolRequest::HeadsetTracker => return Ok(Some(ToolResponse::HeadsetTracker { status: status.clone() })),
            ToolRequest::UseHeadsetTracker { on, serial } => {
                status.enabled = *on;
                status.state = match (*on, status.calibration.is_some()) {
                    (false, _) => HeadsetTrackerState::Off,
                    (true, true) => HeadsetTrackerState::Working,
                    (true, false) => HeadsetTrackerState::Calibrating { progress: 0.0, missing: Vec::new(), waiting_for: None },
                };
                status.device = serial.clone().or(status.device.take());
            }
            ToolRequest::CalibrateHeadsetTracker { serial } => {
                if !status.devices.iter().any(|device| device.serial == *serial) {
                    return Err(format!("There is no {serial}."));
                }
                status.state = HeadsetTrackerState::Calibrating { progress: 0.0, missing: Vec::new(), waiting_for: None };
            }
            ToolRequest::CancelHeadsetTrackerCalibration => (status.enabled, status.state) = (false, HeadsetTrackerState::Off),
            ToolRequest::ForgetHeadsetTrackerCalibration => (status.enabled, status.calibration) = (false, None),
            _ => return Err("the test has no such tool".into()),
        }
        lock(&self.desk.asked).headset_tracker.push(request);
        Ok(Some(ToolResponse::HeadsetTracker { status: status.clone() }))
    }
    async fn app_request(&self, client: &ClientIdentity, request: AppRequest) -> AppResponse {
        self.manager.handle(client, request)
    }
    async fn client_gone(&self, client: &ClientIdentity) {
        self.manager.client_gone(client.connection);
    }
}

/// What a program asked to have started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The application's key.
    pub key: String,
    /// The key of what is made from a template.
    pub instance: Option<String>,
    /// Properties that replace the manifest's.
    pub overrides: Vec<(String, String)>,
    /// Additional arguments.
    pub arguments: String,
}

/// Keeps everything in memory that the daemon keeps on the disk.
struct TestHost {
    room: Mutex<RoomSetup>,
    manager: Mutex<std::sync::Weak<SessionManager>>,
    settings: Mutex<BTreeMap<(String, String), SettingValue>>,
    applications: Mutex<Vec<RegisteredApplication>>,
    drivers: Mutex<Vec<InstalledDriver>>,
    launches: Mutex<Vec<Launch>>,
}

fn unknown_application(key: &str) -> ApiError {
    ApiError::new(AppErrorCode::NotFound, format!("there is no application {key}"))
}

impl Host for TestHost {
    fn edit_room(&self, _keep: bool, edit: &dyn Fn(&mut RoomSetup)) -> HostResult<()> {
        let room = {
            let mut room = lock(&self.room);
            edit(&mut room);
            room.clone()
        };
        if let Some(manager) = lock(&self.manager).upgrade() {
            manager.set_room(&room);
        }
        Ok(())
    }

    fn setting(&self, section: &str, key: &str) -> HostResult<Option<SettingValue>> {
        Ok(lock(&self.settings).get(&(section.to_lowercase(), key.to_lowercase())).cloned())
    }

    fn set_setting(&self, section: &str, key: &str, value: SettingValue) -> HostResult<bool> {
        let old = lock(&self.settings).insert((section.to_lowercase(), key.to_lowercase()), value.clone());
        Ok(old != Some(value))
    }

    fn remove_setting(&self, section: &str, key: Option<&str>) -> HostResult<bool> {
        let (section, key) = (section.to_lowercase(), key.map(str::to_lowercase));
        let mut settings = lock(&self.settings);
        let before = settings.len();
        settings.retain(|(s, k), _| *s != section || key.as_ref().is_some_and(|key| key != k));
        Ok(settings.len() != before)
    }

    fn drivers(&self) -> HostResult<Vec<InstalledDriver>> {
        Ok(lock(&self.drivers).clone())
    }

    fn applications(&self) -> HostResult<Vec<RegisteredApplication>> {
        Ok(lock(&self.applications).clone())
    }

    /// Every application goes by a second key too.
    fn settings_key(&self, key: &str) -> Option<String> {
        key.strip_prefix("also.").map(str::to_owned)
    }

    fn is_game(&self, key: &str) -> bool {
        key.starts_with("game.")
    }

    /// Every manifest describes one application, named like its file.
    fn add_manifest(&self, path: &Path, _temporary: bool) -> HostResult<()> {
        let key = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let manifest = path.to_string_lossy().into_owned();
        let mut applications = lock(&self.applications);
        applications.retain(|a| a.key != key);
        applications.push(RegisteredApplication { name: key.clone(), key, manifest, ..Default::default() });
        Ok(())
    }

    fn remove_manifest(&self, path: &Path) -> HostResult<()> {
        lock(&self.applications).retain(|a| Path::new(&a.manifest) != path);
        Ok(())
    }

    fn set_auto_launch(&self, key: &str, enabled: bool) -> HostResult<()> {
        let mut applications = lock(&self.applications);
        applications.iter_mut().find(|a| a.key == key).ok_or_else(|| unknown_application(key))?.auto_launch = enabled;
        Ok(())
    }

    /// Writes down what was to be started, and starts nothing.
    fn launch(&self, key: &str, instance: Option<&str>, overrides: &[(String, String)], arguments: &str) -> HostResult<Option<u32>> {
        if !lock(&self.applications).iter().any(|a| a.key == key) {
            return Err(unknown_application(key));
        }
        lock(&self.launches).push(Launch {
            key: key.to_owned(),
            instance: instance.map(str::to_owned),
            overrides: overrides.to_vec(),
            arguments: arguments.to_owned(),
        });
        Ok(None)
    }
}

/// What a test may choose.
#[derive(Debug, Clone)]
pub struct TestOptions {
    /// Adapter the compositor uses.
    pub adapter: AdapterChoice,
    /// Panel pixels for each eye.
    pub panel: [u32; 2],
    /// Refresh rate.
    pub refresh_hz: f32,
    /// The settings.
    pub config: RuntimeConfig,
    /// The room.
    pub room: RoomSetup,
    /// The controllers have a stick; without it they are left with their
    /// trackpad, like the wands of a Vive.
    pub sticks: bool,
}

impl Default for TestOptions {
    fn default() -> Self {
        Self {
            adapter: AdapterChoice::Software,
            panel: [1080, 1200],
            refresh_hz: 90.0,
            config: RuntimeConfig::default(),
            room: RoomSetup::default(),
            sticks: true,
        }
    }
}

/// Linux finds the runtime by a file in the runtime's folder, and tests leave
/// nothing in the user's.  Returns the folder to remove at the end; none on
/// Windows, and when the test has chosen one itself.
fn own_folder() -> Option<PathBuf> {
    const VARIABLE: &str = "OPENVRX_HOME";
    let folder = std::env::temp_dir().join(format!("openvrx-test-{}", std::process::id()));
    let chosen = std::env::var_os(VARIABLE).is_some_and(|chosen| chosen != folder);
    if cfg!(windows) || chosen {
        return None;
    }
    // Programs the test starts inherit it.
    std::env::set_var(VARIABLE, &folder);
    Some(folder)
}

/// Only one at a time: programs find the runtime by name.
static ONLY_ONE: Mutex<()> = Mutex::new(());

/// A running runtime.  It ends when this is dropped.
pub struct TestRuntime {
    /// The runtime.
    pub runtime: Arc<Runtime>,
    /// Its programs.
    pub manager: Arc<SessionManager>,
    /// Its compositor.
    pub compositor: Arc<HeadlessCompositor>,
    devices: Arc<TestDevices>,
    host: Arc<TestHost>,
    desk: Arc<Desk>,
    stop: Arc<AtomicBool>,
    ticker: Option<JoinHandle<()>>,
    shutdown: tokio::sync::watch::Sender<bool>,
    tokio: Option<tokio::runtime::Runtime>,
    /// What to remove at the end.
    folder: Option<PathBuf>,
    only_one: Option<MutexGuard<'static, ()>>,
}

/// Until this is dropped, no other test can start its runtime.
pub struct NoRuntime(#[allow(dead_code)] MutexGuard<'static, ()>);

impl TestRuntime {
    /// Start one with a headset, two controllers and the default settings.
    pub fn start() -> Self {
        Self::with(TestOptions::default())
    }

    /// Start one.
    pub fn with(options: TestOptions) -> Self {
        let only_one = ONLY_ONE.lock().unwrap_or_else(PoisonError::into_inner);
        // Programs the test starts inherit it.
        std::env::set_var(INSTANCE_VARIABLE, format!("test-{}", std::process::id()));
        let folder = own_folder();

        let runtime = Arc::new(Runtime::new());
        let host = Arc::new(TestHost {
            room: Mutex::new(options.room.clone()),
            manager: Mutex::default(),
            settings: Mutex::default(),
            applications: Mutex::default(),
            drivers: Mutex::default(),
            launches: Mutex::default(),
        });
        let desk = Arc::new(Desk {
            config: Mutex::new(options.config.clone()),
            library: Mutex::new(Err("this test has no applications".into())),
            asked: Mutex::default(),
            turns: Mutex::default(),
            headset_tracker: Mutex::default(),
        });
        let manager = SessionManager::new(Arc::clone(&runtime), Arc::clone(&host) as _, options.config, &options.room).expect("shared memory");
        *lock(&host.manager) = Arc::downgrade(&manager);
        let devices = Arc::new(TestDevices {
            display: Arc::new(SimulatedDisplay::new(options.panel, options.refresh_hz)),
            sticks: options.sticks,
            context: Mutex::default(),
            devices: Mutex::default(),
            vibrations: Mutex::default(),
        });
        runtime.add_provider(Arc::clone(&devices) as _);
        runtime.start().expect("a runtime that starts");
        let compositor = HeadlessCompositor::new(manager.compositor_services(None), options.adapter).expect("a graphics adapter");
        let compositor = Arc::new(compositor);
        manager.set_compositor(Some(Arc::clone(&compositor) as _));
        manager.set_starting(false);
        manager.tick();

        let (shutdown, shutdown_receiver) = tokio::sync::watch::channel(false);
        let tokio = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("threads");
        let service = Arc::new(TestService {
            runtime: Arc::clone(&runtime),
            manager: Arc::clone(&manager),
            compositor: Arc::clone(&compositor),
            host: Arc::clone(&host),
            desk: Arc::clone(&desk),
        });
        tokio.spawn(async move {
            if let Err(error) = serve(service, ServerHub::default(), shutdown_receiver).await {
                eprintln!("the test runtime's server ended: {error}");
            }
        });
        wait_until("the runtime listens", is_listening);

        let stop = Arc::new(AtomicBool::new(false));
        let ticker = std::thread::spawn({
            let (runtime, manager, stop) = (Arc::clone(&runtime), Arc::clone(&manager), Arc::clone(&stop));
            move || {
                while !stop.load(Ordering::Acquire) {
                    runtime.housekeeping_tick();
                    manager.tick();
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        let test = Self {
            runtime,
            manager,
            compositor,
            devices,
            host,
            desk,
            stop,
            ticker: Some(ticker),
            shutdown,
            tokio: Some(tokio),
            folder,
            only_one: Some(only_one),
        };
        test.set_pose(HEADSET, Pose { position: glam::Vec3::new(0.0, 1.7, 0.0), ..Pose::identity_valid() });
        test.set_pose(LEFT, Pose { position: glam::Vec3::new(-0.2, 1.1, -0.3), ..Pose::identity_valid() });
        test.set_pose(RIGHT, Pose { position: glam::Vec3::new(0.2, 1.1, -0.3), ..Pose::identity_valid() });
        test
    }

    /// End it, and keep other tests from starting theirs for now.
    pub fn end(mut self) -> NoRuntime {
        let only_one = self.only_one.take().expect("taken only here");
        drop(self);
        NoRuntime(only_one)
    }

    fn context(&self) -> ProviderContext {
        lock(&self.devices.context).clone().expect("the runtime has started")
    }

    /// A device.
    pub fn device(&self, index: u32) -> Arc<DeviceEntry> {
        lock(&self.devices.devices).get(&index).cloned().unwrap_or_else(|| panic!("there is no device {index}"))
    }

    /// Move a device there, now.
    pub fn set_pose(&self, index: u32, mut pose: Pose) {
        pose.timestamp = self.runtime.now();
        self.context().publish_pose(self.device(index).id(), pose);
    }

    /// Set a button or an axis of a controller.
    pub fn set_input(&self, index: u32, path: &str, value: f32) {
        let device = self.device(index);
        device.set_component(self.component(index, path), value, self.runtime.now());
    }

    /// Number of a device's component.
    pub fn component(&self, index: u32, path: &str) -> u32 {
        let components = self.device(index).components().all();
        components.iter().position(|c| c.path == path).unwrap_or_else(|| panic!("no component {path}")) as u32
    }

    /// Set a property of a device, as its driver does.
    pub fn set_property(&self, index: u32, property: u32, value: PropertyValue) {
        self.context().set_property(self.device(index).id(), property, value);
    }

    /// Plug a device in or out.
    pub fn set_connected(&self, index: u32, connected: bool) {
        self.context().set_connected(self.device(index).id(), connected);
    }

    /// The headset's display.
    pub fn display(&self) -> &Arc<SimulatedDisplay> {
        &self.devices.display
    }

    /// Every vibration so far.
    pub fn vibrations(&self) -> Vec<Vibration> {
        lock(&self.devices.vibrations).clone()
    }

    /// The room.
    pub fn room(&self) -> RoomSetup {
        lock(&self.host.room).clone()
    }

    /// Change the room, as the control panel does.
    pub fn set_room(&self, room: RoomSetup) {
        *lock(&self.host.room) = room.clone();
        self.manager.set_room(&room);
    }

    /// Where the room is being set up.
    pub fn room_set_up_by(&self) -> Option<SetupPlace> {
        lock(&self.desk.turns).holder()
    }

    /// Whether a setup was left that the user can still go on with.
    pub fn room_setup_is_left(&self) -> bool {
        lock(&self.desk.turns).is_left()
    }

    /// Set the room up somewhere, or stop, as the app there tells it.
    pub fn set_up_room(&self, by: SetupPlace, under_way: bool) {
        lock(&self.desk.turns).tell(by, under_way, true, Instant::now());
    }

    /// Change what is registered, as the library does when it finds
    /// something.
    pub fn set_applications(&self, applications: Vec<RegisteredApplication>) {
        *lock(&self.host.applications) = applications;
        self.manager.applications_changed();
    }

    /// Change which drivers are installed.
    pub fn set_drivers(&self, drivers: Vec<InstalledDriver>) {
        *lock(&self.host.drivers) = drivers;
    }

    /// The settings, with what programs changed.
    pub fn config(&self) -> RuntimeConfig {
        lock(&self.desk.config).clone()
    }

    /// Change the settings, as the app on the PC does.
    pub fn change_config(&self, change: impl FnOnce(&mut RuntimeConfig)) {
        let mut config = self.config();
        change(&mut config);
        self.manager.set_config(&config);
        *lock(&self.desk.config) = config;
    }

    /// Change what the library shows, or why there is none.  At first there
    /// is none.
    pub fn set_library(&self, library: Result<Vec<ApplicationEntry>, String>) {
        *lock(&self.desk.library) = library;
    }

    /// What the runtime says about the headset tracker from now on.
    pub fn set_headset_tracker(&self, status: HeadsetTrackerStatus) {
        *lock(&self.desk.headset_tracker) = status;
    }

    /// What OpenVRX's own programs asked for so far.
    pub fn asked(&self) -> Asked {
        lock(&self.desk.asked).clone()
    }

    /// What programs asked to have started so far.
    pub fn launches(&self) -> Vec<Launch> {
        lock(&self.host.launches).clone()
    }
}

impl Drop for TestRuntime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(ticker) = self.ticker.take() {
            // Fails only if it panicked, which it has reported.
            let _ = ticker.join();
        }
        self.manager.close();
        self.compositor.shutdown();
        self.runtime.shutdown();
        let _ = self.shutdown.send(true);
        if let Some(tokio) = self.tokio.take() {
            tokio.shutdown_timeout(Duration::from_secs(5));
        }
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Programs can connect.  Looks without connecting, because the server would
/// take that for a program.
fn is_listening() -> bool {
    match endpoint() {
        Endpoint::NamedPipe(path) => {
            let name = path.rsplit('\\').next().unwrap_or_default();
            std::fs::read_dir(r"\\.\pipe\").is_ok_and(|mut pipes| pipes.any(|pipe| pipe.is_ok_and(|pipe| pipe.file_name() == name)))
        }
        Endpoint::Unix(path) => path.exists(),
    }
}

/// Wait until something is the case.  Panics after five seconds.
#[track_caller]
pub fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "waited in vain for: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
