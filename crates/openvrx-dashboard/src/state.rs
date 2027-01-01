//! What the panels show, and what their buttons ask for.
//!
//! The panels are functions of a [`State`]: they read it, draw, and note down
//! [`Action`]s.  Whoever shows them carries those out.  In the headset that
//! is [`crate::app`]; a preview on the desktop can ignore them.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use glam::Vec2;
use openvrx_brand::theme::{Palette, Tone};
use openvrx_config::RuntimeConfig;
use openvrx_assets::tint::{Ground, IconColors, IconSkin};
use openvrx_assets::devices::request_for;
use openvrx_assets::IconRequest;
use openvrx_core::device::{DeviceClass, DeviceSnapshot, Handedness};
use openvrx_ipc::turn_off::TurningOff;
use openvrx_ipc::protocol::{CameraStatus, RuntimeInfo};
use openvrx_ipc::room::RoomStatus;
use openvrx_ipc::session::{AppKind, DashboardPage};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::{ApplicationEntry, CompositorStatus, RefreshTiming, SessionSummary};
use openvrx_ipc::switching::{Closing, WaitingStart};
use openvrx_ipc::tools::{HeadsetTrackerStatus, ToolRequest};
use openvrx_room_setup::{Here, Lying, Method, RoomSetup, Seen, SetupPlace, SpaceKind, Warning, Wizard};
use serde::{Deserialize, Serialize};

use crate::desktop::hotkey::Hotkey;
use crate::desktop::keymap::{Key, Keyboard, Purpose};
use crate::fingers::Finger;

/// What the main panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Page {
    /// The applications that can be started.
    #[default]
    Library,
    /// The application that is running, and its limits.
    Playing,
    /// The PC's monitors.
    Desktop,
    /// The play area.
    Room,
    /// The settings.
    Settings(Section),
    /// The page of another program: its overlay.
    Other(u32),
}

/// A part of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Section {
    /// Resolution, refresh rate and the like.
    #[default]
    Video,
    /// The dashboard itself.
    Dashboard,
    /// What is there while no application runs.
    Surroundings,
    /// The boundary of the play area.
    Boundary,
    /// Headset, controllers, trackers.
    Devices,
    /// Loudness.
    Sound,
    /// The headset's camera.
    Camera,
    /// The tracker on the headset, and how poses are filtered.  Only with the
    /// advanced settings on.
    Tracking,
    /// SteamVR's drivers, and games made for SteamVR.
    SteamVr,
    /// How well it runs.
    Status,
    /// What the dashboard consists of.
    Customize,
}

impl Section {
    /// All of them, in the order of the list.
    pub const ALL: [Section; 11] = [
        Section::Video,
        Section::Dashboard,
        Section::Customize,
        Section::Surroundings,
        Section::Boundary,
        Section::Devices,
        Section::Sound,
        Section::Camera,
        Section::Tracking,
        Section::SteamVr,
        Section::Status,
    ];

    /// Shown only with the app's advanced settings on, like the page of the
    /// same name in the app.
    pub fn advanced(self) -> bool {
        matches!(self, Section::Tracking)
    }
}

/// What the library lists, and in which order.  The dashboard remembers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryOrder {
    /// Everything, what was played last first.
    #[default]
    Recent,
    /// Only what the user gave a star, by name.
    Favorites,
    /// Everything, by name.
    Name,
    /// Only what doesn't come from Steam, by name.
    Own,
}

/// A menu above the bar or beside the rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Popover {
    /// Leaving things.
    Menu,
    /// Whether to really end the runtime, in the same place.
    Sure,
    /// Loudness, and what else is changed often.
    Quick,
    /// What else the main panel can show: every monitor, and the pages of
    /// other programs.
    Pages,
}

/// What a device is to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    /// The headset.
    Headset,
    /// The left controller.
    Left,
    /// The right controller.
    Right,
    /// A controller of no particular hand.
    Controller,
    /// A tracker.
    Tracker,
    /// A base station.
    Station,
}

