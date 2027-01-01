//! Background worker that talks to the runtime over IPC.
//!
//! The UI thread never blocks on the pipe: it sends [`Command`]s and drains
//! [`Update`]s once per frame.  The worker keeps reconnecting while the
//! runtime is down, polls devices at a rate the UI chooses, and forwards
//! runtime events as they arrive.

mod worker;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use openvrx_core::events::RuntimeEvent;
use openvrx_core::runtime::RuntimeState;
use openvrx_core::DeviceSnapshot;
use openvrx_ipc::setting::SettingValue;
use openvrx_ipc::{BenchmarkLine, Endpoint, RuntimeInfo, TimingSample};
use tokio::sync::mpsc as tmpsc;

use crate::live::LiveUpdate;

/// How often to poll device state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollRate {
    /// Live views on screen (3D view, graphs): 30 Hz.
    Live,
    /// Visible but nothing animating: 6 Hz.
    Normal,
    /// Minimized or hidden: 1 Hz.
    Background,
}

impl PollRate {
    fn devices(self) -> Duration {
        match self {
            PollRate::Live => Duration::from_millis(33),
            PollRate::Normal => Duration::from_millis(166),
            PollRate::Background => Duration::from_millis(1000),
        }
    }
}

/// What the windows on screen show beyond the devices, and so has to be
/// asked for regularly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Watch {
    /// The timing of the runtime's own loop.
    pub loops: bool,
    /// The timing of the frames in the headset.
    pub frames: bool,
    /// The VR applications on this PC.
    pub applications: bool,
}

/// Requests from the UI.
#[derive(Debug, Clone)]
pub enum Command {
    /// Reconnect now / re-read everything.
    Refresh,
    /// Replace the runtime configuration (TOML).
    SetConfig(String),
    /// Replace the room setup (TOML).
    SetRoom(String),
    /// Show the line of the boundary that is being drawn in the headset, on a
    /// floor that was just measured or on the room's, and whether something
    /// is wrong with it; without points it is over.
    DrawRoom(Vec<[f32; 2]>, Option<f32>, bool),
    /// Whether the room is being set up here.
    SetUpRoom(openvrx_room_setup::Told),
    /// Make a device available to applications or not.
    SetActivated(u32, bool),
    /// Ask providers to rescan.
    Rescan,
    /// Run the tracking benchmarks.
    Benchmarks,
    /// Write a support report.
    Report,
    /// Stop the runtime.
    Shutdown,
    /// Change the device poll rate.
    SetRate(PollRate),
    /// What to ask for regularly.
    Watch(Watch),
    /// Run a debug console command.
    Console(String),
    /// Reset the seated position to the headset's current pose.
    ResetSeated,
    /// Look for VR applications again.
    ListApplications,
    /// Start a VR application.
    Launch {
        /// Its key.
        key: String,
        /// Its name, for what the user is told.
        name: String,
    },
    /// Take back the start of a VR application.
    CancelLaunch {
        /// Its key.
        key: String,
        /// Its name, for what the user is told.
        name: String,
    },
    /// Add a program to the VR applications.
    AddApplication(std::path::PathBuf),
    /// Remove an application that the user added.
    RemoveApplication {
        /// Its key.
        key: String,
        /// Its name, for what the user is told.
        name: String,
    },
    /// Start an application together with the runtime, or don't any more.
    AutoLaunch {
        /// Its key.
        key: String,
        /// Its name, for what the user is told.
        name: String,
        /// Start it?
        enabled: bool,
    },
    /// Ask a running application to quit.
    Quit {
        /// Number of its session.
        session: u32,
        /// Its name, for what the user is told.
        name: String,
    },
    /// Open or close the dashboard in the headset.
    ShowDashboard(bool),
    /// Show the headset's camera in the headset, or stop.
    ShowCamera(bool),
    /// Make a device vibrate, so that the user can tell which one it is.
    Identify {
        /// Its number.
        device: u32,
        /// Its name, for what the user is told.
        name: String,
    },
    /// Start a driver again that was left out after its last starts.
    TryDriver(String),
    /// Ask the driver of a controller or tracker to turn it off.  It is off
    /// once it disconnects; see `openvrx_ipc::turn_off`.
    TurnOff {
        /// Its number.
        device: u32,
        /// Its name, for what the user is told.
        name: String,
    },
    /// Read a setting by SteamVR's section and name, as drivers and
    /// programs see it.  The answer goes to `reply`: the value, `None` when
    /// it has none, or why it can't be read.
    GetSetting {
        /// Its section, such as `trackers`.
        section: String,
        /// Its name.
        key: String,
        /// Where the answer goes.
        reply: mpsc::Sender<Result<Option<SettingValue>, String>>,
    },
    /// Ask what a device tool needs (pairing, base stations, firmware; see
    /// `openvrx_ipc::tools`).  Runs beside the polling, as some take
    /// seconds.  The answer goes to `reply`.
    Tool {
        /// The question.
        request: openvrx_ipc::tools::ToolRequest,
        /// Where the answer goes: `None` for a plain yes.
        reply: mpsc::Sender<Result<Option<openvrx_ipc::tools::ToolResponse>, String>>,
    },
    /// Change a setting by SteamVR's section and name.  The user is told
    /// when that doesn't work.
    SetSetting {
        /// Its section.
        section: String,
        /// Its name.
        key: String,
        /// The new value.
        value: SettingValue,
        /// What it does, in words that fit after "Couldn't".
        what: &'static str,
    },
}

