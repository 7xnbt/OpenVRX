//! The thread behind [`super::Backend`].

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use openvrx_core::events::{RuntimeEvent, SetupPlace};
use openvrx_ipc::session::{AppRequest, AppResponse};
use openvrx_ipc::{Client, ClientKind, Endpoint, Request, Response, Subscription};
use openvrx_room_setup::Told;
use tokio::sync::mpsc as tmpsc;
use tokio::time::{interval, Interval, MissedTickBehavior};

use super::{Command, Conn, PollRate, Task, Update, Watch};
use crate::live::LiveUpdate;

/// How long connecting may take.
const CONNECT: Duration = Duration::from_millis(1500);
/// How often the list of applications is read again while it is on screen.
const APPLICATIONS: Duration = Duration::from_secs(5);

/// Answers that arrive within this time are shown with one frame.  Drawing the
/// windows takes the card's time, which a game may need.
const TOGETHER: Duration = Duration::from_millis(15);

const NOT_RUNNING: &str = "VR isn't running";

struct Out {
    tx: mpsc::Sender<Update>,
    ctx: egui::Context,
}

impl Out {
    fn send(&self, update: Update) {
        if self.tx.send(update).is_ok() {
            self.ctx.request_repaint_after_for(TOGETHER, egui::ViewportId::ROOT);
        }
    }

    fn live(&self, update: LiveUpdate) {
        self.send(Update::Live(update));
    }
}

/// What stays the same from one connection to the next.
#[derive(Default)]
struct Wanted {
    rate: Option<PollRate>,
    watch: Watch,
}

impl Wanted {
    fn rate(&self) -> PollRate {
        self.rate.unwrap_or(PollRate::Normal)
    }
}

/// Connect to the runtime at `endpoint`, again and again, and serve the UI.
pub async fn work(ctx: egui::Context, endpoint: Endpoint, mut commands: tmpsc::UnboundedReceiver<Command>, tx: mpsc::Sender<Update>) {
    let out = Arc::new(Out { tx, ctx });
    let mut wanted = Wanted::default();
    let mut last_down: Option<String> = None;
    loop {
        out.send(Update::Conn(Conn::Connecting));
        let reason = match connect(&endpoint).await {
            Ok(client) => {
                last_down = None;
                out.send(Update::Conn(Conn::Connected));
                session(Arc::new(client), &out, &mut commands, &mut wanted).await
            }
            Err(e) => {
                if last_down.as_deref() != Some(e.as_str()) {
                    tracing::debug!(error = %e, "runtime not reachable");
                }
                last_down = Some(e.clone());
                e
            }
        };
        out.send(Update::Conn(Conn::Down(reason)));
        // Wait before retrying, but react to commands meanwhile.
        let retry = tokio::time::sleep(Duration::from_millis(600));
        tokio::pin!(retry);
        loop {
            tokio::select! {
                _ = &mut retry => break,
                cmd = commands.recv() => match cmd {
                    None => return,
                    Some(Command::Refresh) => break,
                    Some(Command::SetRate(r)) => wanted.rate = Some(r),
                    Some(Command::Watch(watch)) => wanted.watch = watch,
                    Some(Command::Shutdown | Command::ListApplications | Command::DrawRoom(..) | Command::SetUpRoom(_)) => {}
                    Some(Command::Console(_)) => out.send(Update::Console(Err(NOT_RUNNING.into()))),
                    Some(Command::GetSetting { reply, .. }) => {
                        // The page that asked is gone when nobody listens.
                        let _ = reply.send(Err(NOT_RUNNING.into()));
                    }
                    Some(Command::Tool { reply, .. }) => {
                        let _ = reply.send(Err(NOT_RUNNING.into()));
                    }
                    Some(other) => out.send(Update::Done(task(&other), Err(NOT_RUNNING.into()))),
                }
            }
        }
    }
}

