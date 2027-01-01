//! The IPC protocol.
//!
//! Messages are length-prefixed JSON frames (4-byte little-endian length, then
//! the payload) over a reliable stream: a named pipe on Windows
//! (`\\.\pipe\openvrx-runtime`), a Unix domain socket everywhere else.  JSON
//! keeps the protocol inspectable (`openvrxctl` can drive it by hand) and the
//! message rate is low (devices, events, config), so the encoding cost is
//! irrelevant next to the debuggability.
//!
//! Every connection starts with a [`Hello`] handshake carrying the client's
//! protocol version; the daemon answers with [`HelloAck`] and only then serves
//! requests.  Version mismatches fail the connection instead of pretending.

mod camera;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use openvrx_core::device::DeviceSnapshot;
use openvrx_core::events::{RuntimeEvent, SetupPlace};
use openvrx_core::hardware::HardwareReport;
use openvrx_core::runtime::RuntimeState;
use openvrx_core::time::Timestamp;

use crate::room::RoomStatus;
use crate::session::{AppRequest, AppResponse};
use crate::status::{ApplicationEntry, CompositorStatus, RefreshTiming, SessionSummary};

pub use self::camera::{CameraLens, CameraPart, CameraStatus};

/// Protocol version.  Bumped whenever the wire format changes incompatibly.
///
/// v2: runtime info, diagnostics reports, extended device snapshots.
/// v4: application sessions ([`crate::session`]).
/// v6: lens corrections as one text.
pub const PROTOCOL_VERSION: u32 = 6;

/// Name of the IPC endpoint.
pub const ENDPOINT_NAME: &str = "openvrx-runtime";

/// Handshake sent by a client immediately after connecting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    /// Protocol version the client speaks.
    pub protocol_version: u32,
    /// What kind of client this is (affects which requests are allowed).
    pub client: ClientKind,
    /// Application key, for `ClientKind::Application` (used for profiles).
    #[serde(default)]
    pub app_key: String,
}

/// Kind of IPC client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientKind {
    /// The desktop UI (`openvrxctl`, `openvrx-ui`).
    ControlPanel,
    /// A VR application using the OpenVR compatibility layer.
    Application,
    /// A native OpenVR driver host process.
    Driver,
}

/// Handshake answer from the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloAck {
    /// Protocol version the daemon speaks.
    pub protocol_version: u32,
    /// Runtime identity string.
    pub runtime_name: String,
    /// Current runtime state.
    pub state: RuntimeState,
    /// Error message when the handshake failed.
    #[serde(default)]
    pub error: Option<String>,
}