/// What a command without an answer of its own was about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    SaveSettings,
    SaveRoom,
    Availability,
    Rescan,
    StopRuntime,
    ResetSeated,
    Launch(String),
    CancelLaunch(String),
    AddApplication(String),
    RemoveApplication(String),
    AutoLaunch(String),
    Quit(String),
    ShowDashboard(bool),
    ShowCamera(bool),
    Identify(String),
    /// Start this driver again.
    TryDriver(String),
    /// A device's driver was asked to turn it off.
    TurnOff {
        /// Its number.
        device: u32,
        /// Its name.
        name: String,
    },
    /// Anything else, in words that fit after "Couldn't".
    Other(&'static str),
}

impl std::fmt::Display for Task {
    /// In words that fit after "Couldn't".
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Task::SaveSettings => f.write_str("save settings"),
            Task::SaveRoom => f.write_str("save room setup"),
            Task::Availability => f.write_str("change device availability"),
            Task::Rescan => f.write_str("rescan devices"),
            Task::StopRuntime => f.write_str("stop the runtime"),
            Task::ResetSeated => f.write_str("reset the seated position"),
            Task::Launch(name) => write!(f, "start {name}"),
            Task::CancelLaunch(name) => write!(f, "take back the start of {name}"),
            Task::AddApplication(file) => write!(f, "add {file}"),
            Task::RemoveApplication(name) => write!(f, "remove {name}"),
            Task::AutoLaunch(name) => write!(f, "change when {name} starts"),
            Task::Quit(name) => write!(f, "quit {name}"),
            Task::ShowDashboard(true) => f.write_str("open the dashboard"),
            Task::ShowDashboard(false) => f.write_str("close the dashboard"),
            Task::ShowCamera(true) => f.write_str("show the camera"),
            Task::ShowCamera(false) => f.write_str("hide the camera"),
            Task::Identify(name) => write!(f, "make the {name} vibrate"),
            Task::TryDriver(name) => write!(f, "start the driver {name}"),
            Task::TurnOff { name, .. } => write!(f, "turn off the {name}"),
            Task::Other(what) => f.write_str(what),
        }
    }
}

/// Connection to the runtime.
#[derive(Debug, Clone, PartialEq)]
pub enum Conn {
    /// Trying to connect.
    Connecting,
    /// Connected and handshaken.
    Connected,
    /// Not reachable.
    Down(String),
}

/// Data and results flowing to the UI.
#[derive(Debug, Clone)]
pub enum Update {
    /// Connection state changed.
    Conn(Conn),
    /// Runtime status.
    Status { state: RuntimeState, uptime_secs: f32, build_id: String },
    /// Latest device snapshots.
    Devices(Vec<DeviceSnapshot>, Instant),
    /// Runtime description.
    Info(Box<RuntimeInfo>),
    /// Runtime configuration TOML.
    Config(String),
    /// Room setup TOML, who sets it up, and where it belongs.
    Room(String, openvrx_ipc::room::RoomStatus),
    /// A runtime event.
    Event(RuntimeEvent),
    /// The benchmark suite started.
    BenchStarted,
    /// Benchmark results.
    Benchmarks(Result<Vec<BenchmarkLine>, String>),
    /// The runtime wrote its part of a problem report, or couldn't.
    Report(Result<String, String>),
    /// Outcome of a command without payload.
    Done(Task, Result<(), String>),
    /// Round-trip time of the last device poll.
    Rtt(f32),
    /// New loop timing samples and the next sequence number.
    Timing(Vec<TimingSample>, u64),
    /// Answer to a console command.
    Console(Result<String, String>),
    /// News about hardware, the compositor and applications.
    Live(LiveUpdate),
}

/// Handle to the worker thread.
pub struct Backend {
    commands: tmpsc::UnboundedSender<Command>,
    updates: mpsc::Receiver<Update>,
}

impl Backend {
    /// Start the worker, which talks to the runtime at `endpoint`; `ctx` is
    /// woken whenever new data arrives.
    pub fn start(ctx: egui::Context, endpoint: Endpoint) -> Backend {
        let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel();
        let (up_tx, up_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("openvrx-ipc".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime for the IPC worker");
                rt.block_on(worker::work(ctx, endpoint, cmd_rx, up_tx));
            })
            .expect("spawn IPC worker");
        Backend { commands: cmd_tx, updates: up_rx }
    }

    /// Without a runtime: a test says what it tells.
    #[cfg(test)]
    pub fn scripted() -> (Backend, mpsc::Sender<Update>) {
        let (commands, _) = tmpsc::unbounded_channel();
        let (told, updates) = mpsc::channel();
        (Backend { commands, updates }, told)
    }

    /// Queue a command.
    pub fn send(&self, cmd: Command) {
        if self.commands.send(cmd).is_err() {
            tracing::error!("the thread that talks to the runtime has ended");
        }
    }

    /// Everything that arrived since the last call.
    pub fn drain(&self) -> Vec<Update> {
        self.updates.try_iter().collect()
    }
}

#[cfg(test)]
mod tests;
