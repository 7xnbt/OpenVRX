//! What the control center knows about the runtime, built from backend
//! updates, plus small helpers for presenting devices.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;

use egui::Color32;
use openvrx_brand::icons;
use openvrx_brand::theme::{Palette, Tone};
use openvrx_config::RuntimeConfig;
use openvrx_core::device::{DeviceClass, Handedness};
use openvrx_core::events::{NotificationLevel, RuntimeEvent, SetupPlace};
use openvrx_core::pose::TrackingResult;
use openvrx_core::runtime::RuntimeState;
use openvrx_core::DeviceSnapshot;
use openvrx_ipc::room::RoomStatus;
use openvrx_ipc::turn_off::TurningOff;
use openvrx_ipc::{BenchmarkLine, RuntimeInfo, TimingSample};
use openvrx_room_setup::RoomSetup;

use crate::backend::{Conn, Task, Update};
use crate::live::Live;

/// Samples kept per device (12 s at 30 Hz, for charts of the last 10 s).
pub const HISTORY_LEN: usize = 360;
/// Values in a [`History::series`]: one per live sample over 10 s.
const SERIES_LEN: usize = 301;
/// Events kept in the activity log.
pub const EVENT_LOG_LEN: usize = 400;

/// A user-facing notification produced from runtime activity.
#[derive(Debug, Clone)]
pub struct Notice {
    /// Severity.
    pub tone: Tone,
    /// One-line title.
    pub title: String,
    /// Optional detail.
    pub body: String,
}

impl Notice {
    pub fn new(tone: Tone, title: impl Into<String>, body: impl Into<String>) -> Self {
        Notice { tone, title: title.into(), body: body.into() }
    }
}

/// Loop timing samples kept for the performance graph (about 30 s).
pub const TIMING_LEN: usize = 8192;
/// Console lines kept.
pub const CONSOLE_LEN: usize = 2000;

/// Kind of a console line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleKind {
    /// What the user typed.
    Input,
    /// The runtime's answer.
    Output,
    /// An error answer.
    Error,
    /// A note from the control center.
    Info,
}

/// One console line.
#[derive(Debug, Clone)]
pub struct ConsoleLine {
    pub kind: ConsoleKind,
    pub text: String,
}

/// One logged runtime event.
#[derive(Debug, Clone)]
pub struct LoggedEvent {
    /// When it arrived.
    pub at: Instant,
    /// The event.
    pub event: RuntimeEvent,
}

/// One history sample of a device.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    /// Arrival time.
    pub at: Instant,
    /// Position (m).
    pub pos: [f32; 3],
    /// Linear speed (m/s).
    pub speed: f32,
    /// Tracking confidence 0..1.
    pub confidence: f32,
    /// Position jitter (mm), when the provider reports quality.
    pub jitter_mm: Option<f32>,
}

/// Rolling history of one device.
#[derive(Debug, Clone, Default)]
pub struct History {
    /// Samples, oldest first.
    pub samples: VecDeque<Sample>,
    /// Pose updates per second, measured from the device's update counter.
    pub pose_rate_hz: f32,
    last_count: Option<(u64, Instant)>,
}

impl History {
    fn push(&mut self, dev: &DeviceSnapshot, at: Instant) {
        if let Some((count, when)) = self.last_count {
            let dt = at.duration_since(when).as_secs_f32();
            if dt >= 0.25 {
                let rate = dev.pose_updates.saturating_sub(count) as f32 / dt;
                self.pose_rate_hz = if self.pose_rate_hz == 0.0 { rate } else { self.pose_rate_hz * 0.6 + rate * 0.4 };
                self.last_count = Some((dev.pose_updates, at));
            }
        } else {
            self.last_count = Some((dev.pose_updates, at));
        }
        let p = dev.pose.position;
        self.samples.push_back(Sample {
            at,
            pos: [p.x, p.y, p.z],
            speed: dev.pose.linear_velocity.length(),
            confidence: dev.pose.confidence,
            jitter_mm: dev.quality.map(|q| q.position_jitter_mm),
        });
        while self.samples.len() > HISTORY_LEN {
            self.samples.pop_front();
        }
    }