impl Role {
    /// What to call it.
    pub fn name(self) -> &'static str {
        match self {
            Role::Headset => "Headset",
            Role::Left => "Left controller",
            Role::Right => "Right controller",
            Role::Controller => "Controller",
            Role::Tracker => "Tracker",
            Role::Station => "Base station",
        }
    }

    /// The color that tells it apart.
    pub fn color(self, palette: &Palette) -> egui::Color32 {
        match self {
            Role::Headset => palette.hmd,
            Role::Left => palette.left,
            Role::Right => palette.right,
            // As in the app.
            Role::Controller => palette.left,
            Role::Tracker => palette.tracker,
            Role::Station => palette.station,
        }
    }
}

/// A device, as far as the dashboard shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// Its id, for [`Action::Identify`].
    pub id: u32,
    /// What it is.
    pub role: Role,
    /// Its model.
    pub model: String,
    /// Its serial number, by which the user's settings know it.
    pub serial: String,
    /// It is switched on.
    pub connected: bool,
    /// Its position is known.
    pub tracked: bool,
    /// Charge from 0 to 1, when known.
    pub battery: Option<f32>,
    /// It is being charged.
    pub charging: bool,
    /// Its driver says it can turn it off.
    pub can_power_off: bool,
    /// The headset's distance between the lenses in metres, as it reports
    /// it; `None` for other devices.
    pub ipd: Option<f32>,
    /// Which of its driver's icons shows it now.
    pub icon: IconRequest,
}

impl Device {
    /// From the runtime's description; `None` for what isn't worth showing.
    pub fn new(device: &DeviceSnapshot) -> Option<Self> {
        let descriptor = &device.descriptor;
        let role = match descriptor.class {
            DeviceClass::HeadMountedDisplay => Role::Headset,
            DeviceClass::Controller => match descriptor.handedness {
                Some(Handedness::Left) => Role::Left,
                Some(Handedness::Right) => Role::Right,
                _ => Role::Controller,
            },
            DeviceClass::GenericTracker => Role::Tracker,
            DeviceClass::TrackingReference => Role::Station,
            _ => return None,
        };
        let battery = device.battery.as_ref();
        Some(Self {
            id: descriptor.id.0,
            role,
            model: descriptor.model.clone(),
            serial: descriptor.serial.clone(),
            connected: device.connected,
            tracked: device.connected && device.pose.result.is_valid(),
            battery: battery.and_then(|b| b.level).filter(|l| l.is_finite()).map(|l| l.clamp(0.0, 1.0)),
            charging: battery.is_some_and(|b| b.charging),
            can_power_off: device.can_power_off,
            ipd: device.ipd,
            icon: request_for(device),
        })
    }
}

/// The headset's IPD in view, for a moment after its knob was moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IpdView {
    /// What the headset reports now, in millimetres.
    pub millimetres: f32,
    /// Where the eyes are drawn instead while the user's IPD override is on,
    /// in millimetres.
    pub drawn_at: Option<f32>,
}

/// Which way sound goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// To the ears.
    Output,
    /// From the microphone.
    Input,
}

/// A loudspeaker or microphone.
#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    /// Windows' name for it.
    pub name: String,
    /// Loudness from 0 to 1.
    pub level: f32,
    /// Switched off.
    pub muted: bool,
}

/// The headset's sound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sound {
    /// What is heard through.
    pub output: Option<Endpoint>,
    /// What is spoken into.
    pub input: Option<Endpoint>,
    /// Windows' names of the speakers and headphones that can be used now,
    /// to choose the headset's from.
    pub outputs: Vec<String>,
    /// The same for microphones.
    pub inputs: Vec<String>,
}

/// A change of the loudness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SoundChange {
    /// Make it this loud, 0 to 1.
    Level(Direction, f32),
    /// Switch it off or on.
    Mute(Direction, bool),
}

/// A monitor of the PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Windows' name for it (`\\.\DISPLAY1`).
    pub device: String,
    /// Where it is on the desktop: left, top, right, bottom.
    pub area: [i32; 4],
    /// It has the taskbar.
    pub primary: bool,
}

impl Monitor {
    /// Width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        let [left, top, right, bottom] = self.area;
        [right.abs_diff(left), bottom.abs_diff(top)]
    }
}