async fn connect(endpoint: &Endpoint) -> Result<Client, String> {
    let client = Client::connect_to(endpoint, ClientKind::ControlPanel, "openvrx-control-center".into());
    match tokio::time::timeout(CONNECT, client).await {
        Ok(result) => result,
        Err(_) => Err(format!("the runtime didn't answer within {} ms", CONNECT.as_millis())),
    }
}

/// What a command is about, for telling the user how it went.
fn task(cmd: &Command) -> Task {
    match cmd {
        Command::SetConfig(_) => Task::SaveSettings,
        Command::SetRoom(_) => Task::SaveRoom,
        Command::DrawRoom(..) => Task::Other("show the line in the headset"),
        Command::SetUpRoom(_) => Task::Other("tell who sets the room up"),
        Command::SetActivated(..) => Task::Availability,
        Command::Rescan => Task::Rescan,
        Command::Benchmarks => Task::Other("run benchmarks"),
        Command::Report => Task::Other("create a report"),
        Command::Shutdown => Task::StopRuntime,
        Command::ResetSeated => Task::ResetSeated,
        Command::Launch { name, .. } => Task::Launch(name.clone()),
        Command::CancelLaunch { name, .. } => Task::CancelLaunch(name.clone()),
        Command::AddApplication(path) => Task::AddApplication(path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()),
        Command::RemoveApplication { name, .. } => Task::RemoveApplication(name.clone()),
        Command::AutoLaunch { name, .. } => Task::AutoLaunch(name.clone()),
        Command::Quit { name, .. } => Task::Quit(name.clone()),
        Command::ShowDashboard(visible) => Task::ShowDashboard(*visible),
        Command::ShowCamera(visible) => Task::ShowCamera(*visible),
        Command::Identify { name, .. } => Task::Identify(name.clone()),
        Command::TryDriver(name) => Task::TryDriver(name.clone()),
        Command::TurnOff { device, name } => Task::TurnOff { device: *device, name: name.clone() },
        Command::Console(_) => Task::Other("run a console command"),
        Command::GetSetting { .. } => Task::Other("read a setting"),
        Command::Tool { .. } => Task::Other("ask the runtime"),
        Command::SetSetting { what, .. } => Task::Other(what),
        Command::Refresh | Command::SetRate(_) | Command::Watch(_) | Command::ListApplications => Task::Other("ask the runtime"),
    }
}

/// The request of a command that is answered with yes or no.
fn request(cmd: &Command) -> Option<Request> {
    Some(match cmd {
        Command::SetConfig(toml) => Request::SetConfig { toml: toml.clone() },
        Command::SetRoom(toml) => Request::SetRoomSetup { toml: toml.clone() },
        Command::SetActivated(device, activated) => Request::SetDeviceActivated { device: *device, activated: *activated },
        Command::Rescan => Request::RescanDevices,
        Command::ResetSeated => Request::ResetSeatedOrigin,
        Command::AddApplication(path) => Request::AddApplication { path: path.to_string_lossy().into_owned() },
        Command::RemoveApplication { key, .. } => Request::RemoveApplication { key: key.clone() },
        Command::CancelLaunch { key, .. } => Request::CancelLaunch { key: key.clone() },
        Command::AutoLaunch { key, enabled, .. } => Request::SetApplicationAutoLaunch { key: key.clone(), enabled: *enabled },
        Command::Quit { session, .. } => Request::QuitSession { session: *session },
        Command::ShowDashboard(visible) => Request::ShowDashboard { visible: *visible },
        Command::ShowCamera(visible) => Request::ShowCamera { visible: *visible },
        Command::Identify { device, .. } => Request::IdentifyDevice { device: *device },
        Command::TryDriver(name) => Request::TryDriverAgain { driver: name.clone() },
        Command::TurnOff { device, .. } => Request::TurnOffDevice { device: *device },
        Command::SetSetting { section, key, value, .. } => {
            Request::App { app: AppRequest::SetSetting { section: section.clone(), key: key.clone(), value: value.clone() } }
        }
        _ => return None,
    })
}

