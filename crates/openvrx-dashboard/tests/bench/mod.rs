//! A dashboard that runs against a runtime of the test, and a user who
//! points and clicks with made-up controllers.

// Not every test uses all of it.
#![allow(dead_code, unused_imports)]

#[cfg_attr(windows, path = "drawing/windows.rs")]
#[cfg_attr(target_os = "linux", path = "drawing/linux.rs")]
pub mod drawing;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use glam::{Quat, Vec2, Vec3};
use openvrx_audio::cues::{Cue, CuePlayer};
use openvrx_client::graphics::OpenSwapchain;
use openvrx_client::{AppIdentity, ClientError, ConnectOptions, Overlay, RuntimeLink, Session};
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_compositor::headless::OverlayRecord;
use openvrx_core::pose::Pose;
use openvrx_dashboard::desktop::{DesktopInput, DesktopSource, InputEvent};
use openvrx_dashboard::easel::Panel;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu};
use openvrx_dashboard::sound::{SoundControl, Wanted};
use openvrx_dashboard::state::{Direction, Endpoint, Monitor, Sound, SoundChange};
use openvrx_dashboard::{run, DashboardOptions, Parts, Probe, Seen};
use openvrx_ipc::formats::RGBA8_SRGB;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppKind, OverlayAnchor, SwapchainRequest};
use openvrx_ipc::shared::{AppEvent, Placement};
pub use openvrx_sessions::testing::{TestOptions, TestRuntime, HEADSET, LEFT, RIGHT};

/// How long something may take, and after how long without a frame there is
/// nothing to draw any more.  On Linux the processor draws, and the runtime's
/// compositor and other tests need it too.
pub const LONGEST: Duration = Duration::from_secs(if cfg!(windows) { 5 } else { 30 });
const STILL: Duration = Duration::from_millis(if cfg!(windows) { 300 } else { 1000 });

/// The card of a compositor that draws in earnest.  The software renderer has
/// to be asked for on Linux, where there may be nothing else.
pub const CARD: AdapterChoice = if cfg!(windows) { AdapterChoice::First } else { AdapterChoice::Software };

/// The size of the made-up monitor.
pub const MONITOR: [i32; 4] = [-100, 50, 540, 410];