/// The desktop page.
#[derive(Debug, Clone, PartialEq)]
pub struct Desktop {
    /// The PC's monitors.
    pub monitors: Vec<Monitor>,
    /// The one that is shown.
    pub selected: usize,
    /// Magnification.
    pub zoom: f32,
    /// Where its picture is.
    pub view: DesktopView,
    /// Away from the main panel its buttons cover some of the dashboard.
    pub covers: bool,
    /// It is used without the dashboard, which is closed.
    pub alone: bool,
    /// Its picture is there.
    pub shown: bool,
    /// Why there is no picture.
    pub problem: Option<String>,
    /// What the next pull of the trigger does on it.
    pub click: Click,
}

impl Default for Desktop {
    fn default() -> Self {
        Self { monitors: Vec::new(), selected: 0, zoom: 1.0, view: DesktopView::Panel, covers: false, alone: false, shown: false, problem: None, click: Click::Left }
    }
}

/// What a pull of the trigger does on the desktop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Click {
    /// The left mouse button, for as long as it is pulled.
    #[default]
    Left,
    /// The right one, once.
    Right,
    /// The middle one, once.
    Middle,
    /// The left one goes down and stays down until the next pull, to drag
    /// without holding the trigger.
    Hold,
}

/// Where the picture of the desktop is.  Away from the main panel it stays
/// in view while the dashboard is closed, and can be used there too, both if
/// the user wants that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DesktopView {
    /// Over the main panel, while the dashboard is open.
    #[default]
    Panel,
    /// A large screen farther away, as in a cinema.
    Theater,
    /// Left in the room where it was.
    Detached,
    /// Above the left controller.
    LeftHand,
    /// Above the right controller.
    RightHand,
}

impl DesktopView {
    /// It is somewhere else than over the main panel.
    pub fn is_out(self) -> bool {
        self != Self::Panel
    }

    /// It stands in the room, with a handle below it.
    pub fn is_screen(self) -> bool {
        matches!(self, Self::Theater | Self::Detached)
    }
}

/// How measuring the floor with a controller, or with the headset itself, is
/// going.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Floor {
    /// Nobody is doing it.
    #[default]
    Idle,
    /// Waiting for a controller to lie still; from 0 to 1.
    Measuring(f32),
    /// A controller lies still, but perhaps not on the floor: the user is
    /// asked.
    Unsure(Lying),
    /// The headset has to be laid on the floor within so many seconds.
    LayDown(u32),
    /// It has to lie there a little longer.
    Lies,
    /// The headset lay still at a place whose floor would be this high, but
    /// perhaps not on the floor: the question to the user.
    UnsureHeadset(f32, String),
    /// It didn't work, and why.
    Failed(String),
}

/// The room page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Room {
    /// The room, once it was read.
    pub setup: Option<RoomSetup>,
    /// Who sets it up, and which tracking space it belongs to.
    pub status: RoomStatus,
    /// Where it is being set up, if that isn't here.
    pub elsewhere: Option<SetupPlace>,
    /// What it was before the last change made here.
    pub undo: Option<RoomSetup>,
    /// What is known of the user: headset, place and controllers.
    pub seen: Seen,
    /// Where the controllers are (x and z in the tracking space).
    pub hands: Vec<Vec2>,
    /// How high they are, to 2 cm.
    pub heights: Vec<f32>,
    /// The floor.
    pub floor: Floor,
    /// The setup, while it goes on.
    pub wizard: Option<Wizard>,
    /// The place on the floor a controller points at, for the setup.
    pub pointed: Option<Vec2>,
}

impl State {
    /// What counts for the setup of a play area in the headset.
    pub fn here(&self) -> Here {
        let boundary = &self.config.boundary;
        Here {
            place: SetupPlace::Headset,
            boundary: Warning::new(boundary.enabled, boundary.headset, boundary.controllers, boundary.stays_away()),
            dashboard: true,
            headset_lies: matches!(self.room.floor, Floor::LayDown(_) | Floor::Lies | Floor::UnsureHeadset(..)),
        }
    }
}

/// What can be clicked in the setup of a play area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SetupStep {
    /// Begin, or only make the edge again on the floor that is there.
    Start {
        /// The floor stays as it is.
        only_edge: bool,
    },
    /// To the next page; on the last one the play area is saved.
    Next,
    /// To the page before.
    Back,
    /// Give up, or close it when it is done.
    End,
    /// Room scale or stationary.
    Choose(SpaceKind),
    /// How the edge is made.
    Use(Method),
    /// The width and depth of the area.
    Size(Vec2),
    /// The radius of the circle.
    Radius(f32),
    /// Correct the floor by this many metres.
    MoveFloor(f32),
    /// Use the floor that is known already.
    KeepFloor,
    /// Measure it again.
    FloorAgain,
    /// Measure it with the headset, which is about to be laid down.
    HeadsetOnFloor,
    /// The area around the user follows them again.
    Free,
    /// Go on here with what somebody has begun on the PC.
    TakeOver,
    /// Take back the last part of the line, or the last corner.
    Undo,
    /// Take back all of it.
    Clear,
    /// The front is where the user looks.
    Front,
}