    /// One channel over the last `secs` seconds, for a chart: values at even
    /// steps in time, `NaN` from before the first sample.
    ///
    /// The samples themselves are not evenly spaced, because devices are
    /// polled faster while a page shows them.
    pub fn series(&self, secs: f32, f: impl Fn(&Sample) -> f32) -> Vec<f32> {
        let Some(last) = self.samples.back() else { return Vec::new() };
        let age = |s: &Sample| last.at.duration_since(s.at).as_secs_f32();
        let mut next = 0;
        (0..SERIES_LEN)
            .map(|i| {
                let t = secs * (1.0 - i as f32 / (SERIES_LEN - 1) as f32);
                while next + 1 < self.samples.len() && age(&self.samples[next]) > t {
                    next += 1;
                }
                let b = &self.samples[next];
                if next == 0 {
                    return if age(b) >= t { f(b) } else { f32::NAN };
                }
                let a = &self.samples[next - 1];
                let k = (age(a) - t) / (age(a) - age(b)).max(1e-6);
                f(a) + (f(b) - f(a)) * k.clamp(0.0, 1.0)
            })
            .collect()
    }
}

/// Everything the UI knows about the runtime.
pub struct Model {
    pub conn: Conn,
    pub connected_since: Option<Instant>,
    pub ever_connected: bool,
    pub state: Option<RuntimeState>,
    pub uptime: Option<(f32, Instant)>,
    pub build_id: String,
    pub devices: Vec<DeviceSnapshot>,
    pub devices_at: Option<Instant>,
    pub info: Option<RuntimeInfo>,
    pub config: Option<RuntimeConfig>,
    pub config_error: Option<String>,
    pub room: Option<RoomSetup>,
    pub room_error: Option<String>,
    /// Who sets the room up, and which tracking space it belongs to.
    pub room_status: RoomStatus,
    /// The line of somebody who is drawing the edge of the room in the
    /// headset, whether something is wrong with it, and when it came.
    pub room_line: Option<(Vec<glam::Vec2>, bool, Instant)>,
    pub events: VecDeque<LoggedEvent>,
    pub history: BTreeMap<u32, History>,
    pub rtt_ms: VecDeque<f32>,
    pub benchmarks: Option<Result<Vec<BenchmarkLine>, String>>,
    pub bench_running: bool,
    pub report: Option<Result<String, String>>,
    pub timing: VecDeque<TimingSample>,
    pub console: VecDeque<ConsoleLine>,
    pub console_pending: u32,
    /// Hardware, the compositor and applications.
    pub live: Live,
    /// Controllers and trackers whose drivers were asked to turn them off.
    pub turning_off: TurningOff,
    low_battery: BTreeSet<u32>,
    tracking_toast: BTreeMap<u32, Instant>,
    /// Errors of drivers that the user was told about since the runtime
    /// started.
    told_errors: BTreeSet<(String, String)>,
}

impl Default for Model {
    fn default() -> Self {
        Model {
            conn: Conn::Connecting,
            connected_since: None,
            ever_connected: false,
            state: None,
            uptime: None,
            build_id: String::new(),
            devices: Vec::new(),
            devices_at: None,
            info: None,
            config: None,
            config_error: None,
            room: None,
            room_error: None,
            room_status: RoomStatus::default(),
            room_line: None,
            events: VecDeque::new(),
            history: BTreeMap::new(),
            rtt_ms: VecDeque::new(),
            benchmarks: None,
            bench_running: false,
            report: None,
            timing: VecDeque::new(),
            console: VecDeque::new(),
            console_pending: 0,
            live: Live::default(),
            turning_off: TurningOff::default(),
            low_battery: BTreeSet::new(),
            tracking_toast: BTreeMap::new(),
            told_errors: BTreeSet::new(),
        }
    }
}

impl Model {
    /// True while connected to a runtime.
    pub fn connected(&self) -> bool {
        self.conn == Conn::Connected
    }