/// Requests a client can make.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    /// List all devices with their latest state.
    GetDevices,
    /// Full snapshot of the runtime state.
    GetStatus,
    /// Read the runtime configuration.
    GetConfig,
    /// Replace the runtime configuration.  The section `headset_tracker` stays
    /// as it is: only the runtime changes it, when it is asked to with a
    /// [`crate::tools::ToolRequest`].
    SetConfig {
        /// TOML text of the new configuration.
        toml: String,
    },
    /// Subscribe to runtime events (the response stream carries them).
    Subscribe,
    /// Ask the runtime to run a device rescan.
    RescanDevices,
    /// Ask the runtime to shut down.
    Shutdown,
    /// Run tracking benchmarks and return the results.
    RunBenchmarks,
    /// Edit a device property (activation state).
    SetDeviceActivated {
        /// Device id.
        device: u32,
        /// Whether the device should be usable by applications.
        activated: bool,
    },
    /// Write a chaperone/boundary configuration.
    SetRoomSetup {
        /// TOML text of the room setup.
        toml: String,
    },
    /// Read the current room setup.
    GetRoomSetup,
    /// Somebody is drawing the edge of the room: show this line on the floor
    /// in the headset, and to everybody else who shows the room.  It goes
    /// away without points, or when it isn't sent again for some seconds.
    DrawRoom {
        /// Points of the line, x and z in the tracking space.
        line: Vec<[f32; 2]>,
        /// Height of the floor it is on, when that was just measured and
        /// isn't the room's yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        floor: Option<f32>,
        /// It can't be used the way it is.
        wrong: bool,
        /// Where it is drawn.  The line of one place isn't replaced or taken
        /// away by the other.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<SetupPlace>,
    },
    /// The room is being set up here, step by step, or isn't any more.  Has
    /// to be repeated: it is forgotten after some seconds.  While somebody
    /// else is at it, nothing changes; who it is, is in
    /// [`Response::RoomSetup`].
    SetUpRoom {
        /// Where.
        by: SetupPlace,
        /// It goes on.
        under_way: bool,
        /// Take it from somebody else.
        #[serde(default)]
        take_over: bool,
        /// The user has only left it, and can go on with it for some minutes.
        #[serde(default)]
        left: bool,
    },
    /// Describe the running runtime: providers, clients, paths, rates.
    GetRuntimeInfo,
    /// Write a diagnostics report (support bundle) and return its path.
    CreateReport,
    /// Runtime loop timing samples newer than sequence number `since`.
    GetTiming {
        /// Return samples with `seq >= since` (0 for everything kept).
        since: u64,
    },
    /// Run a console command (`help` lists them).
    DebugCommand {
        /// The command line.
        line: String,
    },
    /// Make the headset's current pose the seated zero pose.
    ResetSeatedOrigin,
    /// List the VR hardware plugged into the PC.
    GetHardware,
    /// Read the compositor's state.
    GetCompositor,
    /// Timing of display refreshes with `seq >= since`.
    GetFrameTiming {
        /// Sequence number to start at (0 for everything kept).
        since: u64,
    },
    /// List the programs that have a session.
    GetSessions,
    /// Ask a program to quit.
    QuitSession {
        /// Its session.
        session: u32,
    },
    /// End the process of a program that the user asked to quit and that
    /// didn't: one of [`Response::Sessions`]' `closing` that `can_end`.  Every
    /// other process is refused.
    EndApplication {
        /// Its process.
        pid: u32,
    },
    /// List the VR applications on this PC.
    GetApplications,
    /// Start a VR application so that it uses OpenVRX.
    LaunchApplication {
        /// Its key.
        key: String,
    },
    /// Take back a start: end the application that was started with
    /// [`Request::LaunchApplication`] and is still coming up.
    CancelLaunch {
        /// Its key.
        key: String,
    },
    /// Add a program to the VR applications.
    AddApplication {
        /// Full path of its file.
        path: String,
    },
    /// Take an application that the user added out of the list again.
    RemoveApplication {
        /// Its key.
        key: String,
    },
    /// Start an application together with the runtime, or don't any more.
    SetApplicationAutoLaunch {
        /// Its key.
        key: String,
        /// Start it?
        enabled: bool,
    },
    /// Open or close the dashboard in the headset.
    ShowDashboard {
        /// Open it?
        visible: bool,
    },
    /// How the headset's camera is.
    GetCamera,
    /// Show the headset's camera in the headset, or stop.
    ShowCamera {
        /// Show it?
        visible: bool,
    },
    /// Vibrate a controller or tracker so it can be told apart.
    IdentifyDevice {
        /// Device id.
        device: u32,
    },
    /// Have a controller or tracker turn itself off, as SteamVR's "Turn off
    /// controller" does: its driver is asked.  Answered once it was asked;
    /// the device is off when it disconnects (see [`crate::turn_off`]).
    TurnOffDevice {
        /// Device id.
        device: u32,
    },
    /// Start a driver again that was left out after its last starts: one of
    /// [`RuntimeInfo::left_out`].  Answered once it is about to.
    TryDriverAgain {
        /// Its name.
        driver: String,
    },
    /// Something a VR application asks for.
    App {
        /// What (nested, because it has tags of its own).
        app: AppRequest,
    },
    /// Something the PC app's device tools ask for: pairing, base stations,
    /// firmware (see [`crate::tools`]).
    Tool {
        /// What (nested, because it has tags of its own).
        tool: crate::tools::ToolRequest,
    },
}

