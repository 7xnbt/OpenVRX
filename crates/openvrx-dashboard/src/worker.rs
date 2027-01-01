//! Everything that may take a while, on a thread with a connection of its
//! own: reading and changing settings, the list of applications, sound.
//!
//! While the dashboard is closed it only asks now and then whether the
//! runtime is still there, what runs, and how the batteries are.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_client::{ClientError, ConnectOptions, RuntimeLink};
use openvrx_config::RuntimeConfig;
use openvrx_core::runtime::RuntimeState;
use openvrx_ipc::protocol::{CameraStatus, Request, Response, RuntimeInfo};
use openvrx_ipc::room::RoomStatus;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::{ApplicationEntry, CompositorStatus, RefreshTiming, SessionSummary};
use openvrx_ipc::switching::{Closing, WaitingStart};
use openvrx_ipc::tools::{HeadsetTrackerStatus, ToolRequest, ToolResponse};
use openvrx_room_setup::{HeadsetTracking, RoomSetup, SetupPlace, Told};

use crate::sound::{SoundControl, Wanted};
use crate::state::{Device, Edit, Sound, SoundChange};

/// Changes of the settings are collected for this long: dragging a slider
/// makes one every frame, and each is written to the disk.
const COLLECT: Duration = Duration::from_millis(200);
/// The same for the picture's colours, which are chosen by eye.
const COLLECT_COLORS: Duration = Duration::from_millis(80);

/// What is asked for how often.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Topic {
    Status,
    Config,
    Sessions,
    Devices,
    Compositor,
    Applications,
    Refreshes,
    Room,
    Sound,
    Camera,
    Runtime,
    HeadsetTracker,
}

impl Topic {
    const ALL: [Topic; 12] = [
        Topic::Status,
        Topic::Config,
        Topic::Sessions,
        Topic::Devices,
        Topic::Compositor,
        Topic::Applications,
        Topic::Refreshes,
        Topic::Room,
        Topic::Sound,
        Topic::Camera,
        Topic::Runtime,
        Topic::HeadsetTracker,
    ];

    /// How old an answer may get; `None` when nobody looks at it.
    fn interval(self, watch: Watch) -> Option<Duration> {
        let seconds = match self {
            Topic::Status => 2.0,
            Topic::Config if watch.open || watch.desktop => 1.0,
            Topic::Config => 4.0,
            Topic::Sessions if watch.open || watch.starting => 0.5,
            Topic::Devices if watch.open => 1.0,
            Topic::Devices => 20.0,
            Topic::Compositor if watch.open => 1.0,
            Topic::Applications if watch.open => 5.0,
            Topic::Refreshes if watch.open && watch.timing => 0.25,
            Topic::Room if watch.open && watch.room => 1.0,
            // Whether a play area is set up, or somebody is at it on the PC,
            // decides whether the room page opens by itself (see
            // `app::first_room`), which waits four seconds.
            Topic::Room => 2.0,
            Topic::Sound if watch.open => 1.0,
            Topic::Camera if watch.open => 1.0,
            Topic::Runtime if watch.open && watch.drivers => 2.0,
            Topic::HeadsetTracker if watch.open && watch.headset_tracker => 0.25,
            _ => return None,
        };
        Some(Duration::from_secs_f32(seconds))
    }
}

/// What the user can see at the moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Watch {
    /// The dashboard is open.
    pub open: bool,
    /// The desktop is in the room, open or not.  The settings say whether it
    /// may take a hand's buttons from a game.
    pub desktop: bool,
    /// The page with the timing is shown.
    pub timing: bool,
    /// The page of the room is shown.
    pub room: bool,
    /// The settings of the drivers are shown.
    pub drivers: bool,
    /// The settings of the headset tracker are shown.
    pub headset_tracker: bool,
    /// An application was started and hasn't appeared.
    pub starting: bool,
}

