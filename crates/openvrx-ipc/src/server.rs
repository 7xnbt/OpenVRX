//! IPC server: the daemon side of the protocol.
//!
//! The daemon implements a [`Service`] trait; the server owns the socket, the
//! handshake and the per-connection loops.  Keeping the service behind a trait
//! means integration tests run the same server against a fake runtime, and the
//! daemon runs it against the real one.
//!
//! Each connection is split into halves.  A writer task owns the write half
//! and drains one queue that carries both responses and events, so frames are
//! never interleaved and a read is never cancelled half-way through a frame.
//! Requests are dispatched concurrently: a slow request (the benchmark suite)
//! does not hold up the device polling that shares the connection.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use openvrx_core::events::{RuntimeEvent, SetupPlace};
use openvrx_core::runtime::RuntimeState;
use openvrx_core::time::Timestamp;

use crate::protocol::{
    CameraStatus, ClientKind, ClientSummary, Endpoint, HelloAck, IpcMessage, Request, Response, RuntimeInfo,
};
use crate::room::RoomStatus;
use crate::session::{AppErrorCode, AppRequest, AppResponse};
use crate::status::{ApplicationEntry, CompositorStatus, RefreshTiming, SessionSummary};
use crate::transport::{read_message, write_message, Listener, ServerStream, TransportError};

/// Who is on the other end of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIdentity {
    /// Number of the connection, never reused.
    pub connection: u64,
    /// Kind from the handshake.
    pub kind: ClientKind,
    /// Application key from the handshake.
    pub app_key: String,
    /// Process, as the operating system reports it.
    pub pid: Option<u32>,
}