/// Responses to requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "response", rename_all = "snake_case")]
pub enum Response {
    /// Failure with a human readable reason.
    Error {
        /// What went wrong.
        message: String,
    },
    /// Device list.
    Devices {
        /// Snapshots of every device.
        devices: Vec<DeviceSnapshot>,
    },
    /// Runtime status.
    Status {
        /// Current state.
        state: RuntimeState,
        /// Device count.
        device_count: usize,
        /// Runtime uptime in seconds.
        uptime_secs: f32,
        /// Build identity.
        build_id: String,
    },
    /// Configuration payload (TOML text).
    Config {
        /// The configuration as TOML.
        toml: String,
    },
    /// Room setup payload (TOML text).
    RoomSetup {
        /// The room setup as TOML.
        toml: String,
        /// Who sets it up, and where it belongs.
        #[serde(default)]
        status: RoomStatus,
    },
    /// Subscription accepted; events follow as [`IpcMessage::Event`].
    Subscribed,
    /// Runtime description.
    RuntimeInfo {
        /// The description.
        info: RuntimeInfo,
    },
    /// A diagnostics report was written.
    Report {
        /// Where the report was written.
        path: String,
    },
    /// Benchmark results.
    Benchmarks {
        /// One line per benchmark.
        results: Vec<BenchmarkLine>,
    },
    /// Runtime loop timing.
    Timing {
        /// Samples, oldest first.
        samples: Vec<TimingSample>,
        /// Sequence number to ask for next time.
        next: u64,
    },
    /// Output of a console command.
    DebugOutput {
        /// Whether the command succeeded.
        ok: bool,
        /// What it printed.
        text: String,
    },
    /// Request accepted, no payload.
    Ok,
    /// VR hardware plugged into the PC.
    Hardware {
        /// What was found.
        report: HardwareReport,
    },
    /// State of the compositor.
    Compositor {
        /// The state.
        status: CompositorStatus,
    },
    /// Timing of display refreshes.
    FrameTiming {
        /// Refreshes, oldest first.
        refreshes: Vec<RefreshTiming>,
        /// Sequence number to ask for next time.
        next: u64,
    },
    /// Programs that have a session.
    Sessions {
        /// One entry per session.
        sessions: Vec<SessionSummary>,
        /// What is to start as soon as the game before it is gone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting: Option<crate::switching::WaitingStart>,
        /// Programs that the user asked to quit and that are still there.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        closing: Vec<crate::switching::Closing>,
    },
    /// VR applications on this PC.
    Applications {
        /// One entry per application.
        applications: Vec<ApplicationEntry>,
    },
    /// Answer to [`Request::App`].
    App {
        /// The answer.
        app: AppResponse,
    },
    /// How the headset's camera is.
    Camera {
        /// Its state.
        status: CameraStatus,
    },
    /// Answer to [`Request::Tool`].
    Tool {
        /// The answer.
        tool: crate::tools::ToolResponse,
    },
}

/// One iteration of the runtime's housekeeping loop (which polls every
/// device provider), measured by the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TimingSample {
    /// Sequence number.
    pub seq: u64,
    /// Start of the iteration, milliseconds since the daemon started.
    pub at_ms: f64,
    /// Time since the previous iteration started, in milliseconds.
    pub interval_ms: f32,
    /// Time spent in the iteration (provider polling and registry
    /// updates), in milliseconds.
    pub work_ms: f32,
}

/// Description of the running runtime, for the control panel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuntimeInfo {
    /// Runtime name ("OpenVRX").
    pub runtime_name: String,
    /// Build identity.
    pub build_id: String,
    /// Daemon process id.
    pub pid: u32,
    /// Host description.
    pub host: String,
    /// Runtime state directory.
    pub runtime_dir: String,
    /// Configuration file in use.
    pub config_path: String,
    /// Daemon log file.
    pub log_path: String,
    /// Room setup file.
    pub room_setup_path: String,
    /// IPC endpoint.
    pub endpoint: String,
    /// Measured housekeeping loop rate (Hz).
    pub housekeeping_hz: f32,
    /// Device providers the runtime runs.
    pub providers: Vec<ProviderSummary>,
    /// Connected IPC clients (filled in by the server).
    pub clients: Vec<ClientSummary>,
    /// Native drivers: discovered manifests and their load state.
    pub native_drivers: Vec<NativeDriverSummary>,
    /// Whether loading native drivers is enabled in the configuration.
    pub native_drivers_enabled: bool,
    /// What the user should know: settings that couldn't be read, a driver
    /// that was left out because it crashed, …  In words to show.
    #[serde(default)]
    pub problems: Vec<String>,
    /// Drivers that aren't started any more, because their last starts went
    /// wrong.  [`Request::TryDriverAgain`] gives one another try.
    #[serde(default)]
    pub left_out: Vec<LeftOutDriver>,
}

/// A driver that isn't started any more, because its last starts went wrong.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LeftOutDriver {
    /// Its name.
    pub name: String,
    /// What went wrong, in words to show.  [`RuntimeInfo::problems`] has the
    /// same sentence.
    pub text: String,
}

/// One device provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderSummary {
    /// Stable provider id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Version string.
    pub version: String,
    /// True for simulated hardware.
    pub simulation: bool,
    /// Devices this provider currently owns.
    pub devices: usize,
}