/// Something to do.
pub enum Order {
    /// The user sees something else.
    Watch(Watch),
    /// Change the settings; the number goes into [`News::Config`].
    Configure(u64, Edit),
    /// Start an application.
    Launch(String),
    /// Take back the start of an application.
    CancelLaunch(String),
    /// Ask a session to quit.
    Quit(u32),
    /// End the process of a program that was asked and doesn't.
    EndApplication(u32),
    /// Find out what the application that draws the world is called in the
    /// library.
    WhatRuns,
    /// End the runtime.
    Shutdown,
    /// Vibrate a device.
    Identify(u32),
    /// Ask a device's driver to turn it off.
    TurnOff(u32),
    /// Replace the room.
    Room(Box<RoomSetup>),
    /// Show the line of the boundary that is being drawn, on a floor that was
    /// just measured or on the room's, and whether something is wrong with
    /// it; without points it is over.
    RoomLine(Vec<[f32; 2]>, Option<f32>, bool),
    /// Whether the room is being set up here, and whether the user has only
    /// left that and can go on.
    RoomSetup(Told, bool),
    /// Change the loudness.
    Sound(SoundChange),
    /// Show the headset's camera, or stop.
    ShowCamera(bool),
    /// Do something with the headset tracker.
    HeadsetTracker(ToolRequest),
}

/// Something the runtime said.
pub enum News {
    /// The settings, with every change up to this number in them.
    Config(Box<RuntimeConfig>, u64),
    /// The applications, or why there is no list.
    Applications(Result<Vec<ApplicationEntry>, String>),
    /// The programs that run, what waits until one of them is gone, and what
    /// the user asked to quit.
    Sessions(Vec<SessionSummary>, Option<WaitingStart>, Vec<Closing>),
    /// An application of the library draws the world now.
    Played(String),
    /// The compositor.
    Compositor(CompositorStatus),
    /// New refreshes.
    Refreshes(Vec<RefreshTiming>),
    /// The devices.
    Devices(Vec<Device>),
    /// How the headset is tracked.
    Tracking(HeadsetTracking),
    /// The room, who sets it up, and where it belongs.
    Room(Box<RoomSetup>, RoomStatus),
    /// The sound.
    Sound(Sound),
    /// The headset's camera.
    Camera(CameraStatus),
    /// What the runtime runs.
    Runtime(Box<RuntimeInfo>),
    /// The headset tracker, or why the runtime can't tell.
    HeadsetTracker(Box<Result<HeadsetTrackerStatus, String>>),
    /// An application was told to start, or why it can't be.
    Launched(String, Result<(), String>),
    /// The start of an application was taken back, or couldn't be.
    Cancelled(String, Result<(), String>),
    /// A device's driver was asked to turn it off.
    TurningOff(u32),
    /// Something the user wanted didn't work.
    Problem(String),
    /// The runtime is ending or gone.
    Ended,
}

/// The thread.  It ends when this is dropped.
pub struct Worker {
    orders: Option<Sender<Order>>,
    news: Receiver<News>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Start it.  `sound` is made on the thread, which Windows' sound wants.
    pub fn start(connect: ConnectOptions, sound: Box<dyn FnOnce() -> Box<dyn SoundControl> + Send>) -> std::io::Result<Self> {
        let (orders, received) = mpsc::channel();
        let (sender, news) = mpsc::channel();
        let thread = std::thread::Builder::new().name("worker".into()).spawn(move || match RuntimeLink::connect(&connect) {
            Ok(link) => Work::new(link, sound(), sender).run(&received),
            Err(error) => {
                tracing::warn!(%error, "no second connection to the runtime");
                // The other end may be gone already, which is fine.
                let _ = sender.send(News::Ended);
            }
        })?;
        Ok(Self { orders: Some(orders), news, thread: Some(thread) })
    }

    /// Have something done.
    pub fn order(&self, order: Order) {
        if let Some(orders) = &self.orders {
            // Fails when the thread has ended, and it has said so.
            let _ = orders.send(order);
        }
    }