/// What the daemon exposes to IPC clients.
#[async_trait::async_trait]
pub trait Service: Send + Sync + 'static {
    /// Runtime state, device count, uptime and build identity.
    async fn status(&self) -> (RuntimeState, usize, f32, String);
    /// All devices and their latest state.
    async fn devices(&self) -> Vec<openvrx_core::device::DeviceSnapshot>;
    /// Current configuration as TOML.
    async fn config_toml(&self) -> Result<String, String>;
    /// Replace the configuration.
    async fn set_config_toml(&self, toml: &str) -> Result<(), String>;
    /// Current room setup as TOML.
    async fn room_setup_toml(&self) -> Result<String, String>;
    /// Replace the room setup.
    async fn set_room_setup_toml(&self, toml: &str) -> Result<(), String>;
    /// Who sets the room up, and where it belongs.
    async fn room_status(&self) -> RoomStatus {
        RoomStatus::default()
    }
    /// Show the line of somebody who is drawing the edge of the room.
    async fn draw_room(&self, line: Vec<[f32; 2]>, floor: Option<f32>, wrong: bool, by: Option<SetupPlace>) -> Result<(), String> {
        let _ = (line, floor, wrong, by);
        Err("this runtime can't show the line that is drawn".into())
    }
    /// The room is being set up somewhere, or isn't any more.  `left`: the
    /// user can still go on with it.
    async fn set_up_room(&self, by: SetupPlace, under_way: bool, take_over: bool, left: bool) -> Result<(), String> {
        let _ = (by, under_way, take_over, left);
        Err("this runtime doesn't keep who sets the room up".into())
    }
    /// Ask the runtime to rescan hardware.
    async fn rescan_devices(&self) -> Result<(), String>;
    /// Run the tracking benchmarks.
    async fn run_benchmarks(&self) -> Result<Vec<crate::protocol::BenchmarkLine>, String>;
    /// Shut the runtime down.
    async fn shutdown(&self) -> Result<(), String>;
    /// Activate or deactivate a device for applications.
    async fn set_device_activated(&self, device: u32, activated: bool) -> Result<(), String>;
    /// Describe the runtime (the server adds the connected clients).
    async fn runtime_info(&self) -> RuntimeInfo {
        RuntimeInfo::default()
    }
    /// Write a diagnostics report and return its path.
    async fn create_report(&self) -> Result<String, String> {
        Err("this runtime does not write diagnostics reports".into())
    }
    /// Loop timing samples with `seq >= since`, and the next sequence number.
    async fn timing(&self, since: u64) -> (Vec<crate::protocol::TimingSample>, u64) {
        (Vec::new(), since)
    }
    /// Run a console command; `Ok` and `Err` both carry printable text.
    async fn debug_command(&self, line: &str) -> Result<String, String> {
        let _ = line;
        Err("this runtime has no debug console".into())
    }
    /// Make the headset's current pose the seated zero pose.
    async fn reset_seated_origin(&self) -> Result<(), String> {
        Err("this runtime cannot reset the seated position".into())
    }
    /// VR hardware plugged into the PC.
    async fn hardware(&self) -> Result<openvrx_core::hardware::HardwareReport, String> {
        Err("this runtime does not look for hardware".into())
    }
    /// State of the compositor.
    async fn compositor(&self) -> CompositorStatus {
        CompositorStatus { problem: Some("this runtime has no compositor".into()), ..Default::default() }
    }
    /// Display refreshes with `seq >= since`, and the next sequence number.
    async fn frame_timing(&self, since: u64) -> (Vec<RefreshTiming>, u64) {
        (Vec::new(), since)
    }
    /// Programs that have a session.
    async fn sessions(&self) -> Vec<SessionSummary> {
        Vec::new()
    }
    /// What is to start as soon as the game before it is gone.
    async fn waiting_start(&self) -> Option<crate::switching::WaitingStart> {
        None
    }
    /// Ask a program to quit.
    async fn quit_session(&self, session: u32) -> Result<(), String> {
        Err(format!("there is no session {session}"))
    }
    /// Programs that the user asked to quit and that are still there.
    async fn closing(&self) -> Vec<crate::switching::Closing> {
        Vec::new()
    }
    /// End the process of one of those.
    async fn end_application(&self, pid: u32) -> Result<(), String> {
        Err(format!("the process {pid} wasn't asked to quit"))
    }
    /// VR applications on this PC.
    async fn applications(&self) -> Result<Vec<ApplicationEntry>, String> {
        Err("this runtime does not look for applications".into())
    }
    /// Start a VR application.
    async fn launch_application(&self, key: &str) -> Result<(), String> {
        Err(format!("this runtime cannot start {key}"))
    }
    /// End an application that is still being started.
    async fn cancel_launch(&self, key: &str) -> Result<(), String> {
        Err(format!("this runtime isn't starting {key}"))
    }
    /// Add a program to the VR applications.
    async fn add_application(&self, path: &str) -> Result<(), String> {
        Err(format!("this runtime cannot add {path}"))
    }
    /// Remove an application that the user added.
    async fn remove_application(&self, key: &str) -> Result<(), String> {
        Err(format!("there is no application {key}"))
    }
    /// Start an application together with the runtime, or don't any more.
    async fn set_application_auto_launch(&self, key: &str, _enabled: bool) -> Result<(), String> {
        Err(format!("there is no application {key}"))
    }
    /// Open or close the dashboard.
    async fn show_dashboard(&self, visible: bool) -> Result<(), String> {
        let _ = visible;
        Err("this runtime has no dashboard".into())
    }
    /// The headset's camera, if this runtime has one.
    fn camera(&self) -> Option<Arc<openvrx_core::camera::CameraFeed>> {
        None
    }
    /// Vibrate a device.
    async fn identify_device(&self, device: u32) -> Result<(), String> {
        Err(format!("device {device} cannot vibrate"))
    }
    /// Ask a device's driver to turn it off.
    async fn turn_off_device(&self, device: u32) -> Result<(), String> {
        Err(format!("device {device} can't be turned off"))
    }
    /// Start a driver again that was left out after its last starts.
    async fn try_driver_again(&self, driver: &str) -> Result<(), String> {
        Err(format!("this runtime has no driver {driver}"))
    }
    /// Handle a request of a VR application.  The requests of one connection
    /// arrive one at a time and in order.
    async fn app_request(&self, client: &ClientIdentity, request: AppRequest) -> AppResponse {
        let _ = (client, request);
        AppResponse::failed(AppErrorCode::NotImplemented, "this runtime does not run applications")
    }
    /// Do what a device tool of the PC app asks (see [`crate::tools`]).
    /// `None` is answered as [`Response::Ok`].
    async fn tool(&self, request: crate::tools::ToolRequest) -> Result<Option<crate::tools::ToolResponse>, String> {
        let _ = request;
        Err("this runtime has no device tools".into())
    }
    /// A connection ended; everything it owned should go.
    async fn client_gone(&self, client: &ClientIdentity) {
        let _ = client;
    }
}