/// What the keyboard that is open is for.
#[derive(Debug, Clone, PartialEq)]
pub struct Typing {
    /// Decides which keys there are.
    pub purpose: Purpose,
    /// What to type, in the words of the program that asked.
    pub description: String,
    /// The text so far.
    pub text: String,
    /// Show dots instead of the text.
    pub password: bool,
    /// Most characters there may be, 0 for no limit.
    pub most: u32,
    /// It is what the library is searched for.
    pub search: bool,
}

impl Typing {
    /// For the PC's desktop.
    pub fn desktop() -> Self {
        Self { purpose: Purpose::Desktop, description: String::new(), text: String::new(), password: false, most: 0, search: false }
    }

    /// Change the text by what a key writes: characters, or `\x08` to take
    /// the last one away.  False when there is nothing to change: the text is
    /// empty or as long as it may be.
    pub fn take(&mut self, typed: &str) -> bool {
        if typed == "\u{8}" {
            return self.text.pop().is_some();
        }
        if self.most != 0 && self.text.chars().count() + typed.chars().count() > self.most as usize {
            return false;
        }
        self.text.push_str(typed);
        true
    }
}

/// A short message in view.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// Its number among the dashboard's messages.
    pub id: u64,
    /// A picture for it, from [`openvrx_brand::icons`].
    pub icon: &'static str,
    /// Whether it is good or bad news.
    pub tone: Tone,
    /// What it is about: the name of a program or a device.
    pub title: String,
    /// The message.
    pub text: String,
    /// It stays until somebody has read it.
    pub lasting: bool,
}

/// An application that was told to start.
#[derive(Debug, Clone, PartialEq)]
pub struct Starting {
    /// Its key.
    pub key: String,
    /// Its name.
    pub name: String,
    /// When.
    pub since: Instant,
}

/// Under which key the wide picture of an application's launch is kept
/// among [`State::pictures`].
pub fn hero_key(key: &str) -> String {
    format!("hero:{key}")
}

/// Under which key an application's cover is kept among
/// [`State::pictures`].
pub fn poster_key(key: &str) -> String {
    format!("poster:{key}")
}

/// Under which key an application's logo is kept among [`State::pictures`].
pub fn logo_key(key: &str) -> String {
    format!("logo:{key}")
}

/// A picture of an application.
#[derive(Clone)]
pub enum Picture {
    /// It is being read.
    Loading,
    /// There is none, or it can't be read.
    Missing,
    /// Here it is.
    Ready {
        /// The picture.
        texture: egui::TextureHandle,
        /// Its average colour, to fill what it doesn't cover.
        average: egui::Color32,
    },
}

/// The application that draws the world.
#[derive(Debug, Clone, Copy)]
pub struct Running<'a> {
    /// Its session.
    pub session: &'a SessionSummary,
    /// What the library knows about it.
    pub entry: Option<&'a ApplicationEntry>,
}

impl Running<'_> {
    /// Its name for the user.
    pub fn name(&self) -> &str {
        self.entry.map_or(&self.session.name, |e| &e.name)
    }

    /// The key its picture is stored under.
    pub fn key(&self) -> &str {
        &self.session.app_key
    }
}

/// The application that drew the world, was asked to quit, and is still
/// there.
#[derive(Debug, Clone, Copy)]
pub struct Leaving<'a> {
    /// Its key in the library, or the one it calls itself.
    pub key: &'a str,
    /// Its name for the user.
    pub name: &'a str,
    /// How that goes, when it was the user who asked.  `None` while it only
    /// makes room for another one.
    pub closing: Option<&'a Closing>,
}