/// What has changed, and so is read again, after a command succeeded.
fn changed(cmd: &Command) -> &'static [Request] {
    match cmd {
        Command::SetConfig(_) => &[Request::GetConfig, Request::GetRuntimeInfo, Request::GetCompositor, Request::GetCamera],
        Command::ShowCamera(_) => &[Request::GetCamera],
        Command::SetRoom(_) | Command::ResetSeated => &[Request::GetRoomSetup],
        Command::Rescan => &[Request::GetHardware],
        Command::TryDriver(_) => &[Request::GetRuntimeInfo],
        Command::Quit { .. } | Command::CancelLaunch { .. } => &[Request::GetSessions],
        _ => &[],
    }
}

fn every(period: Duration) -> Interval {
    let mut interval = interval(period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

/// One connection to the runtime.
struct Session {
    client: Arc<Client>,
    out: Arc<Out>,
    /// The runtime numbers its samples; the next ones to ask for.
    next_loop: u64,
    next_frame: u64,
    /// A list of applications is on its way.
    listing: Option<tokio::task::JoinHandle<()>>,
}

impl Session {
    /// Ask for something and pass the answer on.
    async fn fetch(&self, request: Request) -> Result<(), String> {
        let answer = self.client.request(request.clone()).await?;
        if let Some(update) = understand(&request, answer) {
            self.out.send(update);
        }
        Ok(())
    }

    async fn fetch_all(&self, requests: &[Request]) -> Result<(), String> {
        for request in requests {
            self.fetch(request.clone()).await?;
        }
        Ok(())
    }

    /// Looking for applications can take a while, so nothing waits for it.
    fn list_applications(&mut self) {
        if self.listing.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let (client, out) = (self.client.clone(), self.out.clone());
        self.listing = Some(tokio::spawn(async move {
            // Without an answer the connection is gone, which is told anyway.
            if let Ok(answer) = client.request(Request::GetApplications).await {
                if let Some(update) = understand(&Request::GetApplications, answer) {
                    out.send(update);
                }
            }
        }));
    }

    /// Fetch the new samples of the timings that are on screen.
    async fn timing(&mut self, watch: Watch) -> Result<(), String> {
        if watch.loops {
            let since = self.next_loop;
            match self.client.request(Request::GetTiming { since }).await? {
                Response::Timing { samples, next } => {
                    self.next_loop = next;
                    if !samples.is_empty() {
                        self.out.send(Update::Timing(samples, next));
                    }
                }
                other => refused("the timing of its loop", &other),
            }
        }
        if watch.frames {
            let since = self.next_frame;
            match self.client.request(Request::GetFrameTiming { since }).await? {
                Response::FrameTiming { refreshes, next } => {
                    self.next_frame = next;
                    if !refreshes.is_empty() {
                        self.out.live(LiveUpdate::Frames(refreshes));
                    }
                }
                other => refused("the timing of frames", &other),
            }
        }
        Ok(())
    }

    /// Carry out a command that has an answer.
    async fn execute(&mut self, command: Command) -> Result<(), String> {
        match &command {
            Command::Refresh => {
                let everything = [Request::GetRuntimeInfo, Request::GetConfig, Request::GetRoomSetup, Request::GetHardware];
                self.fetch_all(&everything).await
            }
            Command::ListApplications => {
                self.list_applications();
                Ok(())
            }
            Command::Benchmarks => {
                self.out.send(Update::BenchStarted);
                let read = |answer| match answer {
                    Response::Benchmarks { results } => Ok(results),
                    other => Err(unexpected(&other)),
                };
                self.run(Request::RunBenchmarks, read, Update::Benchmarks);
                Ok(())
            }
            Command::Report => {
                let read = |answer| match answer {
                    Response::Report { path } => Ok(path),
                    other => Err(unexpected(&other)),
                };
                self.run(Request::CreateReport, read, Update::Report);
                Ok(())
            }
            Command::Launch { key, .. } => {
                // Steam can take its time to start something.
                let (request, task) = (Request::LaunchApplication { key: key.clone() }, task(&command));
                self.run(request, |_| Ok(()), move |result| Update::Done(task, result));
                Ok(())
            }
            Command::Tool { request, reply } => {
                let (client, ctx, request, reply) = (self.client.clone(), self.out.ctx.clone(), request.clone(), reply.clone());
                tokio::spawn(async move {
                    let answer = match client.request(openvrx_ipc::Request::Tool { tool: request }).await {
                        Ok(Response::Tool { tool }) => Ok(Some(tool)),
                        Ok(Response::Ok) => Ok(None),
                        Ok(Response::Error { message }) => Err(message),
                        Ok(other) => Err(unexpected(&other)),
                        Err(e) => Err(e),
                    };
                    // The window that asked is gone when nobody listens.
                    if reply.send(answer).is_ok() {
                        ctx.request_repaint();
                    }
                });
                Ok(())
            }
            Command::GetSetting { section, key, reply } => {
                let request = Request::App { app: AppRequest::GetSetting { section: section.clone(), key: key.clone() } };
                let answer = match app(self.client.request(request).await) {
                    Ok(AppResponse::Setting { value }) => Ok(value),
                    Ok(other) => Err(format!("unexpected reply: {other:?}")),
                    Err(e) => Err(e),
                };
                // The page that asked is gone when nobody listens.
                if reply.send(answer).is_ok() {
                    self.out.ctx.request_repaint();
                }
                Ok(())
            }
            Command::DrawRoom(line, floor, wrong) => {
                // Many a second; the page shows the line as well.
                let request = Request::DrawRoom { line: line.clone(), floor: *floor, wrong: *wrong, by: Some(SetupPlace::Pc) };
                if let Err(error) = yes(self.client.request(request).await) {
                    tracing::warn!(error, "the line that is drawn can't be shown in the headset");
                }
                Ok(())
            }
            Command::SetUpRoom(Told { under_way, take_over }) => {
                // Only this program waits for a setup that was left here.
                let request = Request::SetUpRoom { by: SetupPlace::Pc, under_way: *under_way, take_over: *take_over, left: false };
                if let Err(error) = yes(self.client.request(request).await) {
                    tracing::warn!(error, "the headset doesn't know that the room is set up here");
                }
                Ok(())
            }
            Command::Shutdown => {
                // When it works, the connection ends; that is the answer.
                if let Err(e) = yes(self.client.request(Request::Shutdown).await) {
                    self.out.send(Update::Done(Task::StopRuntime, Err(e)));
                }
                Ok(())
            }
            other => {
                let Some(request) = request(other) else { return Ok(()) };
                let answer = self.client.request(request).await;
                // What a program may ask for is answered in a way of its own.
                let result = if matches!(other, Command::SetSetting { .. }) { app(answer).map(|_| ()) } else { yes(answer) };
                let failed = result.is_err();
                self.out.send(Update::Done(task(other), result));
                if matches!(other, Command::AddApplication(_) | Command::RemoveApplication { .. } | Command::AutoLaunch { .. }) {
                    self.list_applications();
                }
                if failed {
                    return Ok(());
                }
                self.fetch_all(changed(other)).await
            }
        }
    }

    /// Do what takes long without holding up anything else: the benchmarks
    /// and the report.
    fn run<T: Send + 'static>(
        &self,
        request: Request,
        read: impl FnOnce(Response) -> Result<T, String> + Send + 'static,
        update: impl FnOnce(Result<T, String>) -> Update + Send + 'static,
    ) {
        let (client, out) = (self.client.clone(), self.out.clone());
        tokio::spawn(async move {
            let result = match client.request(request).await {
                Ok(Response::Error { message }) => Err(message),
                Ok(answer) => read(answer),
                Err(e) => Err(e),
            };
            out.send(update(result));
        });
    }

    /// Console commands run one after another, off the polling loop, so a slow
    /// command doesn't stall updates and replies keep the order the commands
    /// were typed in.  The task ends when the session does.
    fn console(&self) -> tmpsc::UnboundedSender<String> {
        let (tx, mut rx) = tmpsc::unbounded_channel::<String>();
        let (client, out) = (self.client.clone(), self.out.clone());
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                let answer = match client.request(Request::DebugCommand { line }).await {
                    Ok(Response::DebugOutput { ok: true, text }) => Ok(text),
                    Ok(Response::DebugOutput { ok: false, text }) => Err(text),
                    Ok(Response::Error { message }) => Err(message),
                    Ok(other) => Err(unexpected(&other)),
                    Err(e) => Err(e),
                };
                out.send(Update::Console(answer));
            }
        });
        tx
    }
}