/// One connected IPC client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientSummary {
    /// Server-assigned connection id.
    pub id: u64,
    /// Client kind from its handshake.
    pub kind: ClientKind,
    /// Application key from its handshake.
    pub app_key: String,
    /// Seconds since the client connected.
    pub connected_secs: f32,
}

/// One native (SteamVR-ABI) driver the runtime knows about.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeDriverSummary {
    /// Display name (manifest name, else binary).
    pub name: String,
    /// Library file name.
    pub binary: String,
    /// Directory the manifest lives in.
    pub directory: String,
    /// True when the driver is loaded and initialized.
    pub loaded: bool,
    /// True when the configuration selects it for loading.
    pub selected: bool,
    /// Interface versions the driver implements (when loaded).
    pub interfaces: Vec<String>,
    /// Interfaces it asked for that the runtime does not serve.
    pub refused: Vec<String>,
    /// Why it is not loaded, when it failed.
    pub error: Option<String>,
    /// It was to start again, but can only after a restart of the runtime.
    #[serde(default)]
    pub needs_restart: bool,
    /// It isn't run and nothing is wrong with that: it is turned off, or
    /// another headset's driver runs.
    #[serde(default)]
    pub unused: bool,
}

/// One benchmark result line for the UI/CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkLine {
    /// Scenario name.
    pub name: String,
    /// Judged metric value.
    pub value: f64,
    /// Metric name.
    pub metric: String,
    /// Threshold.
    pub threshold: f64,
    /// Whether it passed.
    pub passed: bool,
}

/// Any message on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcMessage {
    /// Client handshake.
    Hello(Hello),
    /// Daemon handshake answer.
    HelloAck(HelloAck),
    /// Client request, correlated by `id` so responses can be matched when a
    /// connection also carries event traffic.
    Request {
        /// Correlation id chosen by the client.
        id: u32,
        /// The request body.
        #[serde(flatten)]
        request: Request,
    },
    /// Daemon response.
    Response {
        /// Correlation id of the request being answered.
        id: u32,
        /// The response body.
        #[serde(flatten)]
        response: Response,
    },
    /// Runtime event (subscribers only).
    Event(RuntimeEvent),
}

/// Framing: 4-byte little-endian length, then the JSON payload.
pub const HEADER_BYTES: usize = 4;

/// Encode a message into a length-prefixed frame.
pub fn encode(message: &IpcMessage) -> Result<Vec<u8>, EncodeError> {
    let payload = serde_json::to_vec(message)?;
    let mut out = Vec::with_capacity(HEADER_BYTES + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode one frame, returning the message and the number of bytes consumed.
pub fn decode(buffer: &[u8]) -> Result<Option<(IpcMessage, usize)>, DecodeError> {
    if buffer.len() < HEADER_BYTES {
        return Ok(None);
    }
    let length = u32::from_le_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(DecodeError::FrameTooLarge(length));
    }
    if buffer.len() < HEADER_BYTES + length {
        return Ok(None);
    }
    let message: IpcMessage = serde_json::from_slice(&buffer[HEADER_BYTES..HEADER_BYTES + length])?;
    Ok(Some((message, HEADER_BYTES + length)))
}

/// Maximum accepted frame size (defensive: a malformed length must not be able
/// to make us allocate gigabytes).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Encoding errors.
#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    /// JSON serialization failed.
    #[error("cannot encode message: {0}")]
    Json(#[from] serde_json::Error),
}

/// Decoding errors.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    /// JSON deserialization failed.
    #[error("cannot decode message: {0}")]
    Json(#[from] serde_json::Error),
    /// The frame header claims an implausible size.
    #[error("frame length {0} exceeds the {MAX_FRAME_BYTES} byte limit")]
    FrameTooLarge(usize),
}

/// Environment variable that names a second, separate runtime.  Tests set
/// it, so that they neither disturb nor find the runtime the user runs.
pub const INSTANCE_VARIABLE: &str = "OPENVRX_INSTANCE";

/// Ending of every system-wide name: empty, or `.name` for the runtime that
/// [`INSTANCE_VARIABLE`] names.
pub fn instance_suffix() -> String {
    let name: String = std::env::var(INSTANCE_VARIABLE)
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if name.is_empty() {
        name
    } else {
        format!(".{name}")
    }
}

/// Name of the Windows object that exists while there is a runtime.
pub fn only_runtime_name() -> String {
    format!("Local\\OpenVRX-only-runtime{}", instance_suffix())
}

/// Endpoint address of the runtime daemon.
pub fn endpoint() -> Endpoint {
    Endpoint::default()
}

/// Where the daemon listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// Unix domain socket path (Linux, macOS).
    Unix(PathBuf),
    /// Named pipe name (Windows).
    NamedPipe(String),
}