/// Everything the panels show.
#[derive(Default)]
pub struct State {
    /// What the main panel shows.
    pub page: Page,
    /// The pages before it, the last one at the end.
    pub back: Vec<Page>,
    /// What the library is searched for; empty for all of it.
    pub search: String,
    /// The menu that is open.
    pub popover: Option<Popover>,
    /// What the keyboard is for, while it is open.
    pub keyboard: Option<Typing>,
    /// The hands that type on it.
    pub fingers: Vec<Finger>,
    /// Keys of the keyboard and what they type.
    pub keys: Keyboard,
    /// The runtime's settings, changes that are on their way included.
    pub config: RuntimeConfig,
    /// The applications, once the runtime has listed them.
    pub applications: Option<Vec<ApplicationEntry>>,
    /// Why the runtime can't list them.
    pub library_problem: Option<String>,
    /// Keys of the applications that were played last, the newest first,
    /// whoever started them.
    pub recent: Vec<String>,
    /// Keys of the applications with a star.
    pub favorites: Vec<String>,
    /// What the library lists.
    pub order: LibraryOrder,
    /// The programs that run.
    pub sessions: Vec<SessionSummary>,
    /// What was told to start and hasn't appeared.
    pub starting: Option<Starting>,
    /// What waits until the game before it is gone, whoever told it to start.
    pub waiting: Option<WaitingStart>,
    /// What the user asked to quit and is still there, the last one first.
    pub closing: Vec<Closing>,
    /// The process of the one of those that the user may want to end.  They
    /// are being asked whether they really do.
    pub ending: Option<u32>,
    /// What went wrong last, for the main panel.
    pub problem: Option<String>,
    /// The compositor.
    pub compositor: CompositorStatus,
    /// The headset's camera, once the runtime has told.
    pub camera: Option<CameraStatus>,
    /// What the runtime runs: its drivers above all.  Only asked for while
    /// the settings of the drivers are shown.
    pub runtime: Option<RuntimeInfo>,
    /// The headset tracker, or why the runtime can't tell.  Only asked for
    /// while its settings are shown.
    pub headset_tracker: Option<Result<HeadsetTrackerStatus, String>>,
    /// The refresh rates the headset can do, in whole hertz as the setting
    /// has them, each once and in order.
    pub refresh_rates: Vec<u32>,
    /// The last refreshes.
    pub refreshes: VecDeque<RefreshTiming>,
    /// The devices.
    pub devices: Vec<Device>,
    /// Pages of other programs.
    pub others: Vec<DashboardPage>,
    /// The monitors.
    pub desktop: Desktop,
    /// The sound, when there is any.
    pub sound: Sound,
    /// The play area.
    pub room: Room,
    /// The message in view.
    pub notice: Option<Notice>,
    /// The headset's IPD, for a moment after its knob was moved.  It stands
    /// in for the message in view meanwhile.
    pub ipd: Option<IpdView>,
    /// Controllers and trackers whose drivers were asked to turn them off.
    pub turning_off: TurningOff,
    /// The drivers' icons of the devices, by the devices' ids.
    pub device_icons: HashMap<u32, Picture>,
    /// How the user wants them, from the app's Personalize.
    pub icon_skin: IconSkin,
    /// The time, as Windows writes it.
    pub clock: String,
    /// Pictures of applications by key.
    pub pictures: HashMap<String, Picture>,
    /// The app's advanced settings are shown (its `ui.toml` says so), and
    /// with them the sections that are for them.
    pub advanced: bool,
}

