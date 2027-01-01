//! The dashboard at work: it waits until it is opened, and then draws, points
//! and does what the user wants.

mod actions;
mod beams;
mod clock;
mod devices;
mod direct;
mod first_room;
mod floor;
mod room;
mod frame;
mod news;
mod pc;
mod programs;
mod screens;
mod typing;
mod wanted;

use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::Pos2;
use glam::Vec3;
use openvrx_client::{ClientError, RuntimeLink};
use openvrx_config::OpensOn;
use openvrx_core::runtime::RuntimeState;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::protocol::{Request, Response};
use openvrx_ipc::shared::{Placement, RUNTIME_DASHBOARD_OPEN};

use crate::cues::Cues;
use crate::desktop::{DesktopInput, DesktopSource};
use crate::easel::Panel;
use crate::fingers::Fingers;
use crate::gpu::GpuError;
use crate::hands::Hands;
use crate::notices::{Batteries, Notices};
use crate::pictures::Loader;
use crate::placement::{Drag, Follower, Stand};
use crate::pointer::{Part, Pointer};
use crate::stage::{Stage, Trouble};
use crate::state::{Edit, Page, Picture, Popover, State};
use crate::ui::Marks;
use crate::worker::{Order, Watch, Worker};
use crate::aim::Eye;
use crate::snap::Snap;
use crate::{geometry::Surface, DashboardOptions};

/// How often the dashboard looks whether it was opened.
const IDLE: Duration = Duration::from_millis(20);
/// Longest wait for a frame; without a display none come.
const PATIENCE: Duration = Duration::from_millis(50);
/// Time before the runtime is asked for a session again.
const RETRY: Duration = Duration::from_millis(400);
/// How long the dashboard takes to appear.
const APPEARING: f32 = 0.18;

/// What a test can see of the dashboard.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// Frames drawn so far.
    pub frames: u64,
    /// Sessions opened so far.
    pub stages: u32,
    /// The dashboard is open.
    pub open: bool,
    /// The page.
    pub page: Page,
    /// The menu.
    pub popover: Option<Popover>,
    /// The keyboard's text, while it is open.
    pub typed: Option<String>,
    /// The message in view: its title and its text.
    pub notice: Option<(String, String)>,
    /// What went wrong.
    pub problem: Option<String>,
    /// Where things are on each panel that is shown.
    pub marks: Vec<(Panel, Marks)>,
    /// Where the parts are in the tracking space.
    pub surfaces: Vec<(Part, Surface)>,
}

/// Lets a test look into the dashboard.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct Probe {
    seen: Mutex<Seen>,
    broken: std::sync::atomic::AtomicBool,
}