/// One connected session; returns why it ended.
async fn session(client: Arc<Client>, out: &Arc<Out>, commands: &mut tmpsc::UnboundedReceiver<Command>, wanted: &mut Wanted) -> String {
    let mut events = match client.subscribe().await {
        Ok(sub) => Some(sub),
        Err(e) => {
            tracing::warn!(error = %e, "event subscription failed; continuing with polling only");
            None
        }
    };
    let mut session = Session { client, out: out.clone(), next_loop: 0, next_frame: 0, listing: None };
    let first = [Request::GetRuntimeInfo, Request::GetConfig, Request::GetRoomSetup, Request::GetStatus, Request::GetHardware];
    if let Err(e) = session.fetch_all(&first).await {
        return e;
    }

    let mut devices = every(wanted.rate().devices());
    let mut status = every(Duration::from_secs(1));
    let mut info = every(Duration::from_secs(2));
    let mut timing = every(Duration::from_millis(100));
    let mut applications = every(APPLICATIONS);
    let console = session.console();
    loop {
        let done = tokio::select! {
            _ = devices.tick() => {
                let start = Instant::now();
                match session.client.request(Request::GetDevices).await {
                    Ok(Response::Devices { devices }) => {
                        out.send(Update::Rtt(start.elapsed().as_secs_f32() * 1000.0));
                        out.send(Update::Devices(devices, Instant::now()));
                        Ok(())
                    }
                    Ok(other) => {
                        refused("its devices", &other);
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            _ = status.tick() => session.fetch_all(&[Request::GetStatus, Request::GetCompositor, Request::GetSessions, Request::GetCamera]).await,
            _ = info.tick() => session.fetch(Request::GetRuntimeInfo).await,
            _ = timing.tick(), if wanted.watch.loops || wanted.watch.frames => session.timing(wanted.watch).await,
            _ = applications.tick(), if wanted.watch.applications => {
                session.list_applications();
                Ok(())
            }
            event = next_event(&mut events) => match event {
                Some(event) => {
                    let again = also_read(&event);
                    out.send(Update::Event(event));
                    session.fetch_all(again).await
                }
                None => {
                    events = None;
                    Ok(())
                }
            },
            cmd = commands.recv() => {
                let Some(cmd) = cmd else { return "control center closing".into() };
                match cmd {
                    Command::SetRate(rate) => {
                        if wanted.rate.replace(rate) != Some(rate) {
                            devices = every(rate.devices());
                        }
                        Ok(())
                    }
                    Command::Watch(watch) => {
                        if watch.applications && !wanted.watch.applications {
                            applications = every(APPLICATIONS);
                        }
                        wanted.watch = watch;
                        Ok(())
                    }
                    Command::Console(line) => {
                        if console.send(line).is_err() {
                            out.send(Update::Console(Err("the console worker stopped".into())));
                        }
                        Ok(())
                    }
                    other => session.execute(other).await,
                }
            }
        };
        if let Err(e) = done {
            return e;
        }
        if !session.client.is_connected() {
            return "connection to the runtime closed".into();
        }
    }
}

async fn next_event(sub: &mut Option<Subscription>) -> Option<RuntimeEvent> {
    match sub {
        Some(s) => s.next().await,
        None => std::future::pending().await,
    }
}

/// What an event is a reason to read again at once.
fn also_read(event: &RuntimeEvent) -> &'static [Request] {
    match event {
        RuntimeEvent::HardwareConnected { .. } | RuntimeEvent::HardwareDisconnected { .. } => &[Request::GetHardware, Request::GetRuntimeInfo],
        RuntimeEvent::DeviceAdded { .. }
        | RuntimeEvent::DeviceRemoved { .. }
        | RuntimeEvent::ProviderError { .. }
        | RuntimeEvent::ProviderUnused { .. } => &[Request::GetRuntimeInfo],
        RuntimeEvent::SettingsChanged => &[Request::GetConfig],
        RuntimeEvent::RoomChanged | RuntimeEvent::RoomStatusChanged => &[Request::GetRoomSetup],
        RuntimeEvent::ApplicationLaunched { .. } | RuntimeEvent::ApplicationExited { .. } => &[Request::GetSessions],
        _ => &[],
    }
}

/// The news in an answer.  A refusal is news only where a page shows why.
fn understand(request: &Request, answer: Response) -> Option<Update> {
    Some(match answer {
        Response::RuntimeInfo { info } => Update::Info(Box::new(info)),
        Response::Config { toml } => Update::Config(toml),
        Response::RoomSetup { toml, status } => Update::Room(toml, status),
        Response::Status { state, uptime_secs, build_id, .. } => Update::Status { state, uptime_secs, build_id },
        Response::Hardware { report } => Update::Live(LiveUpdate::Hardware(Ok(report))),
        Response::Compositor { status } => Update::Live(LiveUpdate::Compositor(status)),
        Response::Sessions { sessions, waiting, .. } => Update::Live(LiveUpdate::Sessions(sessions, waiting)),
        Response::Applications { applications } => Update::Live(LiveUpdate::Applications(Ok(applications))),
        Response::Camera { status } => Update::Live(LiveUpdate::Camera(Ok(status))),
        Response::Error { message } => match request {
            Request::GetHardware => Update::Live(LiveUpdate::Hardware(Err(message))),
            Request::GetApplications => Update::Live(LiveUpdate::Applications(Err(message))),
            Request::GetCamera => Update::Live(LiveUpdate::Camera(Err(message))),
            _ => {
                tracing::warn!(?request, %message, "the runtime refused a request");
                return None;
            }
        },
        other => {
            tracing::warn!(?request, answer = ?other, "unexpected reply");
            return None;
        }
    })
}

/// Note that the runtime didn't give what it was asked for.
fn refused(what: &str, answer: &Response) {
    match answer {
        Response::Error { message } => tracing::warn!(%message, "the runtime doesn't tell {what}"),
        other => tracing::warn!(answer = ?other, "unexpected reply when asked for {what}"),
    }
}

fn unexpected(answer: &Response) -> String {
    format!("unexpected reply: {answer:?}")
}

/// The answer to something a program may ask for, with its refusal as an
/// error.
fn app(answer: Result<Response, String>) -> Result<AppResponse, String> {
    match answer? {
        Response::App { app: AppResponse::Failed { message, .. } } => Err(message),
        Response::App { app } => Ok(app),
        Response::Error { message } => Err(message),
        other => Err(unexpected(&other)),
    }
}

/// The answer to a request that has no answer but success.
fn yes(answer: Result<Response, String>) -> Result<(), String> {
    match answer {
        Ok(Response::Error { message }) => Err(message),
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
}