    /// Uptime extrapolated from the last status.
    pub fn uptime_secs(&self) -> Option<f32> {
        self.uptime.map(|(secs, at)| secs + at.elapsed().as_secs_f32())
    }

    /// Device by id.
    pub fn device(&self, id: u32) -> Option<&DeviceSnapshot> {
        self.devices.iter().find(|d| d.descriptor.id.0 == id)
    }

    /// True when any provider runs simulated hardware.
    pub fn simulated(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.providers.iter().any(|p| p.simulation))
    }

    /// Apply one update; returns notifications worth showing.
    pub fn apply(&mut self, update: Update) -> Vec<Notice> {
        let mut notices = Vec::new();
        match update {
            Update::Conn(conn) => {
                if conn == Conn::Connected {
                    self.connected_since = Some(Instant::now());
                    self.ever_connected = true;
                } else if matches!(conn, Conn::Down(_)) && self.conn == Conn::Connected {
                    self.connected_since = None;
                    self.state = None;
                    self.uptime = None;
                    self.devices.clear();
                    self.history.clear();
                    self.bench_running = false;
                    self.timing.clear();
                    self.console_pending = 0;
                    self.live = Live::default();
                    (self.room_status, self.room_line) = (RoomStatus::default(), None);
                    self.turning_off.clear();
                    self.told_errors.clear();
                }
                if !(conn == Conn::Connecting && matches!(self.conn, Conn::Down(_))) {
                    self.conn = conn;
                }
            }
            Update::Status { state, uptime_secs, build_id } => {
                self.state = Some(state);
                self.uptime = Some((uptime_secs, Instant::now()));
                self.build_id = build_id;
            }
            Update::Devices(devices, at) => {
                for dev in &devices {
                    let id = dev.descriptor.id.0;
                    self.history.entry(id).or_default().push(dev, at);
                    if let Some(level) = dev.battery.and_then(|b| b.level) {
                        let charging = dev.battery.is_some_and(|b| b.charging);
                        if level < 0.15 && !charging && self.low_battery.insert(id) {
                            notices.push(Notice::new(
                                Tone::Warn,
                                format!("{} battery low", display_name(dev)),
                                format!("{:.0}% left", level * 100.0),
                            ));
                        } else if level > 0.2 || charging {
                            self.low_battery.remove(&id);
                        }
                    }
                }
                self.history.retain(|id, _| devices.iter().any(|d| d.descriptor.id.0 == *id));
                // A driver may ignore the request: the user hears that the
                // device stayed on.
                for id in self.turning_off.check(devices.iter().map(|d| (d.descriptor.id.0, d.connected)), at) {
                    let name = devices.iter().find(|d| d.descriptor.id.0 == id).map_or_else(|| format!("Device {id}"), display_name);
                    notices.push(Notice::new(Tone::Warn, format!("{name} is still on"), "Its driver didn't turn it off. Turn it off on the device."));
                }
                self.devices = devices;
                self.devices_at = Some(at);
            }
            Update::Info(info) => self.info = Some(*info),
            Update::Config(text) => match openvrx_config::parse(&text) {
                Ok(c) => {
                    self.config = Some(c);
                    self.config_error = None;
                }
                Err(e) => self.config_error = Some(e.to_string()),
            },
            Update::Room(text, status) => {
                match toml::from_str::<RoomSetup>(&text) {
                    Ok(r) => {
                        self.room = Some(r);
                        self.room_error = None;
                    }
                    Err(e) => self.room_error = Some(e.to_string()),
                }
                // There is no event for a dashboard that was open before
                // this app connected.
                self.live.dashboard = status.dashboard;
                self.room_status = status;
            }
            // This app's own line comes back as well.
            Update::Event(RuntimeEvent::RoomDrawing { by: Some(SetupPlace::Pc), .. }) => self.room_line = None,
            // Only a hint to read the room again.
            Update::Event(RuntimeEvent::RoomStatusChanged) => {}
            // Many a second, and only for the page that shows it.
            Update::Event(RuntimeEvent::RoomDrawing { line, wrong, .. }) => {
                let line: Vec<_> = line.into_iter().map(glam::Vec2::from_array).collect();
                self.room_line = (!line.is_empty()).then(|| (line, wrong, Instant::now()));
            }
            Update::Event(event) => {
                if let Some(n) = self.notice_for(&event) {
                    notices.push(n);
                }
                // A slider that moves changes the settings many times.
                let again = |last: &LoggedEvent| matches!((&last.event, &event), (RuntimeEvent::SettingsChanged, RuntimeEvent::SettingsChanged));
                if self.events.back().is_some_and(again) {
                    self.events.pop_back();
                }
                self.events.push_back(LoggedEvent { at: Instant::now(), event });
                while self.events.len() > EVENT_LOG_LEN {
                    self.events.pop_front();
                }
            }
            Update::BenchStarted => self.bench_running = true,
            Update::Benchmarks(r) => {
                self.bench_running = false;
                match &r {
                    Ok(lines) => {
                        let passed = lines.iter().filter(|l| l.passed).count();
                        let tone = if passed == lines.len() { Tone::Ok } else { Tone::Warn };
                        notices.push(Notice::new(tone, "Benchmarks finished", format!("{passed} of {} passed", lines.len())));
                    }
                    Err(e) => notices.push(Notice::new(Tone::Bad, "Benchmarks failed", e.clone())),
                }
                self.benchmarks = Some(r);
            }
            Update::Report(r) => {
                // It is only a part of the problem report, which says so when
                // it is missing.
                if let Err(error) = &r {
                    tracing::warn!(%error, "the runtime couldn't write its part of the report");
                }
                self.report = Some(r);
            }
            Update::Done(task, Err(e)) => notices.push(Notice::new(Tone::Bad, format!("Couldn't {task}"), e)),
            Update::Done(Task::SaveRoom, Ok(())) => notices.push(Notice::new(Tone::Ok, "Room setup saved", "")),
            Update::Done(Task::Rescan, Ok(())) => {
                notices.push(Notice::new(Tone::Info, "Looking for devices", "Everything that is plugged in is looked at again."))
            }
            Update::Done(Task::ResetSeated, Ok(())) => {
                notices.push(Notice::new(Tone::Ok, "Seated position reset", "Forward is now where the headset faces."))
            }
            Update::Done(Task::TurnOff { device, name }, Ok(())) => {
                self.turning_off.asked(device, Instant::now());
                notices.push(Notice::new(Tone::Info, format!("Turning off the {}", name.to_lowercase()), "Its driver was asked to turn it off."));
            }
            Update::Done(_, Ok(())) => {}
            Update::Live(update) => self.live.apply(update),
            Update::Timing(samples, _next) => {
                // A restarted runtime numbers from 0 again.
                if let (Some(last), Some(first)) = (self.timing.back(), samples.first()) {
                    if first.seq <= last.seq {
                        self.timing.clear();
                    }
                }
                self.timing.extend(samples);
                while self.timing.len() > TIMING_LEN {
                    self.timing.pop_front();
                }
            }
            Update::Console(r) => {
                let (kind, text) = match r {
                    Ok(text) => (ConsoleKind::Output, text),
                    Err(text) => (ConsoleKind::Error, text),
                };
                // Commands run one after another, so this answers the oldest
                // one still waiting: it goes below that command, not below
                // the ones typed since.
                let waiting = self.console_pending.max(1) as usize;
                let command = self.console.iter().enumerate().rev().filter(|(_, l)| l.kind == ConsoleKind::Input).nth(waiting - 1).map(|(i, _)| i);
                self.console_pending = self.console_pending.saturating_sub(1);
                match command {
                    Some(i) => self.console.insert(i + 1, ConsoleLine { kind, text }),
                    // The console was cleared in the meantime.
                    None => self.console_line(kind, text),
                }
            }
            Update::Rtt(ms) => {
                self.rtt_ms.push_back(ms);
                while self.rtt_ms.len() > 120 {
                    self.rtt_ms.pop_front();
                }
            }
        }
        notices
    }

    /// Append console output.
    pub fn console_line(&mut self, kind: ConsoleKind, text: impl Into<String>) {
        self.console.push_back(ConsoleLine { kind, text: text.into() });
        while self.console.len() > CONSOLE_LEN {
            self.console.pop_front();
        }
    }

    fn name_of(&self, id: u32) -> String {
        self.device(id).map(display_name).unwrap_or_else(|| format!("Device {id}"))
    }

    /// What pops up for an event.  A warning is something the user can't see
    /// yet or has to act on: devices that come and go are in the status
    /// window, and so are the application that runs and the headset's tracking.
    fn notice_for(&mut self, event: &RuntimeEvent) -> Option<Notice> {
        match event {
            RuntimeEvent::DashboardOpened { .. } | RuntimeEvent::DashboardClosed { .. } => {
                self.live.dashboard = matches!(event, RuntimeEvent::DashboardOpened { .. });
                None
            }
            RuntimeEvent::DeviceAdded { device, .. } => Some(Notice::new(Tone::Info, format!("{} connected", self.name_of(device.0)), "")),
            RuntimeEvent::DeviceRemoved { device, .. } => Some(Notice::new(Tone::Info, format!("{} disconnected", self.name_of(device.0)), "")),
            RuntimeEvent::TrackingStateChanged { device, result, .. } => {
                let class = self.device(device.0).map(|d| d.descriptor.class);
                if matches!(class, Some(DeviceClass::TrackingReference)) {
                    return None;
                }
                let now = Instant::now();
                let recent = self.tracking_toast.get(&device.0).is_some_and(|t| now.duration_since(*t).as_secs() < 10);
                if recent {
                    return None;
                }
                let n = match result {
                    TrackingResult::Lost | TrackingResult::OutOfRange => Notice::new(
                        Tone::Info,
                        format!("{} lost tracking", self.name_of(device.0)),
                        "Check that nothing covers it and that it is in the tracked space.",
                    ),
                    _ => return None,
                };
                self.tracking_toast.insert(device.0, now);
                Some(n)
            }
            RuntimeEvent::HardwareConnected { name, .. } => Some(Notice::new(Tone::Info, format!("{name} plugged in"), "")),
            RuntimeEvent::HardwareDisconnected { name, .. } => Some(Notice::new(Tone::Info, format!("{name} unplugged"), "")),
            // Some say the same with every round.
            RuntimeEvent::ProviderError { provider, message } if !self.told_errors.insert((provider.clone(), message.clone())) => None,
            RuntimeEvent::ProviderError { provider, message } => {
                Some(Notice::new(Tone::Bad, format!("{provider} reported an error"), message.clone()))
            }
            RuntimeEvent::Notification { level, text } => {
                let tone = match level {
                    NotificationLevel::Info => Tone::Info,
                    NotificationLevel::Warning => Tone::Warn,
                    NotificationLevel::Error => Tone::Bad,
                };
                Some(Notice::new(tone, text.clone(), ""))
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Presentation helpers

/// Human name of a device.
pub fn display_name(dev: &DeviceSnapshot) -> String {
    let d = &dev.descriptor;
    match (d.class, d.handedness) {
        (DeviceClass::Controller, Some(Handedness::Left)) => "Left controller".into(),
        (DeviceClass::Controller, Some(Handedness::Right)) => "Right controller".into(),
        (DeviceClass::HeadMountedDisplay, _) => {
            if d.model.is_empty() {
                "Headset".into()
            } else {
                d.model.clone()
            }
        }
        _ => {
            if d.model.is_empty() {
                d.serial.clone()
            } else {
                d.model.clone()
            }
        }
    }
}

/// Short role name of a device.
pub fn role_name(dev: &DeviceSnapshot) -> &'static str {
    match dev.descriptor.class {
        DeviceClass::HeadMountedDisplay => "Headset",
        DeviceClass::Controller => "Controller",
        DeviceClass::GenericTracker => "Tracker",
        DeviceClass::TrackingReference => "Base station",
        DeviceClass::DisplayRedirect => "Display",
        DeviceClass::Accessory => "Accessory",
        DeviceClass::Unclassified => "Unclassified",
    }
}

/// Icon of a device role.
pub fn device_icon(dev: &DeviceSnapshot) -> &'static str {
    match dev.descriptor.class {
        DeviceClass::HeadMountedDisplay => icons::VIRTUAL_REALITY,
        DeviceClass::Controller => icons::GAME_CONTROLLER,
        DeviceClass::GenericTracker => icons::TARGET,
        DeviceClass::TrackingReference => icons::LIGHTHOUSE,
        DeviceClass::DisplayRedirect => icons::MONITOR,
        DeviceClass::Accessory | DeviceClass::Unclassified => icons::CUBE,
    }
}

/// Role color of a device.
pub fn device_color(p: &Palette, dev: &DeviceSnapshot) -> Color32 {
    match (dev.descriptor.class, dev.descriptor.handedness) {
        (DeviceClass::HeadMountedDisplay, _) => p.hmd,
        (DeviceClass::Controller, Some(Handedness::Right)) => p.right,
        (DeviceClass::Controller, _) => p.left,
        (DeviceClass::GenericTracker, _) => p.tracker,
        (DeviceClass::TrackingReference, _) => p.station,
        _ => p.text_dim,
    }
}

/// Status text and tone of a device's tracking.
pub fn tracking_status(dev: &DeviceSnapshot) -> (&'static str, Tone) {
    if !dev.connected {
        return ("Disconnected", Tone::Neutral);
    }
    match dev.pose.result {
        TrackingResult::Valid => ("Tracking", Tone::Ok),
        TrackingResult::Limited => ("Limited", Tone::Warn),
        TrackingResult::Calibrating => ("Calibrating", Tone::Info),
        TrackingResult::Uninitialized => ("Waiting", Tone::Neutral),
        TrackingResult::Lost => ("Lost", Tone::Bad),
        TrackingResult::OutOfRange => ("Out of range", Tone::Bad),
        TrackingResult::Error => ("Error", Tone::Bad),
    }
}

/// Sort key: headset, controllers (left first), base stations, trackers,
/// rest.  SteamVR's status window has the same order.
pub fn device_order(dev: &DeviceSnapshot) -> (u8, u8, String) {
    let class = match dev.descriptor.class {
        DeviceClass::HeadMountedDisplay => 0,
        DeviceClass::Controller => 1,
        DeviceClass::TrackingReference => 2,
        DeviceClass::GenericTracker => 3,
        _ => 4,
    };
    let hand = match dev.descriptor.handedness {
        Some(Handedness::Left) => 0,
        Some(Handedness::Right) => 1,
        _ => 2,
    };
    (class, hand, dev.descriptor.serial.clone())
}

/// "12 s", "4 min", "2 h 5 min".
pub fn short_duration(secs: f32) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

/// Describe an event for the activity log: icon, tone, text.
pub fn describe_event(model: &Model, event: &RuntimeEvent) -> (&'static str, Tone, String) {
    let name = |id: u32| model.device(id).map(display_name).unwrap_or_else(|| format!("Device {id}"));
    match event {
        RuntimeEvent::DeviceAdded { device, .. } => (icons::PLUGS_CONNECTED, Tone::Ok, format!("{} connected", name(device.0))),
        RuntimeEvent::DeviceRemoved { device, .. } => (icons::PLUGS, Tone::Warn, format!("{} disconnected", name(device.0))),
        RuntimeEvent::DeviceUpdated { device, .. } => (icons::ARROWS_CLOCKWISE, Tone::Neutral, format!("{} re-enumerated", name(device.0))),
        RuntimeEvent::TrackingStateChanged { device, result, .. } => {
            let tone = if result.is_valid() {
                Tone::Ok
            } else if result.is_lost() {
                Tone::Bad
            } else {
                Tone::Info
            };
            (icons::CROSSHAIR, tone, format!("{}: tracking {}", name(device.0), format!("{result:?}").to_lowercase()))
        }
        RuntimeEvent::PropertyChanged { device, property } => {
            (icons::ARROWS_CLOCKWISE, Tone::Neutral, format!("{}: property {property} changed", name(device.0)))
        }
        RuntimeEvent::DisplayChanged { device } => (icons::VIRTUAL_REALITY, Tone::Info, format!("{}: display changed", name(device.0))),
        RuntimeEvent::HardwareConnected { name, .. } => (icons::PLUGS_CONNECTED, Tone::Ok, format!("{name} plugged in")),
        RuntimeEvent::HardwareDisconnected { name, .. } => (icons::PLUGS, Tone::Warn, format!("{name} unplugged")),
        RuntimeEvent::DeviceActivated { device } => (icons::CHECK_CIRCLE, Tone::Ok, format!("{} available to apps", name(device.0))),
        RuntimeEvent::DeviceDeactivated { device } => (icons::EYE_SLASH, Tone::Neutral, format!("{} hidden from apps", name(device.0))),
        RuntimeEvent::SettingsChanged => (icons::GEAR_SIX, Tone::Neutral, "Settings changed".into()),
        RuntimeEvent::RoomDrawing { .. } => (icons::BOUNDING_BOX, Tone::Neutral, "Play area being drawn".into()),
        RuntimeEvent::RoomStatusChanged => (icons::BOUNDING_BOX, Tone::Neutral, "Room setup began, ended or moved".into()),
        RuntimeEvent::RoomChanged => (icons::BOUNDING_BOX, Tone::Neutral, "Room setup changed".into()),
        RuntimeEvent::DashboardOpened { .. } => (icons::SQUARES_FOUR, Tone::Neutral, "Dashboard opened".into()),
        RuntimeEvent::DashboardClosed { .. } => (icons::SQUARES_FOUR, Tone::Neutral, "Dashboard closed".into()),
        RuntimeEvent::ApplicationLaunched { app_key, .. } => {
            (icons::APP_WINDOW, Tone::Info, format!("{} connected", model.live.name_of(app_key)))
        },
        RuntimeEvent::ApplicationExited { app_key } => (icons::APP_WINDOW, Tone::Neutral, format!("{} exited", model.live.name_of(app_key))),
        RuntimeEvent::ShuttingDown => (icons::POWER, Tone::Warn, "Runtime shutting down".into()),
        RuntimeEvent::ProviderError { provider, message } => (icons::WARNING_CIRCLE, Tone::Bad, format!("{provider}: {message}")),
        RuntimeEvent::ProviderUnused { provider, message } => (icons::INFO, Tone::Info, format!("{provider}: {message}")),
        RuntimeEvent::BoundaryCrossed { device, distance } => {
            (icons::BOUNDING_BOX, Tone::Warn, format!("{} crossed the boundary ({:.2} m)", name(device.0), distance))
        }
        RuntimeEvent::Notification { level, text } => {
            let tone = match level {
                NotificationLevel::Info => Tone::Info,
                NotificationLevel::Warning => Tone::Warn,
                NotificationLevel::Error => Tone::Bad,
            };
            (icons::BELL, tone, text.clone())
        }
    }
}

/// A tracked device for tests.
#[cfg(test)]
pub fn test_device(id: u32, class: DeviceClass) -> DeviceSnapshot {
    use openvrx_core::device::{DeviceDescriptor, DeviceId};
    use openvrx_core::time::Timestamp;

    DeviceSnapshot {
        descriptor: DeviceDescriptor {
            id: DeviceId(id),
            class,
            serial: format!("TEST-{id}"),
            model: format!("{class:?}"),
            manufacturer: String::new(),
            tracking_system: String::new(),
            provider: "test".into(),
            firmware: String::new(),
            interfaces: Vec::new(),
            autospawn: true,
            handedness: None,
            appearance: Default::default(),
        },
        connected: true,
        pose: openvrx_core::pose::Pose { result: TrackingResult::Valid, ..Default::default() },
        input: Default::default(),
        battery: None,
        first_seen: Timestamp::ZERO,
        last_update: Timestamp::ZERO,
        activated: true,
        pose_updates: 0,
        display_modes: Vec::new(),
        quality: None,
        can_power_off: false,
        ipd: None,
    }
}

#[cfg(test)]
mod tests;