impl Probe {
    /// What there is now.
    pub fn seen(&self) -> Seen {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Have the graphics device fail at the next frame.
    pub fn break_graphics(&self) {
        self.broken.store(true, Ordering::Release);
    }

    fn write(&self, change: impl FnOnce(&mut Seen)) {
        change(&mut self.seen.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// What the user sees at the moment, and how.
struct View {
    open: bool,
    /// From 0 to 1 while the dashboard appears.
    appearing: f32,
    /// Where the head is, or was when that was known last.
    head: Option<Placement>,
    /// The eye without the noise of the tracking.
    eyes: Option<Eye>,
    eye: Vec3,
    /// When the map of the room was drawn last.
    map: Option<Instant>,
    /// Where it is; unknown until the head's place is known.
    stand: Option<Stand>,
    /// Where the keyboard stands while it is open and not in the bar's place.
    keys: Option<Stand>,
    /// How long nobody has known where the head is.
    lost: f32,
    /// How far the user has dragged it, kept for the next time.
    moved: (f32, f32),
    drag: Option<Drag>,
    /// The button the open menu belongs to.
    popover_at: Pos2,
    /// Keeps messages in view while the dashboard is closed.
    follower: Option<Follower>,
    /// The panel the pointer is on, and where.
    over: Option<(Panel, Pos2)>,
    /// The button that catches it.
    snap: Snap,
    /// What the pointer was on when it was drawn last.
    hovered: Option<(Panel, String)>,
    /// Which panels are shown, and when they have to be drawn again.
    shown: [Option<Instant>; Panel::ALL.len()],
    /// Something about the [`State`] changed.
    dirty: bool,
    /// Nothing is shown.
    quiet: bool,
}

impl View {
    fn new() -> Self {
        Self {
            open: false,
            appearing: 0.0,
            head: None,
            eyes: None,
            eye: Vec3::new(0.0, 1.6, 0.0),
            map: None,
            stand: None,
            keys: None,
            lost: 0.0,
            moved: (0.0, 0.0),
            drag: None,
            popover_at: Pos2::ZERO,
            follower: None,
            over: None,
            snap: Snap::default(),
            hovered: None,
            shown: Default::default(),
            dirty: true,
            quiet: true,
        }
    }
}

/// The program.
pub(crate) struct App {
    link: Arc<RuntimeLink>,
    worker: Worker,
    loader: Option<Loader>,
    input: Box<dyn DesktopInput>,
    source: Box<dyn DesktopSource>,
    cues: Cues,
    folder: PathBuf,
    probe: Option<Arc<Probe>>,

    stage: Option<Stage>,
    /// When to try to make one.
    again: Instant,
    /// The last trouble, so that it isn't logged over and over.
    trouble: String,

    state: State,
    view: View,
    look: news::Look,
    hands: Hands,
    pointer: Pointer,
    fingers: Fingers,
    /// What is seen of the hands: it comes and goes softly.
    lights: beams::Lights,
    pc: pc::Pc,
    /// The desktop in the room, used while the dashboard is closed.
    direct: direct::DirectUse,
    programs: programs::Programs,
    typing: typing::For,
    notices: Notices,
    /// The drivers' icons of the devices.
    device_art: devices::DeviceArt,
    /// When the headset's IPD was last shown moving.
    ipd_since: Option<Instant>,
    batteries: Batteries,
    /// Somebody asked for the page while the dashboard was closed, so it
    /// opens on that one.
    page_asked: bool,
    floor: Option<floor::Measuring>,
    /// The floor is measured with the headset itself.
    headset_floor: Option<openvrx_room_setup::HeadsetFloor>,
    /// The setup of the play area, besides what `state` knows.
    tracer: room::Tracer,
    /// Tells the runtime while the room is set up here.
    claim: openvrx_room_setup::Claim,
    /// Asks for a play area while there is none; `None` when it mustn't.
    first_room: Option<openvrx_room_setup::Asking>,
    /// Changes of the settings that the runtime may not have yet.
    edits: Vec<(u64, Edit)>,
    edit: u64,
    /// When the user last changed things that are read back.
    changed_sound: Option<Instant>,
    changed_room: Option<Instant>,
    watch: Watch,
    /// Where to go on with the runtime's events.
    events: u64,
    clock: Option<Instant>,
    start: Instant,
    last: Instant,
    /// When the frame before is seen, on the runtime's clock.
    last_shown: u64,
    ended: bool,
}

impl App {
    /// Connect to the runtime.
    pub fn new(options: DashboardOptions) -> Result<Self, ClientError> {
        let link = RuntimeLink::connect(&options.connect)?;
        let parts = options.parts;
        let sound = Arc::clone(&parts);
        let worker = Worker::start(options.connect, Box::new(move || sound.sound()));
        let worker = worker.map_err(|error| ClientError::StartFailed(format!("no thread: {error}")))?;
        let loader = Loader::start().inspect_err(|error| tracing::warn!(%error, "applications have no pictures")).ok();
        let now = Instant::now();
        let mut app = Self {
            worker,
            loader,
            input: parts.input(),
            source: parts.desktop(),
            cues: Cues::new(parts.cues()),
            look: news::Look::new(options.appearance),
            folder: options.folder,
            probe: options.probe,
            stage: None,
            again: now,
            trouble: String::new(),
            state: State::default(),
            view: View::new(),
            hands: Hands::default(),
            pointer: Pointer::default(),
            fingers: Fingers::default(),
            lights: beams::Lights::default(),
            pc: pc::Pc::default(),
            direct: direct::DirectUse::default(),
            programs: programs::Programs::default(),
            typing: typing::For::Nobody,
            notices: Notices::default(),
            device_art: devices::DeviceArt::default(),
            ipd_since: None,
            batteries: Batteries::default(),
            page_asked: false,
            floor: None,
            headset_floor: None,
            tracer: room::Tracer::default(),
            claim: openvrx_room_setup::Claim::new(openvrx_room_setup::SetupPlace::Headset),
            first_room: options.ask_for_room.then(openvrx_room_setup::Asking::default),
            edits: Vec::new(),
            edit: 0,
            changed_sound: None,
            changed_room: None,
            watch: Watch::default(),
            events: link.newest_event(),
            clock: None,
            start: now,
            last: now,
            last_shown: 0,
            ended: false,
            link,
        };
        app.read_memory();
        Ok(app)
    }

    /// Work until the runtime ends.  Returns the exit code.
    pub fn run(mut self) -> i32 {
        while !self.ended && self.link.is_alive() {
            self.hear();
            let Some(mut stage) = self.stage.take() else {
                if Instant::now() >= self.again {
                    self.set_up();
                }
                if self.stage.is_none() {
                    std::thread::sleep(IDLE);
                }
                continue;
            };
            if stage.tools.session.should_quit() {
                // The runtime ends, or only the compositor did, or the user
                // ended the dashboard's session.
                drop(stage);
                if !self.runtime_goes_on() {
                    break;
                }
                self.lose("the runtime closed the session".into());
                continue;
            }
            match self.step(&mut stage) {
                Ok(()) => self.stage = Some(stage),
                Err(trouble) => {
                    drop(stage);
                    self.lose(trouble.to_string());
                }
            }
        }
        self.let_go();
        tracing::info!("the runtime has ended");
        0
    }

    fn runtime_goes_on(&self) -> bool {
        match self.link.request(Request::GetStatus) {
            Ok(Response::Status { state, .. }) => state != RuntimeState::Stopping,
            Ok(_) => true,
            Err(_) => false,
        }
    }

    fn set_up(&mut self) {
        self.look.refresh(&self.state.config.dashboard);
        self.events = self.link.newest_event();
        match Stage::new(&self.link, self.look.appearance()) {
            Ok(stage) => {
                tracing::info!(session = stage.tools.session.id(), adapter = format!("{:x}", stage.tools.gpu.luid()), "ready");
                self.trouble.clear();
                self.stage = Some(stage);
                self.view.dirty = true;
                if let Some(probe) = &self.probe {
                    probe.write(|seen| seen.stages += 1);
                }
                self.read_programs();
                // It may have begun before anybody listened.
                self.worker.order(Order::WhatRuns);
            }
            Err(error) => self.lose(error.to_string()),
        }
    }

    /// The session or the graphics device is gone.  It is made again soon.
    fn lose(&mut self, trouble: String) {
        if trouble != self.trouble {
            tracing::info!(trouble, "the dashboard can't be shown for now");
            self.trouble = trouble;
        }
        self.again = Instant::now() + RETRY;
        self.let_go();
        // Pictures belong to the context that is gone.
        self.state.pictures.clear();
        self.forget_device_icons();
        self.programs.forget();
        let moved = self.view.moved;
        self.view = View { moved, ..View::new() };
        self.lights = beams::Lights::default();
        self.end_visit();
        self.state.keyboard = None;
        self.typing = typing::For::Nobody;
    }

    /// Let go of the PC's mouse and of what games don't get, and stop looking
    /// at the PC's screen.
    fn let_go(&mut self) {
        self.end_direct_use();
        self.let_go_of_screen();
        self.release_mouse();
        self.source.stop();
        self.state.desktop.shown = false;
    }

    fn step(&mut self, stage: &mut Stage) -> Result<(), Trouble> {
        self.hear_events(stage.tools.session.id());
        let open = self.link.block().flags.load(Ordering::Acquire) & RUNTIME_DASHBOARD_OPEN != 0;
        if open != self.view.open {
            if open {
                self.opened(stage);
            } else {
                self.closed(stage)?;
            }
        }
        self.cues.dashboard(open, &self.state.config.audio, Instant::now());
        self.hear_problem();
        // After closing, which tells the user about a setup they left.
        self.ask_for_room();
        self.claim_room();
        if self.state.keyboard.is_none() {
            // The next keyboard appears where the user is by then.
            self.view.keys = None;
        }
        self.load_pictures(stage);
        self.load_device_icons(stage.easel.context());
        self.pass_ipd();
        self.choose_notice();
        self.tell_worker();
        // The desktop away from the panel stays in view.
        let desktop_out = self.desktop_is_out();
        let shown = self.state.notice.is_some() || self.state.ipd.is_some();
        let active = open || desktop_out || self.state.keyboard.is_some() || shown || self.programs.wants_pointer(open) || self.lights.are_on() || self.holds_inputs();
        if !active {
            if !self.view.quiet {
                stage.hide()?;
                self.view.shown = Default::default();
                self.view.quiet = true;
                self.publish_probe(None, stage);
            }
            self.last = Instant::now();
            std::thread::sleep(IDLE);
            return Ok(());
        }
        self.view.quiet = false;
        let time = match stage.tools.session.wait_frame(PATIENCE) {
            Ok(ticket) => {
                stage.tools.session.begin_frame(ticket.index);
                ticket.display_time_ns
            }
            Err(ClientError::Timeout) => shared_now_ns(),
            Err(error) => return Err(error.into()),
        };
        let broken = self.probe.as_ref().is_some_and(|p| p.broken.swap(false, Ordering::AcqRel));
        if broken || !stage.tools.gpu.is_alive() {
            return Err(GpuError::lost().into());
        }
        self.frame(stage, time)
    }

    fn opened(&mut self, stage: &mut Stage) {
        self.end_direct_use();
        self.pc.front = false;
        if self.look.refresh(&self.state.config.dashboard) {
            stage.easel.restyle(self.look.appearance());
        }
        let still = self.look.appearance().reduce_motion;
        // What was shown without the dashboard goes unless it is needed still.
        let shown = self.view.shown;
        self.view = View { open: true, appearing: if still { 1.0 } else { 0.0 }, moved: self.view.moved, shown, quiet: false, ..View::new() };
        self.pointer.reset();
        self.programs.leave(&self.link);
        self.state.popover = None;
        self.state.desktop.monitors = self.source.monitors();
        // It is tried again at once.
        (self.state.desktop.problem, self.pc.again) = (None, None);
        if !std::mem::take(&mut self.page_asked) {
            self.choose_first_page();
        }
        match self.state.page {
            Page::Playing if !self.has_game() => self.state.page = Page::Library,
            Page::Other(_) if self.state.other().is_none() => self.state.page = Page::Library,
            _ => {}
        }
        self.read_headset();
        self.clock = None;
    }

    /// The page the user wants the dashboard to open on.
    fn choose_first_page(&mut self) {
        match self.state.config.dashboard.layout.opens_on {
            OpensOn::Last => {}
            // Without a monitor there is no desktop.
            OpensOn::Desktop if !self.state.desktop.monitors.is_empty() => {
                if self.state.page != Page::Desktop {
                    let last = self.state.desktop.monitors.len() - 1;
                    self.state.desktop.selected = self.state.desktop.selected.min(last);
                    self.pc.center();
                    self.state.page = Page::Desktop;
                }
            }
            OpensOn::Library | OpensOn::Desktop => self.state.page = Page::Library,
        }
    }

    /// What was looked for, and where the user has been, belongs to one visit.
    fn end_visit(&mut self) {
        self.state.popover = None;
        self.state.ending = None;
        self.state.search.clear();
        self.state.back.clear();
        self.stop_room_work();
    }

    fn closed(&mut self, stage: &mut Stage) -> Result<(), Trouble> {
        self.let_go_of_screen();
        self.pc.front = false;
        // The light of the hands goes out in the frames that follow, and the
        // desktop away from the panel may stay, without a break.
        stage.hide_panels()?;
        self.programs.leave(&self.link);
        self.programs.keep_only(&self.link, &[]);
        self.let_go();
        if !(self.state.desktop.view.is_out() && self.state.config.dashboard.desktop.stays) {
            // Large pictures that nobody sees.
            stage.desktop = None;
        }
        self.end_visit();
        if !matches!(self.typing, typing::For::Program(_)) {
            self.state.keyboard = None;
            self.typing = typing::For::Nobody;
        }
        self.view = View { moved: self.view.moved, eye: self.view.eye, ..View::new() };
        self.view.quiet = false;
        self.pointer.reset();
        Ok(())
    }

    /// Tell the worker what is worth asking for.
    fn tell_worker(&mut self) {
        let watch = Watch {
            open: self.view.open,
            desktop: self.desktop_is_out(),
            timing: self.state.page == Page::Settings(crate::state::Section::Status),
            room: self.state.page == Page::Room,
            drivers: self.state.page == Page::Settings(crate::state::Section::SteamVr),
            headset_tracker: self.state.advanced && self.state.page == Page::Settings(crate::state::Section::Tracking),
            starting: self.state.starting.is_some(),
        };
        if watch != self.watch {
            self.watch = watch;
            self.worker.order(Order::Watch(watch));
        }
    }

    fn load_pictures(&mut self, stage: &Stage) {
        let Some(loader) = &self.loader else { return };
        while let Some(loaded) = loader.next() {
            let picture = match loaded.picture {
                Some((image, average)) => {
                    let texture = stage.easel.context().load_texture(&loaded.key, image, egui::TextureOptions::LINEAR);
                    Picture::Ready { texture, average }
                }
                None => Picture::Missing,
            };
            self.state.pictures.insert(loaded.key, picture);
            self.view.dirty = true;
        }
        // What is wanted only changes with something that is drawn again.
        if !self.view.open || !self.view.dirty {
            return;
        }
        for wanted::Wanted { key, path, size } in wanted::pictures(&self.state) {
            if let Entry::Vacant(place) = self.state.pictures.entry(key) {
                if let Some(path) = &path {
                    loader.read(place.key(), path, size);
                }
                place.insert(if path.is_some() { Picture::Loading } else { Picture::Missing });
            }
        }
    }

    /// Have it heard when something new didn't work.
    fn hear_problem(&mut self) {
        self.cues.problem(self.state.problem.as_deref(), &self.state.config.audio, Instant::now());
    }

    fn choose_notice(&mut self) {
        let notice = self.notices.current(self.view.open);
        if notice != self.state.notice.as_ref() {
            self.state.notice = notice.cloned();
            self.view.dirty = true;
            self.view.follower = None;
        }
    }

    fn publish_probe(&self, surfaces: Option<Vec<(Part, Surface)>>, stage: &Stage) {
        let Some(probe) = &self.probe else { return };
        probe.write(|seen| {
            seen.frames += 1;
            seen.open = self.view.open;
            seen.page = self.state.page;
            seen.popover = self.state.popover;
            seen.typed = self.state.keyboard.as_ref().map(|k| k.text.clone());
            seen.notice = self.state.notice.as_ref().map(|n| (n.title.clone(), n.text.clone()));
            seen.problem.clone_from(&self.state.problem);
            let shown = Panel::ALL.iter().filter(|p| self.view.shown[**p as usize].is_some());
            seen.marks = shown.map(|p| (*p, stage.easel.marks(*p))).collect();
            seen.surfaces = surfaces.unwrap_or_default();
        });
    }
}
