//! Made-up answers of a runtime, for looking at the app and for its tests.
//! Nothing of this is in the programs that are released.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use openvrx_config::RuntimeConfig;
use openvrx_core::device::{BatteryStatus, DeviceClass, DeviceDescriptor, DeviceId, DeviceSnapshot, DisplayMode, Handedness};
use openvrx_core::display::PixelRect;
use openvrx_core::events::RuntimeEvent;
use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, HardwareReport, PanelState, UsbId};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::runtime::RuntimeState;
use openvrx_core::time::Timestamp;
use openvrx_ipc::headset_tracker::sample::headset_tracker;
use openvrx_ipc::server::{ServerHub, Service};
use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::switching::{ClosingStep, WaitingStart};
use openvrx_ipc::tools::{HeadMovement, HeadsetTrackerCalibration, HeadsetTrackerDisagreement, HeadsetTrackerState, HeadsetTrackerStatus, ToolRequest, ToolResponse};
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource, CompositorStatus, RefreshTiming, SessionSummary};
use openvrx_ipc::{BenchmarkLine, NativeDriverSummary, ProviderSummary, RuntimeInfo, TimingSample};
use openvrx_room_setup::RoomSetup;
use openvrx_sim::HardwareProfile;

const HZ: f64 = 90.0;
/// How long the calibration of the headset tracker takes, in seconds.
const CALIBRATION: f32 = 12.0;

/// A runtime that only answers.
pub struct SampleRuntime {
    /// Without it there is nothing: no hardware, devices, drivers or
    /// applications, and no compositor.
    filled: bool,
    pictures: Option<PathBuf>,
    started: Instant,
    hub: ServerHub,
    state: Mutex<State>,
    /// The number of the process it says it is.
    pub process: u32,
    /// Told to end.
    pub ended: tokio::sync::watch::Sender<bool>,
}

struct State {
    config: String,
    room: String,
    sessions: Vec<SessionSummary>,
    /// Keys of what was started.
    launched: Vec<String>,
    /// What waits until the game that runs has quit.
    waiting: Option<WaitingStart>,
    tracker: HeadsetTrackerStatus,
    /// The device that is calibrated, and since when.
    calibrating: Option<(String, Instant)>,
}

impl State {
    /// The headset tracker now.  A calibration always succeeds.
    fn headset_tracker(&mut self) -> HeadsetTrackerStatus {
        if let Some((serial, since)) = &self.calibrating {
            let seconds = since.elapsed().as_secs_f32();
            if seconds < CALIBRATION {
                let done = (seconds / CALIBRATION * 4.0) as usize;
                let missing = HeadMovement::ALL.into_iter().skip(done).collect();
                let state = HeadsetTrackerState::Calibrating { progress: seconds / CALIBRATION, missing, waiting_for: None };
                return HeadsetTrackerStatus { state, enabled: true, device: Some(serial.clone()), ..self.tracker.clone() };
            }
            self.tracker.device = Some(serial.clone());
            let made = HeadsetTrackerCalibration { headset_system: "sample".into(), error_mm: 1.7, error_degrees: 0.2, made_at: 1_800_000_000 };
            (self.tracker.calibration, self.tracker.enabled, self.calibrating) = (Some(made), true, None);
        }
        let mut status = self.tracker.clone();
        status.state = match (status.enabled, status.calibration.is_some()) {
            (false, _) => HeadsetTrackerState::Off,
            (true, false) => HeadsetTrackerState::NeedsDevice,
            (true, true) => HeadsetTrackerState::Working,
        };
        status.disagreement = (status.state == HeadsetTrackerState::Working).then_some(HeadsetTrackerDisagreement { mm: 2.4, degrees: 0.3 });
        status
    }
}