impl State {
    /// The application that draws the world.
    pub fn running(&self) -> Option<Running<'_>> {
        let session = self.sessions.iter().rev().find(|s| s.kind == AppKind::Scene && s.state != SessionState::Stopping)?;
        let entry = self.applications.iter().flatten().find(|e| e.key == session.app_key);
        Some(Running { session, entry })
    }

    /// The application that closes, while no other one draws the world.
    pub fn leaving(&self) -> Option<Leaving<'_>> {
        if self.running().is_some() {
            return None;
        }
        if let Some(closing) = self.closing.first() {
            return Some(Leaving { key: &closing.key, name: &closing.name, closing: Some(closing) });
        }
        let session = self.sessions.iter().rev().find(|s| s.kind == AppKind::Scene)?;
        let entry = self.applications.iter().flatten().find(|e| e.key == session.app_key);
        Some(Leaving { key: &session.app_key, name: entry.map_or(&session.name, |e| &e.name), closing: None })
    }

    /// Whether an application was asked to quit and is still there.
    pub fn closes(&self, key: &str) -> bool {
        let stops = |s: &SessionSummary| s.kind == AppKind::Scene && s.state == SessionState::Stopping && s.app_key == key;
        let asked = self.closing.iter().any(|c| c.key == key) || self.sessions.iter().any(stops);
        asked && self.running().is_none_or(|running| running.key() != key)
    }

    /// Whether the user gave an application a star.
    pub fn is_favorite(&self, key: &str) -> bool {
        self.favorites.iter().any(|favorite| favorite == key)
    }

    /// The applications in the order to show them: what was played last
    /// comes first, then the runtime's order.
    pub fn library(&self) -> Vec<&ApplicationEntry> {
        let mut entries: Vec<&ApplicationEntry> = self.applications.iter().flatten().collect();
        entries.sort_by_key(|e| self.recent.iter().position(|key| *key == e.key).unwrap_or(usize::MAX));
        entries
    }

    /// Whether a name fits what the library is searched for: every word of
    /// it is in the name.
    pub fn is_found(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.search.to_lowercase().split_whitespace().all(|word| name.contains(word))
    }

    /// Whether an application is being started or runs.
    pub fn is_busy(&self, key: &str) -> bool {
        self.starting.as_ref().is_some_and(|s| s.key == key)
    }

    /// What the application that is being started waits for.
    pub fn waits_for(&self) -> Option<String> {
        let starting = self.starting.as_ref()?;
        self.waiting.as_ref().filter(|waiting| waiting.key == starting.key).map(WaitingStart::words)
    }

    /// The page of another program that is shown.
    pub fn other(&self) -> Option<&DashboardPage> {
        match self.page {
            Page::Other(overlay) => self.others.iter().find(|p| p.overlay == overlay),
            _ => None,
        }
    }

    /// The colors of the device icons on the dashboard's rows.  A gradient
    /// that moves in the app stands still here: moving, it would have the
    /// panel drawn and sent to the compositor again thirty times a second,
    /// next to a game that needs the time.
    pub fn icon_colors<'a>(&self, palette: &'a Palette) -> IconColors<'a> {
        IconColors::adapted(palette, &self.icon_skin, Ground::of(palette.surface), None)
    }

    /// The first device with this role that is switched on.
    pub fn device(&self, role: Role) -> Option<&Device> {
        self.devices.iter().find(|d| d.role == role && d.connected)
    }
}

/// A change of the settings.
#[derive(Clone)]
pub struct Edit {
    /// What it changes; of several changes of the same thing only the last
    /// one counts.
    pub name: String,
    change: Arc<dyn Fn(&mut RuntimeConfig) + Send + Sync>,
}

impl Edit {
    /// Describe a change.
    pub fn new(name: impl Into<String>, change: impl Fn(&mut RuntimeConfig) + Send + Sync + 'static) -> Self {
        Self { name: name.into(), change: Arc::new(change) }
    }

    /// Make it.
    pub fn apply(&self, config: &mut RuntimeConfig) {
        (self.change)(config);
    }
}

impl fmt::Debug for Edit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Edit").field(&self.name).finish()
    }
}