/// How long a client may take to introduce itself.
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Requests that change the runtime for everybody.  A VR application has no
/// business making them, so one that does gets an error.
fn is_administration(request: &Request) -> bool {
    matches!(
        request,
        Request::SetConfig { .. }
            | Request::SetRoomSetup { .. }
            | Request::DrawRoom { .. }
            | Request::SetUpRoom { .. }
            | Request::Shutdown
            | Request::DebugCommand { .. }
            | Request::SetDeviceActivated { .. }
            | Request::TurnOffDevice { .. }
            | Request::TryDriverAgain { .. }
            | Request::LaunchApplication { .. }
            | Request::CancelLaunch { .. }
            | Request::AddApplication { .. }
            | Request::RemoveApplication { .. }
            | Request::SetApplicationAutoLaunch { .. }
            | Request::QuitSession { .. }
            | Request::EndApplication { .. }
            | Request::RunBenchmarks
            | Request::CreateReport
            | Request::Tool { .. }
    )
}

/// Run the server on the default endpoint until `shutdown` fires.
pub async fn serve(
    service: Arc<dyn Service>,
    hub: ServerHub,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    serve_at(crate::protocol::endpoint(), service, hub, shutdown).await
}

/// Run the server on `endpoint` until `shutdown` fires; each connection is
/// handled in its own task.
pub async fn serve_at(
    endpoint: Endpoint,
    service: Arc<dyn Service>,
    hub: ServerHub,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let listener = Listener::bind(&endpoint)
        .await
        .map_err(|e| e.to_string())?;
    tracing::info!(endpoint = %listener.endpoint(), "ipc server listening");
    let mut shutdown = shutdown;
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    tracing::info!("ipc server shutting down");
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok(stream) => {
                        let service = Arc::clone(&service);
                        let hub = hub.clone();
                        tokio::spawn(async move {
                            if let Err(err) = handle_connection(service, stream, hub).await {
                                tracing::debug!(error = %err, "ipc connection ended");
                            }
                        });
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to accept an ipc connection");
                        // Do not spin if accepting keeps failing.
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Shared server state the daemon keeps a handle to: event subscribers and
/// the connected clients.
#[derive(Debug, Clone, Default)]
pub struct ServerHub {
    /// Event fan-out.
    pub subscribers: Subscribers,
    /// Connected clients.
    pub clients: Clients,
}

/// Registry of event subscribers so the runtime can fan events out.
#[derive(Debug, Clone, Default)]
pub struct Subscribers {
    inner: Arc<tokio::sync::Mutex<Vec<tokio::sync::mpsc::UnboundedSender<RuntimeEvent>>>>,
}

impl Subscribers {
    /// Register a new subscriber; returns the receiver.
    pub async fn subscribe(&self) -> tokio::sync::mpsc::UnboundedReceiver<RuntimeEvent> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.inner.lock().await.push(tx);
        rx
    }

    /// Publish an event to every subscriber; closed ones are dropped.
    pub async fn publish(&self, event: RuntimeEvent) {
        let mut inner = self.inner.lock().await;
        inner.retain(|tx| tx.send(event.clone()).is_ok());
    }

    /// Number of live subscribers.
    pub async fn len(&self) -> usize {
        self.inner.lock().await.len()
    }

    /// True when nobody is listening.
    pub async fn is_empty(&self) -> bool {
        self.len().await == 0
    }
}

/// One connected client.
#[derive(Debug, Clone)]
struct ClientEntry {
    kind: ClientKind,
    app_key: String,
    since: std::time::Instant,
}

/// Registry of connected clients (for the control panel's "connected
/// applications" view).
#[derive(Debug, Clone, Default)]
pub struct Clients {
    inner: Arc<std::sync::Mutex<BTreeMap<u64, ClientEntry>>>,
    next: Arc<AtomicU64>,
}

impl Clients {
    fn register(&self, kind: ClientKind, app_key: String) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.inner.lock().unwrap().insert(
            id,
            ClientEntry {
                kind,
                app_key,
                since: std::time::Instant::now(),
            },
        );
        id
    }

    fn unregister(&self, id: u64) {
        self.inner.lock().unwrap().remove(&id);
    }

    /// Snapshot of every connected client.
    pub fn list(&self) -> Vec<ClientSummary> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .map(|(id, entry)| ClientSummary {
                id: *id,
                kind: entry.kind,
                app_key: entry.app_key.clone(),
                connected_secs: entry.since.elapsed().as_secs_f32(),
            })
            .collect()
    }
}