impl SampleRuntime {
    /// `pictures` is a folder with `0.png`, `1.png`, … for applications.
    pub fn new(filled: bool, pictures: Option<PathBuf>, hub: ServerHub) -> SampleRuntime {
        let mut config = RuntimeConfig::default();
        config.drivers.disabled.push("gamepad".into());
        let state = State {
            config: toml::to_string(&config).expect("the stock settings can be written"),
            room: toml::to_string(&RoomSetup::default()).expect("the stock room can be written"),
            sessions: if filled { sessions() } else { Vec::new() },
            launched: Vec::new(),
            waiting: None,
            tracker: if filled { headset_tracker("new") } else { HeadsetTrackerStatus::default() },
            calibrating: None,
        };
        SampleRuntime { filled, pictures, started: Instant::now(), hub, state: Mutex::new(state), process: 0, ended: tokio::sync::watch::channel(false).0 }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keys of what was started.
    pub fn launched(&self) -> Vec<String> {
        self.state().launched.clone()
    }

    fn image(&self, number: usize) -> Option<String> {
        self.pictures.as_deref().map(|folder: &Path| folder.join(format!("{number}.png")).display().to_string())
    }
}

/// The numbers of one refresh: a game that is late now and then.
fn refresh(seq: u64) -> RefreshTiming {
    let wave = (seq as f32 * 0.07).sin();
    let noise = ((seq.wrapping_mul(2_654_435_761) >> 7) % 100) as f32 / 100.0;
    let late = seq % 97 < 2 || (seq / 400) % 5 == 4 && seq % 2 == 0;
    RefreshTiming {
        seq,
        at_ms: seq as f64 * 1000.0 / HZ,
        session: 11,
        fresh: !late,
        missed: u32::from(seq % 811 == 0),
        mistimed: 0,
        app_cpu_ms: 4.2 + wave * 0.8 + noise * 0.9,
        app_gpu_ms: 7.1 + wave * 1.2 + noise * 1.4 + if seq % 97 == 2 { 9.0 } else { 0.0 },
        compositor_cpu_ms: 0.4 + noise * 0.1,
        compositor_gpu_ms: 0.9 + noise * 0.3,
        pose_age_ms: 11.5 + noise * 2.0,
    }
}

fn sessions() -> Vec<SessionSummary> {
    let session = |number, api, kind, name: &str, key: &str, state, fps, render_size| SessionSummary {
        session: number,
        api,
        kind,
        name: name.into(),
        app_key: key.into(),
        pid: 4000 + number,
        state,
        fps,
        render_size,
    };
    vec![
        session(11, AppApi::OpenVr, AppKind::Scene, "Example Game 3", "sample.game3", SessionState::Focused, 89.6, [2016, 2240]),
        session(12, AppApi::OpenXr, AppKind::Overlay, "Wrist Clock", "sample.clock", SessionState::Visible, 30.0, [512, 512]),
        session(13, AppApi::OpenVr, AppKind::Background, "", "sample.helper", SessionState::Idle, 0.0, [0, 0]),
    ]
}

fn hardware() -> HardwareReport {
    let installed = |name: &str| DriverMatch::Installed { name: name.into(), path: format!("C:/Drivers/{name}") };
    let item = |key: &str, name: &str, vendor: &str, kind, panel, driver| HardwareItem {
        key: key.into(),
        name: name.into(),
        vendor: vendor.into(),
        kind,
        serial: None,
        usb: vec![UsbId { vid: 0x1234, pid: 1 }],
        panel,
        display: None,
        driver,
        blocked: None,
    };
    let desktop =
        PanelState::Desktop { monitor: r"\\.\DISPLAY3".into(), bounds: PixelRect { x: 1920, y: 0, width: 2160, height: 1200 }, refresh_hz: 90.0 };
    let missing = DriverMatch::Missing { name: "example".into(), get: "Install the headset maker's software, then press Rescan.".into() };
    let kinds = [HardwareKind::Headset, HardwareKind::Receiver, HardwareKind::Tracker];
    let [headset, receiver, tracker] = kinds;
    HardwareReport {
        items: vec![
            item("sample/1", "HTC Vive", "HTC", headset, desktop, installed("lighthouse")),
            item("sample/2", "A headset of a maker that OpenVRX knows but whose driver isn't here", "Example", headset, PanelState::Missing, missing),
            item("sample/3", "Radio receiver", "Valve", receiver, PanelState::NotNeeded, installed("lighthouse")),
            item("sample/4", "Vive Tracker 3.0", "HTC", tracker, PanelState::NotNeeded, installed("lighthouse")),
        ],
        generation: 1,
    }
}

fn drivers() -> Vec<NativeDriverSummary> {
    let driver = |name: &str, selected, loaded, refused: &[&str], error: Option<&str>| NativeDriverSummary {
        name: name.into(),
        binary: format!("driver_{name}.dll"),
        directory: format!("C:/Program Files (x86)/Steam/steamapps/common/SteamVR/drivers/{name}"),
        loaded,
        selected,
        interfaces: if loaded { vec!["IServerTrackedDeviceProvider_004".into()] } else { Vec::new() },
        refused: refused.iter().map(|name| (*name).to_owned()).collect(),
        error: error.map(str::to_owned),
        needs_restart: false,
        unused: false,
    };
    vec![
        driver("lighthouse", true, true, &["IVRExample_001"], None),
        driver("gamepad", false, false, &[], Some("it isn't running: nothing it is for is connected")),
        driver("broken", true, false, &[], Some("its library can't be loaded")),
        driver("null", false, false, &[], Some("it isn't running: it is turned off in SteamVR's settings")),
    ]
}

fn devices(seconds: f32) -> Vec<DeviceSnapshot> {
    let spec = HardwareProfile::Vive.spec();
    let device = |id: u32, class, model: &str, hand, at: [f32; 3], appearance| DeviceSnapshot {
        descriptor: DeviceDescriptor {
            id: DeviceId(id),
            class,
            serial: format!("SAMPLE-{id}"),
            model: model.into(),
            manufacturer: "HTC".into(),
            tracking_system: "lighthouse".into(),
            provider: "lighthouse".into(),
            firmware: "1".into(),
            interfaces: Vec::new(),
            autospawn: true,
            handedness: hand,
            appearance,
        },
        connected: true,
        pose: Pose {
            result: TrackingResult::Valid,
            position: [at[0] + (seconds * 0.8 + id as f32).sin() * 0.05, at[1], at[2]].into(),
            confidence: 1.0,
            ..Default::default()
        },
        input: Default::default(),
        battery: (class == DeviceClass::Controller).then_some(BatteryStatus { level: Some(0.25 * id as f32), charging: false }),
        first_seen: Timestamp::ZERO,
        last_update: Timestamp::ZERO,
        activated: true,
        pose_updates: (seconds * 250.0) as u64,
        display_modes: if id == 1 { vec![DisplayMode::new(spec.panel.0, spec.panel.1, HZ as u32)] } else { Vec::new() },
        quality: None,
        can_power_off: class == DeviceClass::Controller,
        ipd: (class == DeviceClass::HeadMountedDisplay).then_some(0.0635),
    };
    let [left, right] = spec.controllers.clone();
    let [left_model, right_model] = spec.controller_models;
    vec![
        device(1, DeviceClass::HeadMountedDisplay, spec.hmd_model, None, [0.0, 1.7, 0.4], spec.hmd.clone()),
        device(2, DeviceClass::Controller, left_model, Some(Handedness::Left), [-0.3, 1.1, 0.0], left),
        device(3, DeviceClass::Controller, right_model, Some(Handedness::Right), [0.3, 1.1, 0.0], right),
    ]
}

#[openvrx_ipc::async_trait::async_trait]
impl Service for SampleRuntime {
    async fn status(&self) -> (RuntimeState, usize, f32, String) {
        let count = if self.filled { 3 } else { 0 };
        (RuntimeState::Running, count, self.started.elapsed().as_secs_f32(), "sample".into())
    }