/// Wait until something is the case.  Panics when it takes too long.
#[track_caller]
pub fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + LONGEST;
    while !condition() {
        assert!(Instant::now() < deadline, "waited in vain for: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What stands in for the PC: nothing the dashboard does reaches the real
/// mouse, keyboard or loudness.
#[derive(Clone)]
pub struct Pc {
    pub events: Arc<Mutex<Vec<InputEvent>>>,
    pub sound: Arc<Mutex<Sound>>,
    /// Why there are no pictures of the desktop, while there are none.
    pub problem: Arc<Mutex<Option<String>>>,
    /// The dashboard's sounds that would have been heard.
    pub cues: Arc<Mutex<Vec<Cue>>>,
}

impl Default for Pc {
    fn default() -> Self {
        let output = Endpoint { name: "Test speakers".into(), level: 0.5, muted: false };
        let sound = Sound { output: Some(output), outputs: vec!["Test speakers".into()], ..Sound::default() };
        Self { events: Arc::default(), sound: Arc::new(Mutex::new(sound)), problem: Arc::default(), cues: Arc::default() }
    }
}

impl SoundControl for Pc {
    fn read(&mut self, _wanted: &Wanted) -> Sound {
        self.sound.lock().unwrap().clone()
    }

    fn change(&mut self, _wanted: &Wanted, change: SoundChange) -> Result<(), String> {
        let mut sound = self.sound.lock().unwrap();
        let output = sound.output.as_mut().unwrap();
        match change {
            SoundChange::Level(Direction::Output, level) => output.level = level,
            SoundChange::Mute(Direction::Output, muted) => output.muted = muted,
            _ => return Err("there is no microphone".into()),
        }
        Ok(())
    }
}

impl CuePlayer for Pc {
    fn play(&mut self, cue: Cue, _volume: f32, _after: Duration) {
        self.cues.lock().unwrap().push(cue);
    }

    fn stay_ready(&mut self, _ready: bool) {}
}

impl DesktopInput for Pc {
    fn send(&mut self, desktop: [i32; 4], events: &[InputEvent]) -> Result<(), String> {
        assert_eq!(desktop, MONITOR);
        self.events.lock().unwrap().extend_from_slice(events);
        Ok(())
    }
}

/// A desktop of one colour that never changes.
struct Blue {
    drawn: bool,
    problem: Arc<Mutex<Option<String>>>,
}

impl DesktopSource for Blue {
    fn monitors(&mut self) -> Vec<Monitor> {
        vec![Monitor { device: "test".into(), area: MONITOR, primary: true }]
    }

    fn draw(&mut self, gpu: &Gpu, _monitor: &Monitor, canvas: &Canvas) -> Result<bool, String> {
        if let Some(problem) = self.problem.lock().unwrap().clone() {
            return Err(problem);
        }
        let [width, height] = canvas.size();
        canvas.write(gpu, &[20, 40, 200, 255].repeat((width * height) as usize));
        Ok(!std::mem::replace(&mut self.drawn, true))
    }

    fn stop(&mut self) {
        self.drawn = false;
    }
}

impl Parts for Pc {
    fn sound(&self) -> Box<dyn SoundControl> {
        Box::new(self.clone())
    }

    fn cues(&self) -> Box<dyn CuePlayer> {
        Box::new(self.clone())
    }

    fn desktop(&self) -> Box<dyn DesktopSource> {
        Box::new(Blue { drawn: false, problem: Arc::clone(&self.problem) })
    }

    fn input(&self) -> Box<dyn DesktopInput> {
        Box::new(self.clone())
    }
}

/// The runtime, the dashboard and the user.
pub struct Bench {
    pub test: Option<TestRuntime>,
    pub probe: Arc<Probe>,
    pub pc: Pc,
    pub folder: PathBuf,
    thread: Option<JoinHandle<i32>>,
}

impl Bench {
    pub fn start() -> Self {
        Self::with(TestOptions::default())
    }

    pub fn with(options: TestOptions) -> Self {
        Self::on(TestRuntime::with(options))
    }

    /// Start the dashboard for a runtime that runs.  It doesn't ask for a
    /// play area by itself: the test runtime's room has none.
    pub fn on(test: TestRuntime) -> Self {
        Self::asking(test, false)
    }

    /// Start the dashboard, asking for a play area while there is none, or
    /// not.
    pub fn asking(test: TestRuntime, ask_for_room: bool) -> Self {
        let folder = std::env::temp_dir().join(format!("openvrx-dashboard-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (probe, pc) = (Arc::new(Probe::default()), Pc::default());
        let options = DashboardOptions {
            // Stock until a test writes its own look there.
            appearance: Some(folder.join("ui.toml")),
            folder: folder.clone(),
            log: None,
            parts: Arc::new(pc.clone()),
            probe: Some(Arc::clone(&probe)),
            ask_for_room,
            ..DashboardOptions::default()
        };
        let thread = std::thread::spawn(move || run(options));
        let bench = Self { test: Some(test), probe, pc, folder, thread: Some(thread) };
        wait_until("the dashboard is ready", || bench.seen().stages == 1);
        bench
    }

    pub fn test(&self) -> &TestRuntime {
        self.test.as_ref().expect("the runtime runs")
    }

    pub fn seen(&self) -> Seen {
        self.probe.seen()
    }

    /// End the runtime.  Returns the dashboard's exit code.
    pub fn end(&mut self) -> i32 {
        drop(self.test.take());
        let thread = self.thread.take().expect("it runs");
        wait_until("the dashboard has ended", || thread.is_finished());
        thread.join().expect("the dashboard didn't panic")
    }

    /// Press and let go of the system button.
    pub fn system_button(&self) {
        self.test().set_input(RIGHT, "/input/system/click", 1.0);
        std::thread::sleep(Duration::from_millis(30));
        self.test().set_input(RIGHT, "/input/system/click", 0.0);
    }

    /// Open the dashboard and wait until all of it is there.
    pub fn open(&self) {
        self.system_button();
        wait_until("the dashboard is open", || self.seen().open && self.seen().marks.len() >= 2);
        self.frames(25);
    }

    pub fn close(&self) {
        self.system_button();
        wait_until("the dashboard is closed", || !self.seen().open);
    }

    /// Wait until the dashboard has drawn some frames, or has nothing to
    /// draw any more.
    pub fn frames(&self, count: u64) {
        let start = self.seen().frames;
        let (mut last, mut since) = (start, Instant::now());
        wait_until("the dashboard draws", || {
            let now = self.seen().frames;
            if now != last {
                (last, since) = (now, Instant::now());
            }
            now >= start + count || since.elapsed() > STILL
        });
    }

    /// An overlay of the dashboard, as the compositor knows it.
    pub fn overlay(&self, name: &str) -> OverlayRecord {
        let key = format!("openvrx.dashboard.{name}");
        self.test().compositor.overlays().into_iter().find(|o| o.setup.key == key).unwrap_or_else(|| panic!("there is no {key}"))
    }

    /// Names of the dashboard's overlays that can be seen.
    pub fn visible(&self) -> Vec<String> {
        let overlays = self.test().compositor.overlays();
        overlays.iter().filter(|o| o.state.visible).filter_map(|o| o.setup.key.strip_prefix("openvrx.dashboard.").map(str::to_owned)).collect()
    }

    /// Where a place of a panel is in the tracking space.  Worked out from what the
    /// compositor was told, not with the dashboard's own code.
    pub fn place(&self, panel: Panel, at: egui::Pos2) -> Vec3 {
        let size = panel.size();
        let record = self.overlay(&format!("{panel:?}").to_lowercase());
        let standing = on_overlay(&record, Vec2::new(at.x / size.x, at.y / size.y), size.y / size.x);
        let (origin, turn) = self.test().room().standing_origin();
        origin + turn * standing
    }

    /// Point a controller at something from where a hand would be.
    pub fn point(&self, hand: u32, target: Vec3) {
        self.point_from(Vec3::new(if hand == LEFT { -0.2 } else { 0.2 }, 1.15, -0.25), hand, target);
    }

    /// The same with a hand that is somewhere else.
    pub fn point_from(&self, origin: Vec3, hand: u32, target: Vec3) {
        let towards = Quat::from_rotation_arc(Vec3::NEG_Z, (target - origin).normalize());
        self.test().set_pose(hand, Pose { position: origin, orientation: towards, ..Pose::identity_valid() });
        // The hand is followed smoothly.
        self.frames(30);
    }

    /// Where something is that the user can touch.
    pub fn find(&self, name: &str) -> (Panel, egui::Pos2) {
        let mut found = None;
        wait_until(&format!("there is a {name}"), || {
            let marks = self.seen().marks;
            // Keys have the number of their row in their names, too.
            let is_it = |key: &str| key.strip_prefix(name).is_some_and(|rest| rest.is_empty() || (name.starts_with("key:") && rest.starts_with(':')));
            found = marks.iter().find_map(|(panel, marks)| {
                let (_, place) = marks.places.iter().find(|(key, _)| is_it(key))?;
                Some((*panel, place.center()))
            });
            found.is_some()
        });
        found.expect("it was found")
    }

    pub fn point_at(&self, hand: u32, name: &str) {
        let (panel, at) = self.find(name);
        self.point(hand, self.place(panel, at));
    }

    pub fn trigger(&self, hand: u32, value: f32) {
        self.test().set_input(hand, "/input/trigger/value", value);
        self.test().set_input(hand, "/input/trigger/click", if value > 0.9 { 1.0 } else { 0.0 });
        self.frames(8);
    }

    pub fn pull(&self, hand: u32) {
        self.trigger(hand, 1.0);
        self.trigger(hand, 0.0);
    }

    /// Point at something and click it, with the right hand.
    pub fn click(&self, name: &str) {
        self.point_at(RIGHT, name);
        self.pull(RIGHT);
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        drop(self.test.take());
        if let Some(thread) = self.thread.take() {
            // If it panicked, the test has failed already.
            let _ = thread.join();
        }
        // What is left in the temporary folder harms nobody.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A place on an overlay in the standing space; `uv` from the upper left.
pub fn on_overlay(record: &OverlayRecord, uv: Vec2, height_per_width: f32) -> Vec3 {
    let state = &record.state;
    let OverlayAnchor::Room { transform, .. } = &state.anchor else { panic!("it hangs on a device") };
    let width = state.width_m;
    let y = (0.5 - uv.y) * width * height_per_width;
    let local = if state.curvature > 1e-4 {
        let radius = width / (std::f32::consts::TAU * state.curvature);
        let angle = (uv.x - 0.5) * width / radius;
        Vec3::new(radius * angle.sin(), y, radius - radius * angle.cos())
    } else {
        Vec3::new((uv.x - 0.5) * width, y, 0.0)
    };
    let placement = Placement::from_rows(transform);
    placement.translation() + placement.rotation() * local
}

/// Another program.
pub struct Program {
    pub session: Arc<Session>,
    events: u64,
    chains: Vec<OpenSwapchain>,
    // After the chains, and the device after what uses it.
    graphics: Option<(drawing::Graphics, Gpu)>,
}

impl Program {
    pub fn start(key: &str, kind: AppKind) -> Self {
        let identity = AppIdentity { name: format!("Program {key}"), executable: "C:\\program.exe".into(), app_key: key.into() };
        let options = ConnectOptions { identity, client: ClientKind::Application, start_runtime: false, timeout: Duration::from_secs(5) };
        let link = RuntimeLink::connect(&options).expect("a connection");
        let events = link.newest_event();
        let session = link.open_session(AppApi::OpenVr, kind, None).expect("a session");
        session.set_running(true);
        Self { session, events, graphics: None, chains: Vec::new() }
    }

    /// Give an overlay a picture of this size.  What is in it doesn't matter.
    pub fn picture(&mut self, overlay: &Overlay, width: u32, height: u32) {
        let (device, _) = self.graphics.get_or_insert_with(|| {
            let (gpu, device) = drawing::open(&self.session);
            (device, gpu)
        });
        let chain = self.session.open_swapchain(device, SwapchainRequest::new(width, height, 1, RGBA8_SRGB)).unwrap();
        let image = chain.swapchain.next_image(Duration::from_secs(1)).unwrap();
        let drawn = self.session.signal(device).unwrap();
        overlay.set_image(&chain.swapchain, image, 0, drawn).unwrap();
        self.chains.push(chain);
    }

    /// Events it got since the last time, of these kinds.
    pub fn events(&mut self, kinds: &[u32]) -> Vec<AppEvent> {
        let events = std::iter::from_fn(|| self.session.link().next_event(&mut self.events, self.session.id()));
        events.filter(|e| kinds.contains(&e.kind)).collect()
    }

    /// Wait for an event of a kind.
    pub fn wait_for(&mut self, what: &str, kind: u32) -> AppEvent {
        let mut found = None;
        wait_until(what, || {
            found = self.events(&[kind]).into_iter().next();
            found.is_some()
        });
        found.expect("it was found")
    }
}

/// Whether the runtime refused something.
pub fn is_refused<T>(result: Result<T, ClientError>) -> bool {
    matches!(result, Err(ClientError::Refused { .. }))
}