/// One client connection: handshake, then interleaved requests and events.
async fn handle_connection(
    service: Arc<dyn Service>,
    stream: ServerStream,
    hub: ServerHub,
) -> Result<(), String> {
    let pid = stream.client_pid();
    let (mut reader, mut writer) = tokio::io::split(stream);
    // Handshake first.  A client that says nothing must not keep one of the
    // limited pipe instances forever.
    let hello = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_message(&mut reader))
        .await
        .map_err(|_| "the client didn't introduce itself in time".to_owned())?;
    let hello = match hello.map_err(|e| e.to_string())? {
        Some(IpcMessage::Hello(hello)) => hello,
        Some(other) => return Err(format!("expected hello, got {other:?}")),
        None => return Ok(()),
    };
    let (state, ..) = service.status().await;
    if hello.protocol_version != crate::protocol::PROTOCOL_VERSION {
        write_message(
            &mut writer,
            &IpcMessage::HelloAck(HelloAck {
                protocol_version: crate::protocol::PROTOCOL_VERSION,
                runtime_name: "OpenVRX".into(),
                state,
                error: Some(format!(
                    "protocol mismatch: the runtime speaks {}, this client speaks {} \
                     (update OpenVRX so both come from the same build)",
                    crate::protocol::PROTOCOL_VERSION,
                    hello.protocol_version
                )),
            }),
        )
        .await
        .map_err(|e| e.to_string())?;
        return Err("protocol mismatch".into());
    }
    write_message(
        &mut writer,
        &IpcMessage::HelloAck(HelloAck {
            protocol_version: crate::protocol::PROTOCOL_VERSION,
            runtime_name: "OpenVRX".into(),
            state,
            error: None,
        }),
    )
    .await
    .map_err(|e| e.to_string())?;

    let client_id = hub.clients.register(hello.client, hello.app_key.clone());
    let identity = ClientIdentity { connection: client_id, kind: hello.client, app_key: hello.app_key.clone(), pid };
    let (outgoing, mut queue) = tokio::sync::mpsc::unbounded_channel::<IpcMessage>();
    let writer_task = tokio::spawn(async move {
        while let Some(message) = queue.recv().await {
            if let Err(err) = write_message(&mut writer, &message).await {
                tracing::debug!(error = %err, "ipc writer stopped");
                break;
            }
        }
    });

    // Applications' requests depend on each other (create, then change), so
    // they are handled in order, unlike the rest.
    let (app_requests, mut app_queue) = tokio::sync::mpsc::unbounded_channel::<(u32, AppRequest)>();
    let app_task = tokio::spawn({
        let (service, identity, tx) = (Arc::clone(&service), identity.clone(), outgoing.clone());
        async move {
            while let Some((id, request)) = app_queue.recv().await {
                let app = service.app_request(&identity, request).await;
                let _ = tx.send(IpcMessage::Response { id, response: Response::App { app } });
            }
            service.client_gone(&identity).await;
        }
    });

    let mut forwarder: Option<tokio::task::JoinHandle<()>> = None;
    let outcome = loop {
        let message = match read_message(&mut reader).await {
            Ok(Some(message)) => message,
            Ok(None) => break Ok(()),
            // Often a number that isn't one, which JSON can't express.  A
            // program must not lose everything it has because of that.
            Err(TransportError::Undecodable { request: Some(id), app, reason }) => {
                tracing::warn!(client = client_id, app = identity.app_key, reason, "a request makes no sense");
                let message = format!("the request makes no sense: {reason}");
                let response = if app {
                    Response::App { app: AppResponse::failed(AppErrorCode::Invalid, message) }
                } else {
                    Response::Error { message }
                };
                let _ = outgoing.send(IpcMessage::Response { id, response });
                continue;
            }
            Err(err) => break Err(err.to_string()),
        };
        let IpcMessage::Request { id, request } = message else {
            break Err(format!("unexpected message from client: {message:?}"));
        };
        let request = match request {
            Request::App { app } => {
                let _ = app_requests.send((id, app));
                continue;
            }
            other => other,
        };
        if identity.kind == ClientKind::Application && is_administration(&request) {
            let message = "applications may not change the runtime".to_owned();
            let _ = outgoing.send(IpcMessage::Response { id, response: Response::Error { message } });
            continue;
        }
        if matches!(request, Request::Subscribe) && forwarder.is_none() {
            let mut events = hub.subscribers.subscribe().await;
            let tx = outgoing.clone();
            forwarder = Some(tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    if tx.send(IpcMessage::Event(event)).is_err() {
                        break;
                    }
                }
            }));
        }
        let service = Arc::clone(&service);
        let hub = hub.clone();
        let tx = outgoing.clone();
        tokio::spawn(async move {
            let response = dispatch(&service, &hub, request).await;
            let _ = tx.send(IpcMessage::Response { id, response });
        });
    };

    hub.clients.unregister(client_id);
    if let Some(forwarder) = forwarder {
        forwarder.abort();
    }
    // Ends the queue; its task then tells the service that the client left.
    drop(app_requests);
    if app_task.await.is_err() {
        tracing::error!(client = client_id, "handling an application's request panicked");
        service.client_gone(&identity).await;
    }
    drop(outgoing);
    // Let in-flight responses drain; the writer ends when every sender is gone.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), writer_task).await;
    outcome
}