    async fn devices(&self) -> Vec<DeviceSnapshot> {
        if self.filled {
            devices(self.started.elapsed().as_secs_f32())
        } else {
            Vec::new()
        }
    }

    async fn config_toml(&self) -> Result<String, String> {
        Ok(self.state().config.clone())
    }

    async fn set_config_toml(&self, toml: &str) -> Result<(), String> {
        openvrx_config::parse(toml).map_err(|e| e.to_string())?;
        self.state().config = toml.to_owned();
        self.hub.subscribers.publish(RuntimeEvent::SettingsChanged).await;
        Ok(())
    }

    async fn room_setup_toml(&self) -> Result<String, String> {
        Ok(self.state().room.clone())
    }

    async fn set_room_setup_toml(&self, toml: &str) -> Result<(), String> {
        self.state().room = toml.to_owned();
        Ok(())
    }

    async fn rescan_devices(&self) -> Result<(), String> {
        Ok(())
    }

    async fn run_benchmarks(&self) -> Result<Vec<BenchmarkLine>, String> {
        Err("the sample has none".into())
    }

    async fn shutdown(&self) -> Result<(), String> {
        self.ended.send_replace(true);
        Ok(())
    }

    async fn set_device_activated(&self, _device: u32, _activated: bool) -> Result<(), String> {
        Ok(())
    }