/// What the user wants.
#[derive(Debug, Clone)]
pub enum Action {
    /// Show a page.
    Show(Page),
    /// Show the page that was shown before.
    Back,
    /// Open the keyboard to search the library, or close it.
    Search(bool),
    /// Show the whole library again.
    ClearSearch,
    /// Open a menu at the place on the bar (or on the rail, for
    /// [`Popover::Menu`]), or close it.
    Toggle(Popover, egui::Pos2),
    /// Show another menu in the place of the one that is open.
    SwitchMenu(Popover),
    /// Close the menu.
    CloseMenu,
    /// Close the dashboard.
    Close,
    /// Start an application.
    Launch(String),
    /// Take back the start of an application.
    CancelLaunch(String),
    /// Give an application a star, or take it away.
    Favorite(String),
    /// List something else in the library, or in another order.
    Order(LibraryOrder),
    /// Ask a session to quit.
    Quit(u32),
    /// Ask the user whether a process that doesn't quit is to be ended, or
    /// stop asking.
    AskToEnd(Option<u32>),
    /// End it.
    End(u32),
    /// End the runtime.
    Shutdown,
    /// Put the seated origin and the dashboard where the user is.
    Recenter,
    /// Change the settings.
    Configure(Edit),
    /// Show another monitor.
    Monitor(usize),
    /// Magnify the desktop.
    Zoom(f32),
    /// Put the picture of the desktop somewhere else.
    DesktopView(DesktopView),
    /// Bring the screen in the room back to where it is at first, seen from
    /// where the user is now.
    BringDesktop,
    /// What the next pull of the trigger does on the desktop.
    NextClick(Click),
    /// Press some keys together on the desktop.
    Hotkey(Hotkey),
    /// Open the keyboard for the page that is shown, or close it.
    Keyboard(bool),
    /// Open it for the desktop away from the dashboard, or close it.
    DesktopKeyboard(bool),
    /// Press a key of the keyboard.
    Key(Key),
    /// Change the loudness.
    Sound(SoundChange),
    /// Vibrate a device.
    Identify(u32),
    /// Ask a device's driver to turn it off.
    TurnOff(u32),
    /// Show the headset's camera, or stop.
    ShowCamera(bool),
    /// Calibrate the headset tracker, turn it on or off, and the like.
    HeadsetTracker(ToolRequest),
    /// Start or stop measuring the floor.
    MeasureFloor(bool),
    /// The controller that was asked about is on the floor.
    ConfirmFloor,
    /// Put the middle of the play area where the user is.
    CenterRoom,
    /// Undo the last change of the room.
    RestoreRoom,
    /// Set up a play area step by step.
    SetUpRoom(SetupStep),
    /// Turn the front of the play area to where the user looks.
    TurnFront,
    /// Make the play area the largest rectangle between the walls.
    FitRoom,
    /// The user has read what went wrong.
    DismissProblem,
    /// The user has read the message in view.
    DismissNotice,
    /// The user wants a page of another program closed.
    ClosePage(u32),
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::session::AppApi;

    fn session(session: u32, kind: AppKind, state: SessionState, app_key: &str) -> SessionSummary {
        SessionSummary {
            session,
            api: AppApi::OpenVr,
            kind,
            name: "game.exe".into(),
            app_key: app_key.into(),
            pid: 1,
            state,
            fps: 90.0,
            render_size: [0; 2],
        }
    }

    #[test]
    fn the_running_application_is_the_one_that_draws_the_world() {
        let mut state = State::default();
        assert!(state.running().is_none());
        state.sessions = vec![
            session(1, AppKind::Overlay, SessionState::Focused, "overlay"),
            session(2, AppKind::Scene, SessionState::Visible, "steam.app.1"),
            session(3, AppKind::Scene, SessionState::Stopping, "steam.app.2"),
        ];
        let running = state.running().expect("the second one");
        assert_eq!((running.session.session, running.name()), (2, "game.exe"));
        state.applications = Some(crate::sample::applications());
        let key = state.applications.as_ref().unwrap()[0].key.clone();
        state.sessions[1].app_key = key.clone();
        let running = state.running().unwrap();
        assert_eq!((running.name(), running.key()), (state.applications.as_ref().unwrap()[0].name.as_str(), key.as_str()));
    }

    #[test]
    fn a_game_that_was_asked_to_quit_closes_until_it_is_gone_or_back() {
        let mut state = State { sessions: vec![session(3, AppKind::Scene, SessionState::Stopping, "sample.app.2")], ..State::default() };
        // It makes room for another one.
        let leaving = state.leaving().expect("it is still there");
        assert_eq!((leaving.name, leaving.closing), ("game.exe", None));
        assert!(state.closes("sample.app.2") && !state.closes("sample.app.1"));
        // The user made it quit, and it has left VR.
        state.sessions.clear();
        assert!(state.leaving().is_none());
        state.closing = vec![Closing { pid: 1, key: "sample.app.2".into(), name: "Two".into(), seconds: 3, in_vr: false, can_end: false }];
        assert_eq!(state.leaving().map(|l| (l.key, l.name, l.closing.is_some())), Some(("sample.app.2", "Two", true)));
        // Another one runs meanwhile.
        state.sessions = vec![session(4, AppKind::Scene, SessionState::Focused, "sample.app.1")];
        assert!(state.leaving().is_none() && state.closes("sample.app.2"));
        // The user came back to it.
        state.sessions = vec![session(5, AppKind::Scene, SessionState::Focused, "sample.app.2")];
        assert!(!state.closes("sample.app.2"));
        // A tool that quits is no game.
        *state.sessions.first_mut().unwrap() = session(6, AppKind::Overlay, SessionState::Stopping, "tool");
        state.closing.clear();
        assert!(state.leaving().is_none() && !state.closes("tool"));
    }