/// Dispatch a request to the service.
async fn dispatch(service: &Arc<dyn Service>, hub: &ServerHub, request: Request) -> Response {
    match request {
        Request::GetDevices => Response::Devices {
            devices: service.devices().await,
        },
        Request::GetStatus => {
            let (state, count, uptime, build) = service.status().await;
            Response::Status {
                state,
                device_count: count,
                uptime_secs: uptime,
                build_id: build,
            }
        }
        Request::GetConfig => match service.config_toml().await {
            Ok(toml) => Response::Config { toml },
            Err(message) => Response::Error { message },
        },
        Request::SetConfig { toml } => match service.set_config_toml(&toml).await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::GetRoomSetup => match service.room_setup_toml().await {
            Ok(toml) => Response::RoomSetup { toml, status: service.room_status().await },
            Err(message) => Response::Error { message },
        },
        Request::SetRoomSetup { toml } => match service.set_room_setup_toml(&toml).await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::DrawRoom { line, floor, wrong, by } => match service.draw_room(line, floor, wrong, by).await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::SetUpRoom { by, under_way, take_over, left } => match service.set_up_room(by, under_way, take_over, left).await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::Subscribe => Response::Subscribed,
        Request::RescanDevices => match service.rescan_devices().await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::RunBenchmarks => match service.run_benchmarks().await {
            Ok(results) => Response::Benchmarks { results },
            Err(message) => Response::Error { message },
        },
        Request::Shutdown => match service.shutdown().await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::SetDeviceActivated { device, activated } => {
            match service.set_device_activated(device, activated).await {
                Ok(()) => Response::Ok,
                Err(message) => Response::Error { message },
            }
        }
        Request::GetRuntimeInfo => {
            let mut info = service.runtime_info().await;
            info.clients = hub.clients.list();
            Response::RuntimeInfo { info }
        }
        Request::CreateReport => match service.create_report().await {
            Ok(path) => Response::Report { path },
            Err(message) => Response::Error { message },
        },
        Request::GetTiming { since } => {
            let (samples, next) = service.timing(since).await;
            Response::Timing { samples, next }
        }
        Request::DebugCommand { line } => match service.debug_command(&line).await {
            Ok(text) => Response::DebugOutput { ok: true, text },
            Err(text) => Response::DebugOutput { ok: false, text },
        },
        Request::ResetSeatedOrigin => match service.reset_seated_origin().await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::GetHardware => match service.hardware().await {
            Ok(report) => Response::Hardware { report },
            Err(message) => Response::Error { message },
        },
        Request::GetCompositor => Response::Compositor { status: service.compositor().await },
        Request::GetFrameTiming { since } => {
            let (refreshes, next) = service.frame_timing(since).await;
            Response::FrameTiming { refreshes, next }
        }
        Request::GetSessions => Response::Sessions {
            sessions: service.sessions().await,
            waiting: service.waiting_start().await,
            closing: service.closing().await,
        },
        Request::QuitSession { session } => done(service.quit_session(session).await),
        Request::EndApplication { pid } => done(service.end_application(pid).await),
        Request::GetApplications => match service.applications().await {
            Ok(applications) => Response::Applications { applications },
            Err(message) => Response::Error { message },
        },
        Request::LaunchApplication { key } => done(service.launch_application(&key).await),
        Request::CancelLaunch { key } => done(service.cancel_launch(&key).await),
        Request::AddApplication { path } => done(service.add_application(&path).await),
        Request::RemoveApplication { key } => done(service.remove_application(&key).await),
        Request::SetApplicationAutoLaunch { key, enabled } => done(service.set_application_auto_launch(&key, enabled).await),
        Request::ShowDashboard { visible } => done(service.show_dashboard(visible).await),
        Request::IdentifyDevice { device } => done(service.identify_device(device).await),
        Request::TurnOffDevice { device } => done(service.turn_off_device(device).await),
        Request::TryDriverAgain { driver } => done(service.try_driver_again(&driver).await),
        Request::GetCamera => match service.camera() {
            Some(feed) => Response::Camera { status: CameraStatus::of(&feed) },
            None => Response::Error { message: "this runtime shows no camera".into() },
        },
        Request::ShowCamera { visible } => match service.camera() {
            Some(feed) => {
                let status = CameraStatus::of(&feed);
                if visible && !status.allowed {
                    Response::Error { message: "the camera is switched off in the settings".into() }
                } else if visible && !status.present {
                    Response::Error { message: "the headset's driver has no camera".into() }
                } else {
                    feed.set_shown(visible);
                    Response::Camera { status: CameraStatus::of(&feed) }
                }
            }
            None => Response::Error { message: "this runtime shows no camera".into() },
        },
        // Queued by the connection instead, see `handle_connection`.
        Request::Tool { tool } => match service.tool(tool).await {
            Ok(Some(tool)) => Response::Tool { tool },
            Ok(None) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::App { .. } => Response::App {
            app: AppResponse::failed(AppErrorCode::Internal, "the request bypassed its connection's queue"),
        },
    }
}

/// Response to a request that has no answer but success.
fn done(result: Result<(), String>) -> Response {
    match result {
        Ok(()) => Response::Ok,
        Err(message) => Response::Error { message },
    }
}

/// Timestamp helper for event correlation in logs.
pub fn event_time() -> Timestamp {
    openvrx_core::time::TimeSource::now(openvrx_core::time::global_clock())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake service for testing the server without a runtime.
    struct FakeService;

    #[async_trait::async_trait]
    impl Service for FakeService {
        async fn status(&self) -> (RuntimeState, usize, f32, String) {
            (RuntimeState::Running, 1, 12.5, "test".into())
        }
        async fn devices(&self) -> Vec<openvrx_core::device::DeviceSnapshot> {
            Vec::new()
        }
        async fn config_toml(&self) -> Result<String, String> {
            Ok("# config".into())
        }
        async fn set_config_toml(&self, _toml: &str) -> Result<(), String> {
            Ok(())
        }
        async fn room_setup_toml(&self) -> Result<String, String> {
            Ok("# room".into())
        }
        async fn set_room_setup_toml(&self, _toml: &str) -> Result<(), String> {
            Ok(())
        }
        async fn rescan_devices(&self) -> Result<(), String> {
            Ok(())
        }
        async fn run_benchmarks(&self) -> Result<Vec<crate::protocol::BenchmarkLine>, String> {
            // Slow on purpose: other requests on the same connection must not
            // wait for it.
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            Ok(vec![crate::protocol::BenchmarkLine {
                name: "static_jitter".into(),
                value: 0.1,
                metric: "jitter_mm".into(),
                threshold: 0.35,
                passed: true,
            }])
        }
        async fn shutdown(&self) -> Result<(), String> {
            Ok(())
        }
        async fn set_device_activated(&self, _device: u32, _activated: bool) -> Result<(), String> {
            Ok(())
        }
        async fn runtime_info(&self) -> RuntimeInfo {
            RuntimeInfo {
                runtime_name: "OpenVRX".into(),
                pid: 7,
                ..Default::default()
            }
        }
    }

    /// A per-test endpoint so tests never collide with a running daemon or
    /// with each other.
    fn private_endpoint(tag: &str) -> Endpoint {
        let name = format!("openvrx-test-{}-{tag}", std::process::id());
        #[cfg(windows)]
        {
            Endpoint::NamedPipe(format!(r"\\.\pipe\{name}"))
        }
        #[cfg(not(windows))]
        {
            let dir = std::env::temp_dir().join("openvrx-ipc-tests");
            std::fs::create_dir_all(&dir).unwrap();
            Endpoint::Unix(dir.join(format!("{name}.sock")))
        }
    }

    async fn connect_raw(endpoint: &Endpoint) -> crate::transport::ClientStream {
        for _ in 0..50 {
            if let Ok(stream) = crate::transport::connect(endpoint).await {
                return stream;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("server never came up at {endpoint}");
    }

    async fn handshake(stream: &mut crate::transport::ClientStream, kind: ClientKind) {
        write_message(
            stream,
            &IpcMessage::Hello(crate::protocol::Hello {
                protocol_version: crate::protocol::PROTOCOL_VERSION,
                client: kind,
                app_key: "test.app".into(),
            }),
        )
        .await
        .unwrap();
        let ack = read_message(stream).await.unwrap().unwrap();
        assert!(matches!(ack, IpcMessage::HelloAck(HelloAck { error: None, .. })));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn server_answers_concurrently_and_delivers_events() {
        let endpoint = private_endpoint("events");
        let hub = ServerHub::default();
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let server = tokio::spawn(serve_at(
            endpoint.clone(),
            Arc::new(FakeService),
            hub.clone(),
            shutdown_rx,
        ));

        let mut client = connect_raw(&endpoint).await;
        handshake(&mut client, ClientKind::ControlPanel).await;

        // Subscribe, then publish through the hub the daemon keeps.
        write_message(&mut client, &IpcMessage::Request { id: 1, request: Request::Subscribe })
            .await
            .unwrap();
        let subscribed = read_message(&mut client).await.unwrap().unwrap();
        assert!(matches!(
            subscribed,
            IpcMessage::Response { id: 1, response: Response::Subscribed }
        ));
        for _ in 0..50 {
            if !hub.subscribers.is_empty().await {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        hub.subscribers.publish(RuntimeEvent::ShuttingDown).await;
        let event = read_message(&mut client).await.unwrap().unwrap();
        assert_eq!(event, IpcMessage::Event(RuntimeEvent::ShuttingDown));

        // A slow request does not block a fast one on the same connection.
        write_message(&mut client, &IpcMessage::Request { id: 2, request: Request::RunBenchmarks })
            .await
            .unwrap();
        write_message(&mut client, &IpcMessage::Request { id: 3, request: Request::GetStatus })
            .await
            .unwrap();
        let first = read_message(&mut client).await.unwrap().unwrap();
        assert!(
            matches!(first, IpcMessage::Response { id: 3, .. }),
            "the fast request must be answered first: {first:?}"
        );
        let second = read_message(&mut client).await.unwrap().unwrap();
        assert!(matches!(second, IpcMessage::Response { id: 2, response: Response::Benchmarks { .. } }));

        // Runtime info lists this very connection.
        write_message(&mut client, &IpcMessage::Request { id: 4, request: Request::GetRuntimeInfo })
            .await
            .unwrap();
        match read_message(&mut client).await.unwrap().unwrap() {
            IpcMessage::Response { id: 4, response: Response::RuntimeInfo { info } } => {
                assert_eq!(info.pid, 7);
                assert_eq!(info.clients.len(), 1);
                assert_eq!(info.clients[0].kind, ClientKind::ControlPanel);
                assert_eq!(info.clients[0].app_key, "test.app");
            }
            other => panic!("unexpected: {other:?}"),
        }

        drop(client);
        let _ = shutdown_tx.send(true);
        server.await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_senseless_request_costs_nothing_but_itself() {
        use crate::session::OverlayState;
        use tokio::io::AsyncWriteExt;

        let endpoint = private_endpoint("senseless");
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let server = tokio::spawn(serve_at(endpoint.clone(), Arc::new(FakeService), ServerHub::default(), shutdown_rx));
        let mut client = connect_raw(&endpoint).await;
        handshake(&mut client, ClientKind::Application).await;

        // JSON has no way to say "not a number".
        let state = OverlayState { width_m: f32::NAN, ..OverlayState::default() };
        let request = Request::App { app: AppRequest::SetOverlay { overlay: 1, state } };
        write_message(&mut client, &IpcMessage::Request { id: 7, request }).await.unwrap();
        match read_message(&mut client).await.unwrap().unwrap() {
            IpcMessage::Response { id: 7, response: Response::App { app: AppResponse::Failed { code, .. } } } => {
                assert_eq!(code, AppErrorCode::Invalid);
            }
            other => panic!("unexpected: {other:?}"),
        }
        let newer = br#"{"kind":"request","id":8,"request":"something_from_the_future"}"#;
        client.write_all(&(newer.len() as u32).to_le_bytes()).await.unwrap();
        client.write_all(newer).await.unwrap();
        let answer = read_message(&mut client).await.unwrap().unwrap();
        assert!(matches!(answer, IpcMessage::Response { id: 8, response: Response::Error { .. } }), "{answer:?}");
        write_message(&mut client, &IpcMessage::Request { id: 9, request: Request::GetStatus }).await.unwrap();
        let answer = read_message(&mut client).await.unwrap().unwrap();
        assert!(matches!(answer, IpcMessage::Response { id: 9, response: Response::Status { .. } }), "{answer:?}");

        drop(client);
        let _ = shutdown_tx.send(true);
        server.await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn turning_a_device_off_is_for_the_panels_and_tells_what_went_wrong() {
        let endpoint = private_endpoint("turn-off");
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let server = tokio::spawn(serve_at(endpoint.clone(), Arc::new(FakeService), ServerHub::default(), shutdown_rx));
        let request = Request::TurnOffDevice { device: 4 };
        let text = serde_json::to_string(&request).unwrap();
        assert_eq!(text, r#"{"request":"turn_off_device","device":4}"#);
        assert_eq!(serde_json::from_str::<Request>(&text).unwrap(), request);
        assert!(is_administration(&request), "a VR application may not turn the user's devices off");
        assert!(is_administration(&Request::DrawRoom { line: Vec::new(), floor: None, wrong: false, by: None }), "nor hide the boundary behind a line");
        let setup = Request::SetUpRoom { by: SetupPlace::Pc, under_way: true, take_over: true, left: false };
        assert!(is_administration(&setup), "nor stop the user's setup");
        assert!(is_administration(&Request::EndApplication { pid: 7 }), "nor end another program");
        let again = Request::TryDriverAgain { driver: "sample".into() };
        assert_eq!(serde_json::to_string(&again).unwrap(), r#"{"request":"try_driver_again","driver":"sample"}"#);
        assert!(is_administration(&again), "nor load drivers");

        let mut panel = connect_raw(&endpoint).await;
        handshake(&mut panel, ClientKind::ControlPanel).await;
        write_message(&mut panel, &IpcMessage::Request { id: 1, request: request.clone() }).await.unwrap();
        // A runtime that can't do it says so.
        match read_message(&mut panel).await.unwrap().unwrap() {
            IpcMessage::Response { id: 1, response: Response::Error { message } } => assert!(message.contains("can't be turned off"), "{message}"),
            other => panic!("unexpected: {other:?}"),
        }
        let mut app = connect_raw(&endpoint).await;
        handshake(&mut app, ClientKind::Application).await;
        write_message(&mut app, &IpcMessage::Request { id: 2, request }).await.unwrap();
        let answer = read_message(&mut app).await.unwrap().unwrap();
        assert!(matches!(answer, IpcMessage::Response { id: 2, response: Response::Error { .. } }), "{answer:?}");

        drop((panel, app));
        let _ = shutdown_tx.send(true);
        server.await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_client_never_deadlocks_behind_its_own_reader() {
        // Regression: the client's reader used to hold the stream lock while
        // parked waiting for data, so on a multi-threaded runtime the first
        // request could wait forever for the lock.
        let endpoint = private_endpoint("client");
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let hub = ServerHub::default();
        let server = tokio::spawn(serve_at(
            endpoint.clone(),
            Arc::new(FakeService),
            hub.clone(),
            shutdown_rx,
        ));
        let stream = connect_raw(&endpoint).await;
        let client = crate::client::Client::from_stream(stream, ClientKind::ControlPanel, String::new())
            .await
            .unwrap();
        // Give the reader task time to park on the read.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            client.request(Request::GetStatus),
        )
        .await
        .expect("request must not hang")
        .unwrap();
        assert!(matches!(response, Response::Status { .. }));

        // Events reach the client's subscription.
        let mut subscription = client.subscribe().await.unwrap();
        for _ in 0..50 {
            if !hub.subscribers.is_empty().await {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        hub.subscribers
            .publish(RuntimeEvent::Notification {
                level: openvrx_core::events::NotificationLevel::Info,
                text: "hello".into(),
            })
            .await;
        let event = tokio::time::timeout(std::time::Duration::from_secs(3), subscription.next())
            .await
            .expect("event must arrive")
            .unwrap();
        assert!(matches!(event, RuntimeEvent::Notification { .. }));

        // Many concurrent requests from several tasks all complete.
        let mut handles = Vec::new();
        for _ in 0..16 {
            let client = client.clone();
            handles.push(tokio::spawn(async move { client.request(Request::GetDevices).await }));
        }
        for handle in handles {
            assert!(matches!(handle.await.unwrap().unwrap(), Response::Devices { .. }));
        }

        let _ = shutdown_tx.send(true);
        drop(client);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), server).await;
    }

    #[tokio::test]
    async fn a_second_server_cannot_take_over_the_endpoint() {
        let endpoint = private_endpoint("exclusive");
        let first = Listener::bind(&endpoint).await.expect("first bind");
        let second = Listener::bind(&endpoint).await;
        assert!(second.is_err(), "two runtimes must not share one endpoint");
        drop(first);
        assert!(Listener::bind(&endpoint).await.is_ok(), "it is free again");
    }
}