    async fn runtime_info(&self) -> RuntimeInfo {
        let provider =
            |id: &str, name: &str, devices| ProviderSummary { id: id.into(), name: name.into(), version: "1.0.0".into(), simulation: false, devices };
        RuntimeInfo {
            runtime_name: "Sample".into(),
            build_id: "sample".into(),
            pid: self.process,
            providers: if self.filled { vec![provider("lighthouse", "lighthouse (SteamVR driver)", 3)] } else { Vec::new() },
            native_drivers: if self.filled { drivers() } else { Vec::new() },
            native_drivers_enabled: true,
            problems: if self.filled { vec!["The driver broken doesn't work: its library can't be loaded".into()] } else { Vec::new() },
            ..RuntimeInfo::default()
        }
    }

    async fn timing(&self, since: u64) -> (Vec<TimingSample>, u64) {
        let now = (self.started.elapsed().as_secs_f64() * 250.0) as u64;
        let sample = |seq: u64| TimingSample { seq, at_ms: seq as f64 * 4.0, interval_ms: 4.0 + (seq % 7) as f32 * 0.1, work_ms: 0.2 };
        ((since.max(now.saturating_sub(2500))..now).map(sample).collect(), now)
    }

    async fn hardware(&self) -> Result<HardwareReport, String> {
        Ok(if self.filled { hardware() } else { HardwareReport::default() })
    }

    async fn compositor(&self) -> CompositorStatus {
        if !self.filled {
            let problem = Some("There is no headset to send a picture to.".to_owned());
            return CompositorStatus { problem, ..CompositorStatus::default() };
        }
        CompositorStatus {
            presenting: true,
            output: r"Monitor \\.\DISPLAY3".into(),
            adapter: "Example graphics adapter".into(),
            refresh_hz: HZ as f32,
            render_size: [2016, 2240],
            problem: None,
        }
    }

    async fn frame_timing(&self, since: u64) -> (Vec<RefreshTiming>, u64) {
        if !self.filled {
            return (Vec::new(), since);
        }
        let now = (self.started.elapsed().as_secs_f64() * HZ) as u64;
        ((since.max(now.saturating_sub(1000))..now).map(refresh).collect(), now)
    }

    async fn sessions(&self) -> Vec<SessionSummary> {
        self.state().sessions.clone()
    }

    async fn waiting_start(&self) -> Option<WaitingStart> {
        self.state().waiting.clone()
    }

    async fn quit_session(&self, session: u32) -> Result<(), String> {
        let mut state = self.state();
        let before = state.sessions.len();
        state.sessions.retain(|s| s.session != session);
        if !state.sessions.iter().any(|s| s.kind == AppKind::Scene) {
            state.waiting = None;
        }
        if state.sessions.len() < before {
            Ok(())
        } else {
            Err(format!("there is no session {session}"))
        }
    }