    /// What the runtime said.
    pub fn next(&self) -> Option<News> {
        match self.news.try_recv() {
            Ok(news) => Some(news),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(News::Ended),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.orders = None;
        if let Some(thread) = self.thread.take() {
            // Fails only if it panicked, which it has reported.
            let _ = thread.join();
        }
    }
}

/// Changes of the settings that haven't been saved.
#[derive(Default)]
struct Pending {
    edits: Vec<Edit>,
    since: Option<Instant>,
    /// The number of the newest one.
    last: u64,
}

impl Pending {
    /// How long it is until they are saved, if there are any.
    fn due_in(&self) -> Option<Duration> {
        let colors = self.edits.iter().all(|edit| edit.name == "color" || edit.name.starts_with("color-"));
        let collect = if colors { COLLECT_COLORS } else { COLLECT };
        self.since.map(|since| collect.saturating_sub(since.elapsed()))
    }
}

struct Work {
    link: Arc<RuntimeLink>,
    sound: Box<dyn SoundControl>,
    wanted: Wanted,
    news: Sender<News>,
    watch: Watch,
    /// When each topic was asked for last.
    asked: BTreeMap<Topic, Instant>,
    pending: Pending,
    /// Where to go on with the refreshes.
    refresh: u64,
    /// What was said last, so that it isn't said again.
    applications: Option<Result<Vec<ApplicationEntry>, String>>,
}

/// The application of the library that draws the world.  Programs that aren't
/// in the library have none.
fn played(sessions: &[SessionSummary], applications: &[ApplicationEntry]) -> Option<String> {
    let game = sessions.iter().rev().find(|s| s.kind == AppKind::Scene && s.state != SessionState::Stopping)?;
    // One that was started on the PC may only be known by its file.
    // Windows' games have its paths on Linux too, if they come from Proton.
    let file = |e: &ApplicationEntry| Some(e.executable.as_ref()?.rsplit(['/', '\\']).next()?.to_lowercase());
    let by_file = || applications.iter().find(|e| e.running && file(e).as_deref() == Some(game.app_key.to_lowercase().as_str()));
    applications.iter().find(|e| e.key == game.app_key).or_else(by_file).map(|e| e.key.clone())
}

fn unexpected() -> String {
    "The runtime gave an answer that this dashboard doesn't understand.".into()
}

impl Work {
    fn new(link: Arc<RuntimeLink>, sound: Box<dyn SoundControl>, news: Sender<News>) -> Self {
        let (watch, asked, pending) = (Watch::default(), BTreeMap::new(), Pending::default());
        Self { link, sound, wanted: Wanted::default(), news, watch, asked, pending, refresh: 0, applications: None }
    }

    fn run(mut self, orders: &Receiver<Order>) {
        loop {
            match orders.recv_timeout(self.next_due()) {
                Ok(order) => self.carry_out(order),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    // What the user changed last counts too.
                    self.save();
                    return;
                }
            }
            // Orders first: nobody waits for a list while pressing buttons.
            while let Ok(order) = orders.try_recv() {
                self.carry_out(order);
            }
            if self.pending.due_in() == Some(Duration::ZERO) {
                self.save();
            }
            let due = Topic::ALL.into_iter().find(|topic| self.due_in(*topic) == Some(Duration::ZERO));
            if let Some(topic) = due {
                self.asked.insert(topic, Instant::now());
                self.ask(topic);
            }
            if !self.link.is_alive() {
                self.tell(News::Ended);
                return;
            }
        }
    }

    fn tell(&self, news: News) {
        // The dashboard may be ending; nobody is interested then.
        let _ = self.news.send(news);
    }

    fn due_in(&self, topic: Topic) -> Option<Duration> {
        let interval = topic.interval(self.watch)?;
        Some(self.asked.get(&topic).map_or(Duration::ZERO, |asked| interval.saturating_sub(asked.elapsed())))
    }

    fn next_due(&self) -> Duration {
        let topics = Topic::ALL.into_iter().filter_map(|topic| self.due_in(topic));
        topics.chain(self.pending.due_in()).min().unwrap_or(Duration::from_secs(1))
    }

    /// Ask for a topic as soon as possible.
    fn refresh(&mut self, topic: Topic) {
        self.asked.remove(&topic);
    }