    #[test]
    fn a_search_finds_names_with_all_its_words() {
        let mut state = State::default();
        assert!(state.is_found("Anything"), "nothing is searched for");
        state.search = " moon  THE".into();
        assert!(state.is_found("The Far Side of the Moon") && !state.is_found("Moonlight"));
        state.search = "über".into();
        assert!(state.is_found("Übermorgenland"));
    }

    #[test]
    fn what_was_played_last_comes_first() {
        let mut state = State { applications: Some(crate::sample::applications()), ..State::default() };
        let keys: Vec<String> = state.library().iter().map(|e| e.key.clone()).collect();
        state.recent = vec![keys[3].clone(), "gone".into(), keys[1].clone()];
        let sorted: Vec<String> = state.library().iter().map(|e| e.key.clone()).collect();
        assert_eq!(sorted[..4], [keys[3].clone(), keys[1].clone(), keys[0].clone(), keys[2].clone()]);
    }

    #[test]
    fn devices_carry_their_drivers_icon_what_their_driver_can_do_and_the_ipd() {
        use openvrx_core::device::{DeviceAppearance, DeviceDescriptor, DeviceId};
        use openvrx_assets::{IconKind, IconState};
        use openvrx_core::pose::{Pose, TrackingResult};
        use openvrx_core::time::Timestamp;

        let snapshot = |class, result, ipd| DeviceSnapshot {
            descriptor: DeviceDescriptor {
                id: DeviceId(7),
                class,
                serial: "TEST-7".into(),
                model: "Test".into(),
                manufacturer: String::new(),
                tracking_system: String::new(),
                provider: "test".into(),
                firmware: String::new(),
                interfaces: Vec::new(),
                autospawn: true,
                handedness: None,
                appearance: DeviceAppearance { icon_driver: Some("mine".into()), icon_key: Some("HMD".into()), ..DeviceAppearance::default() },
            },
            connected: true,
            pose: Pose { result, ..Pose::default() },
            input: Default::default(),
            battery: None,
            first_seen: Timestamp::ZERO,
            last_update: Timestamp::ZERO,
            activated: true,
            pose_updates: 0,
            display_modes: Vec::new(),
            quality: None,
            can_power_off: true,
            ipd,
        };
        let headset = Device::new(&snapshot(DeviceClass::HeadMountedDisplay, TrackingResult::Lost, Some(0.0642))).unwrap();
        assert_eq!(headset.ipd, Some(0.0642));
        assert!(headset.can_power_off);
        let icon = &headset.icon;
        assert_eq!((icon.driver.as_deref(), icon.key.as_deref()), (Some("mine"), Some("HMD")));
        assert_eq!((icon.kind, icon.state), (IconKind::Headset, IconState::SearchingAlert));
        let mut tracker = snapshot(DeviceClass::GenericTracker, TrackingResult::Valid, None);
        assert_eq!((Device::new(&tracker).unwrap().icon.kind, Device::new(&tracker).unwrap().icon.state), (IconKind::Tracker, IconState::Ready));
        // Hidden from apps: idle, as in the app's lists.
        tracker.activated = false;
        assert_eq!(Device::new(&tracker).unwrap().icon.state, IconState::Standby);
        tracker.pose.result = TrackingResult::Lost;
        assert_eq!(Device::new(&tracker).unwrap().icon.state, IconState::StandbyAlert);
        tracker.connected = false;
        assert_eq!(Device::new(&tracker).unwrap().icon.state, IconState::Off);
    }

    #[test]
    fn a_text_has_an_end_and_a_beginning() {
        let mut typing = Typing { most: 3, ..Typing::desktop() };
        assert!(!typing.take("\u{8}"), "there is nothing to take away");
        assert!(typing.take("ä") && typing.take("bc") && !typing.take("d"));
        assert!(typing.take("\u{8}") && typing.take("x"));
        assert_eq!(typing.text, "äbx");
    }
}