impl Default for Endpoint {
    fn default() -> Self {
        #[cfg(windows)]
        {
            Endpoint::NamedPipe(format!(r"\\.\pipe\{ENDPOINT_NAME}{}", instance_suffix()))
        }
        #[cfg(not(windows))]
        {
            let dir = openvrx_core::logging::runtime_dir();
            Endpoint::Unix(dir.join(format!("{ENDPOINT_NAME}{}.sock", instance_suffix())))
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Endpoint::Unix(path) => write!(f, "unix:{}", path.display()),
            Endpoint::NamedPipe(name) => write!(f, "pipe:{name}"),
        }
    }
}

/// Convenience: timestamp conversion for IPC payloads.
pub fn now_timestamp() -> Timestamp {
    openvrx_core::time::TimeSource::now(openvrx_core::time::global_clock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let message = IpcMessage::Request {
            id: 1,
            request: Request::GetDevices,
        };
        let frame = encode(&message).unwrap();
        assert_eq!(
            u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize,
            frame.len() - HEADER_BYTES
        );
        let (decoded, consumed) = decode(&frame).unwrap().unwrap();
        assert_eq!(decoded, message);
        assert_eq!(consumed, frame.len());
    }

    #[test]
    fn a_driver_of_an_older_runtime_needs_no_restart() {
        let mut old = serde_json::to_value(NativeDriverSummary { needs_restart: true, ..Default::default() }).unwrap();
        old.as_object_mut().unwrap().remove("needs_restart").expect("it is sent");
        assert!(!serde_json::from_value::<NativeDriverSummary>(old).unwrap().needs_restart);
    }

    #[test]
    fn partial_frames_wait_for_more_data() {
        let frame = encode(&IpcMessage::Response {
            id: 1,
            response: Response::Ok,
        })
        .unwrap();
        assert!(decode(&frame[..HEADER_BYTES - 1]).unwrap().is_none());
        assert!(decode(&frame[..frame.len() - 1]).unwrap().is_none());
        assert!(decode(&frame).unwrap().is_some());
    }

    #[test]
    fn application_messages_survive_the_frame() {
        use crate::session::*;
        use openvrx_core::components::{ComponentInfo, ComponentKind, HapticEvent};
        use openvrx_core::properties::{id, PropertyValue};

        let requests = [
            // Has fields called `kind`, like the frame itself.
            AppRequest::OpenSession(SessionRequest {
                api: AppApi::OpenVr,
                kind: AppKind::Overlay,
                name: "Überlay".into(),
                executable: r"C:\a.exe".into(),
                app_key: "a.exe".into(),
            }),
            AppRequest::TriggerHaptic {
                index: 3,
                component: None,
                event: HapticEvent { duration_secs: 0.004, frequency_hz: 0.0, amplitude: 1.0 },
            },
            AppRequest::SetOverlay { overlay: 1, state: OverlayState::default() },
        ];
        for app in requests {
            let message = IpcMessage::Request { id: 9, request: Request::App { app } };
            let frame = encode(&message).unwrap();
            assert_eq!(decode(&frame).unwrap().unwrap().0, message);
        }

        let detail = DeviceDetail {
            index: 0,
            property_generation: 4,
            properties: [
                (id::SERIAL_NUMBER, PropertyValue::string("LHR-1")),
                (id::DISPLAY_FREQUENCY, PropertyValue::float(90.0)),
            ]
            .into_iter()
            .collect(),
            components: vec![ComponentInfo { path: "/input/trigger/value".into(), kind: ComponentKind::ScalarOneSided }],
        };
        let message = IpcMessage::Response {
            id: 9,
            response: Response::App { app: AppResponse::Device { device: Some(detail) } },
        };
        let frame = encode(&message).unwrap();
        assert_eq!(decode(&frame).unwrap().unwrap().0, message);
    }

    #[test]
    fn implausible_frame_lengths_are_rejected() {
        let mut buffer = vec![0u8; HEADER_BYTES];
        buffer.copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(matches!(
            decode(&buffer),
            Err(DecodeError::FrameTooLarge(_))
        ));
    }

    #[test]
    fn hello_handshake_serializes_with_its_variant() {
        let hello = IpcMessage::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            client: ClientKind::ControlPanel,
            app_key: String::new(),
        });
        let json = serde_json::to_string(&hello).unwrap();
        assert!(json.contains("\"kind\":\"hello\""), "{json}");
        let decoded: IpcMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, hello);
    }

    #[test]
    fn who_sets_the_room_up_may_be_left_out() {
        // As programs from before that wrote it.
        let read = |text: &str| serde_json::from_str::<Request>(text).unwrap();
        let line = read(r#"{"request":"draw_room","line":[[0.0,1.0]],"wrong":false}"#);
        assert_eq!(line, Request::DrawRoom { line: vec![[0.0, 1.0]], floor: None, wrong: false, by: None });
        let begun = read(r#"{"request":"set_up_room","by":"headset","under_way":true}"#);
        assert_eq!(begun, Request::SetUpRoom { by: SetupPlace::Headset, under_way: true, take_over: false, left: false });
        let room: Response = serde_json::from_str(r#"{"response":"room_setup","toml":"x = 1"}"#).unwrap();
        assert_eq!(room, Response::RoomSetup { toml: "x = 1".into(), status: RoomStatus::default() });
        let status = RoomStatus { set_up_by: Some(SetupPlace::Pc), left: true, space: Some("lighthouse:7".into()), dashboard: true };
        let room = Response::RoomSetup { toml: String::new(), status };
        assert_eq!(serde_json::from_str::<Response>(&serde_json::to_string(&room).unwrap()).unwrap(), room);
    }

    #[test]
    fn what_is_closing_may_be_left_out() {
        // As a runtime from before that writes it.
        let old: Response = serde_json::from_str(r#"{"response":"sessions","sessions":[]}"#).unwrap();
        let nothing = Response::Sessions { sessions: Vec::new(), waiting: None, closing: Vec::new() };
        assert_eq!(old, nothing);
        assert!(!serde_json::to_string(&nothing).unwrap().contains("closing"));
        let one = crate::switching::Closing { pid: 7, key: "a".into(), name: "A".into(), seconds: 9, in_vr: true, can_end: true };
        let some = Response::Sessions { sessions: Vec::new(), waiting: None, closing: vec![one] };
        assert_eq!(serde_json::from_str::<Response>(&serde_json::to_string(&some).unwrap()).unwrap(), some);
    }

    #[test]
    fn a_runtime_that_leaves_no_driver_out_need_not_say_so() {
        // As one from before that writes it.
        let mut text = serde_json::to_value(RuntimeInfo::default()).unwrap();
        text.as_object_mut().unwrap().remove("left_out").unwrap();
        assert_eq!(serde_json::from_value::<RuntimeInfo>(text).unwrap(), RuntimeInfo::default());
        let left_out = vec![LeftOutDriver { name: "sample".into(), text: "sample crashed twice while starting.".into() }];
        let info = RuntimeInfo { left_out, ..RuntimeInfo::default() };
        assert_eq!(serde_json::from_str::<RuntimeInfo>(&serde_json::to_string(&info).unwrap()).unwrap(), info);
    }

    #[test]
    fn requests_carry_correlation_ids() {
        let message = IpcMessage::Request {
            id: 42,
            request: Request::GetDevices,
        };
        let json = serde_json::to_string(&message).unwrap();
        assert!(json.contains("\"id\":42"), "{json}");
        assert!(json.contains("\"request\":\"get_devices\""), "{json}");
        let decoded: IpcMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, message);
    }

    #[test]
    #[cfg(windows)]
    fn endpoint_matches_platform_convention() {
        let endpoint = endpoint();
        let text = endpoint.to_string();
        match &endpoint {
            Endpoint::NamedPipe(name) => {
                assert!(name.starts_with(r"\\.\pipe"), "pipe name: {name}");
                assert!(text.starts_with("pipe:"), "{text}");
            }
            Endpoint::Unix(_) => unreachable!("windows builds use named pipes"),
        }
    }

    #[test]
    #[cfg(unix)]
    fn endpoint_matches_platform_convention() {
        let endpoint = endpoint();
        match endpoint {
            Endpoint::Unix(ref path) => {
                assert!(path.ends_with("openvrx-runtime.sock"));
                assert_eq!(endpoint.to_string(), format!("unix:{}", path.display()));
            }
            Endpoint::NamedPipe(_) => unreachable!("unix builds use sockets"),
        }
    }
}