    fn carry_out(&mut self, order: Order) {
        let result = match order {
            Order::Watch(watch) => {
                if watch.open && !self.watch.open {
                    self.asked.clear();
                    // The dashboard may have a new idea of what it shows.
                    self.applications = None;
                }
                if watch.timing && !self.watch.timing {
                    self.refresh = 0;
                }
                self.watch = watch;
                Ok(())
            }
            Order::Configure(number, edit) => {
                self.pending.edits.retain(|e| e.name != edit.name);
                self.pending.edits.push(edit);
                self.pending.since.get_or_insert_with(Instant::now);
                self.pending.last = number;
                Ok(())
            }
            Order::Launch(key) => {
                let result = self.request(Request::LaunchApplication { key: key.clone() }).map(|_| ());
                self.tell(News::Launched(key, result));
                self.refresh(Topic::Sessions);
                Ok(())
            }
            Order::CancelLaunch(key) => {
                let result = self.request(Request::CancelLaunch { key: key.clone() }).map(|_| ());
                self.tell(News::Cancelled(key, result));
                self.refresh(Topic::Sessions);
                Ok(())
            }
            Order::Quit(session) => {
                self.refresh(Topic::Sessions);
                self.request(Request::QuitSession { session }).map(|_| ())
            }
            Order::EndApplication(pid) => {
                self.refresh(Topic::Sessions);
                self.request(Request::EndApplication { pid }).map(|_| ())
            }
            Order::WhatRuns => {
                if let Err(problem) = self.tell_what_is_played() {
                    tracing::warn!(problem, "the library doesn't know what is being played");
                }
                Ok(())
            }
            Order::Shutdown => self.request(Request::Shutdown).map(|_| ()),
            Order::Identify(device) => self.request(Request::IdentifyDevice { device }).map(|_| ()),
            Order::TurnOff(device) => {
                // Whether it went off shows in the list of devices.
                self.refresh(Topic::Devices);
                self.request(Request::TurnOffDevice { device }).map(|_| self.tell(News::TurningOff(device)))
            }
            Order::ShowCamera(visible) => {
                self.refresh(Topic::Camera);
                self.request(Request::ShowCamera { visible }).map(|_| ())
            }
            Order::HeadsetTracker(request) => self.headset_tracker(request).map(|status| self.tell(News::HeadsetTracker(Box::new(Ok(status))))),
            Order::Room(room) => {
                self.refresh(Topic::Room);
                let text = toml::to_string(&*room).map_err(|error| format!("The room can't be saved: {error}"));
                text.and_then(|toml| self.request(Request::SetRoomSetup { toml })).map(|_| ())
            }
            Order::RoomLine(line, floor, wrong) => {
                // Many a second; the page shows the line as well.
                if let Err(problem) = self.request(Request::DrawRoom { line, floor, wrong, by: Some(SetupPlace::Headset) }) {
                    tracing::warn!(problem, "the line that is drawn can't be shown on the floor");
                }
                Ok(())
            }
            Order::RoomSetup(Told { under_way, take_over }, left) => {
                if take_over {
                    self.refresh(Topic::Room);
                }
                if let Err(problem) = self.request(Request::SetUpRoom { by: SetupPlace::Headset, under_way, take_over, left }) {
                    tracing::warn!(problem, "the PC doesn't know that the room is set up here");
                }
                Ok(())
            }
            Order::Sound(change) => {
                let result = self.sound.change(&self.wanted, change);
                // Windows tells what came of it.
                self.refresh(Topic::Sound);
                result
            }
        };
        if let Err(problem) = result {
            self.tell(News::Problem(problem));
        }
    }

    /// Ask the runtime.  Fails with words for the user.
    fn request(&self, request: Request) -> Result<Response, String> {
        self.link.request(request).map_err(|error| match error {
            ClientError::Refused { message, .. } => message,
            other => {
                tracing::debug!(error = %other, "a request failed");
                format!("The runtime didn't answer: {other}.")
            }
        })
    }