    async fn applications(&self) -> Result<Vec<ApplicationEntry>, String> {
        if !self.filled {
            return Ok(Vec::new());
        }
        let running: Vec<String> = self.state().sessions.iter().map(|s| s.app_key.clone()).collect();
        let entry = |number: usize| {
            let key = format!("sample.game{number}");
            ApplicationEntry {
                name: match number {
                    5 => "An application with a name that is much too long to fit below its picture".into(),
                    _ => format!("Example Game {number}"),
                },
                source: if number % 4 == 0 { ApplicationSource::Manifest } else { ApplicationSource::Steam },
                executable: Some(format!("C:/Games/Example {number}/game.exe")),
                // One has no picture and the picture of another is missing.
                image: self.image(if number == 7 { 99 } else { number }).filter(|_| number != 6),
                hero: None,
                poster: None,
                logo: None,
                apis: if number % 3 == 0 { vec![AppApi::OpenVr] } else { vec![AppApi::OpenXr, AppApi::OpenVr] },
                running: running.contains(&key),
                auto_launch: number == 2,
                notes: if number == 3 { vec!["Steam has to be running for it.".to_owned()] } else { Vec::new() },
                problem: (number == 8).then(|| "Its program wasn't found.".to_owned()),
                key,
            }
        };
        Ok((1..=14).map(entry).collect())
    }

    async fn launch_application(&self, key: &str) -> Result<(), String> {
        if !key.starts_with("sample.") {
            return Err(format!("no application is called {key}"));
        }
        let mut state = self.state();
        state.launched.push(key.to_owned());
        // The game that runs stays until somebody quits it.
        let closing = state.sessions.iter().find(|s| s.kind == AppKind::Scene).map(|s| s.name.clone());
        state.waiting = closing.map(|closing| WaitingStart { key: key.to_owned(), name: key.to_owned(), closing, step: ClosingStep::Asked });
        Ok(())
    }

    async fn cancel_launch(&self, key: &str) -> Result<(), String> {
        self.state().waiting.take_if(|waiting| waiting.key == key).map(|_| ()).ok_or("It isn't being started any more.".into())
    }

    async fn show_dashboard(&self, visible: bool) -> Result<(), String> {
        let at = Timestamp::ZERO;
        let event = if visible { RuntimeEvent::DashboardOpened { at } } else { RuntimeEvent::DashboardClosed { at } };
        self.hub.subscribers.publish(event).await;
        Ok(())
    }

    /// Only the headset tracker.
    async fn tool(&self, request: ToolRequest) -> Result<Option<ToolResponse>, String> {
        let mut state = self.state();
        match request {
            ToolRequest::HeadsetTracker => {}
            ToolRequest::CalibrateHeadsetTracker { serial } => {
                let device = state.tracker.devices.iter().find(|device| device.serial == serial).ok_or(format!("There is no {serial}."))?;
                if !device.connected {
                    return Err(format!("{serial} is off. Turn it on first."));
                }
                state.calibrating = Some((serial, Instant::now()));
            }
            ToolRequest::CancelHeadsetTrackerCalibration => state.calibrating = None,
            ToolRequest::ForgetHeadsetTrackerCalibration => (state.tracker.calibration, state.tracker.enabled) = (None, false),
            ToolRequest::UseHeadsetTracker { on, serial } => {
                let serial = serial.or(state.tracker.device.clone());
                let is_known = state.tracker.calibration.is_some() && serial == state.tracker.device;
                state.calibrating = serial.filter(|_| on && !is_known).map(|serial| (serial, Instant::now()));
                state.tracker.enabled = on;
            }
            _ => return Err("the sample has no such tool".into()),
        }
        Ok(Some(ToolResponse::HeadsetTracker { status: state.headset_tracker() }))
    }

    async fn identify_device(&self, device: u32) -> Result<(), String> {
        if matches!(device, 2 | 3) {
            Ok(())
        } else {
            Err(format!("device {device} can't vibrate"))
        }
    }
}