    /// Ask about the headset tracker, or have something done with it.  Every
    /// answer says how it is after that.
    fn headset_tracker(&self, tool: ToolRequest) -> Result<HeadsetTrackerStatus, String> {
        match self.request(Request::Tool { tool })? {
            Response::Tool { tool: ToolResponse::HeadsetTracker { status } } => Ok(status),
            _ => Err(unexpected()),
        }
    }

    fn config(&self) -> Result<RuntimeConfig, String> {
        match self.request(Request::GetConfig)? {
            Response::Config { toml } => openvrx_config::parse(&toml).map_err(|error| format!("The settings can't be read: {error}")),
            _ => Err(unexpected()),
        }
    }

    fn tell_what_is_played(&self) -> Result<(), String> {
        let Response::Sessions { sessions, .. } = self.request(Request::GetSessions)? else { return Err(unexpected()) };
        if !sessions.iter().any(|s| s.kind == AppKind::Scene) {
            return Ok(());
        }
        let Response::Applications { applications } = self.request(Request::GetApplications)? else { return Err(unexpected()) };
        if let Some(key) = played(&sessions, &applications) {
            self.tell(News::Played(key));
        }
        Ok(())
    }

    /// Write changes of the settings into the newest ones there are: the app
    /// on the desktop may have changed something else.
    fn save(&mut self) {
        if self.pending.since.take().is_none() {
            return;
        }
        let edits = std::mem::take(&mut self.pending.edits);
        let result = self.config().and_then(|mut config| {
            edits.iter().for_each(|edit| edit.apply(&mut config));
            config.validate().map_err(|error| format!("That setting isn't possible: {error}"))?;
            let toml = toml::to_string(&config).map_err(|error| format!("The settings can't be saved: {error}"))?;
            self.request(Request::SetConfig { toml }).map(|_| config)
        });
        match result {
            Ok(config) => self.tell(News::Config(Box::new(config), self.pending.last)),
            Err(problem) => {
                self.tell(News::Problem(problem));
                // Show what really counts again.
                self.refresh(Topic::Config);
            }
        }
    }

    fn ask(&mut self, topic: Topic) {
        let answer = match topic {
            Topic::Status => self.request(Request::GetStatus),
            Topic::Config => {
                // Changes that wait are newer than what the runtime has.
                return match self.config() {
                    Ok(mut config) => {
                        self.pending.edits.iter().for_each(|edit| edit.apply(&mut config));
                        self.tell(News::Config(Box::new(config), self.pending.last));
                    }
                    Err(error) => tracing::debug!(%error, "no settings"),
                };
            }
            Topic::Sessions => self.request(Request::GetSessions),
            Topic::Devices => self.request(Request::GetDevices),
            Topic::Compositor => self.request(Request::GetCompositor),
            Topic::Applications => self.request(Request::GetApplications),
            Topic::Refreshes => self.request(Request::GetFrameTiming { since: self.refresh }),
            Topic::Room => self.request(Request::GetRoomSetup),
            Topic::Camera => self.request(Request::GetCamera),
            Topic::Runtime => self.request(Request::GetRuntimeInfo),
            Topic::HeadsetTracker => {
                let answer = self.headset_tracker(ToolRequest::HeadsetTracker);
                return self.tell(News::HeadsetTracker(Box::new(answer)));
            }
            Topic::Sound => {
                self.wanted = self.link.device(0).map(|headset| Wanted::of(&headset.properties)).unwrap_or_default();
                let sound = self.sound.read(&self.wanted);
                return self.tell(News::Sound(sound));
            }
        };
        match answer {
            Ok(Response::Status { state: RuntimeState::Stopping, .. }) => self.tell(News::Ended),
            Ok(Response::Sessions { sessions, waiting, closing }) => self.tell(News::Sessions(sessions, waiting, closing)),
            Ok(Response::Devices { devices }) => {
                self.tell(News::Tracking(openvrx_room_setup::headset_tracking(&devices)));
                self.tell(News::Devices(devices.iter().filter_map(Device::new).collect()));
            }
            Ok(Response::Compositor { status }) => self.tell(News::Compositor(status)),
            Ok(Response::Camera { status }) => self.tell(News::Camera(status)),
            Ok(Response::RuntimeInfo { info }) => self.tell(News::Runtime(Box::new(info))),
            Ok(Response::Applications { applications }) => self.tell_applications(Ok(applications)),
            Ok(Response::FrameTiming { refreshes, next }) => {
                self.refresh = next;
                if !refreshes.is_empty() {
                    self.tell(News::Refreshes(refreshes));
                }
            }
            Ok(Response::RoomSetup { toml, status }) => match toml::from_str(&toml) {
                Ok(room) => self.tell(News::Room(Box::new(room), status)),
                Err(error) => tracing::warn!(%error, "the room can't be read"),
            },
            Ok(_) => {}
            Err(problem) if topic == Topic::Applications => self.tell_applications(Err(problem)),
            Err(error) => tracing::debug!(%error, ?topic, "no answer"),
        }
    }

    fn tell_applications(&mut self, applications: Result<Vec<ApplicationEntry>, String>) {
        if self.applications.as_ref() != Some(&applications) {
            self.applications = Some(applications.clone());
            self.tell(News::Applications(applications));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_is_found_in_the_library_by_its_key_or_its_file() {
        let mut applications = crate::sample::applications();
        for (index, entry) in applications.iter_mut().enumerate() {
            entry.running = false;
            entry.executable = Some(format!(r"C:\Games\{index}\Game.exe"));
        }
        let of = |key: &str, state| SessionSummary { app_key: key.into(), state, kind: AppKind::Scene, ..crate::sample::session() };
        let key = applications[2].key.clone();
        assert_eq!(played(&[of(&key, SessionState::Visible)], &applications), Some(key.clone()));
        assert_eq!(played(&[of(&key, SessionState::Stopping)], &applications), None, "it is on its way out");
        // The file alone isn't enough: many are called the same.
        let by_file = [of("game.exe", SessionState::Visible)];
        assert_eq!(played(&by_file, &applications), None);
        applications[2].running = true;
        assert_eq!(played(&by_file, &applications), Some(key));
        assert_eq!(played(&[of("other.exe", SessionState::Visible)], &applications), None);
    }

    #[test]
    fn colors_are_saved_sooner_than_other_settings() {
        let edit = |name: &str| Edit::new(name, |_| {});
        let mut pending = Pending::default();
        assert_eq!(pending.due_in(), None);
        // Nothing has passed until then, however slow this is.
        pending.since = Some(Instant::now() + Duration::from_secs(60));
        pending.edits.push(edit("color-contrast"));
        assert_eq!(pending.due_in(), Some(COLLECT_COLORS));
        pending.edits.push(edit("render-scale"));
        assert_eq!(pending.due_in(), Some(COLLECT));
    }

    #[test]
    fn little_is_asked_while_the_dashboard_is_closed() {
        let closed = Watch::default();
        let asked: Vec<Topic> = Topic::ALL.into_iter().filter(|t| t.interval(closed).is_some()).collect();
        assert_eq!(asked, [Topic::Status, Topic::Config, Topic::Devices, Topic::Room]);
        assert!(asked.iter().all(|t| t.interval(closed) >= Some(Duration::from_secs(2))));
        let desktop = Watch { desktop: true, ..closed };
        assert!(Topic::Config.interval(desktop) <= Some(Duration::from_secs(1)), "switching off its use counts soon");
        assert!(Topic::ALL.into_iter().filter(|t| *t != Topic::Config).all(|t| t.interval(desktop) == t.interval(closed)));
        let open = Watch { open: true, ..closed };
        assert!(Topic::Refreshes.interval(open).is_none());
        assert!(Topic::Room.interval(Watch { room: true, ..open }) < Topic::Room.interval(open), "more often on its page");
        assert!(Topic::HeadsetTracker.interval(open).is_none());
        assert!(Topic::HeadsetTracker.interval(Watch { headset_tracker: true, ..open }) <= Some(Duration::from_millis(250)), "a calibration goes on");
        assert!(Topic::Runtime.interval(open).is_none() && Topic::Runtime.interval(Watch { drivers: true, ..open }).is_some());
    }
}
