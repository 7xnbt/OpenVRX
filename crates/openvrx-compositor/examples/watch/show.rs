//! What happens while somebody watches, and the numbers afterwards.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use glam::{EulerRot, Quat, Vec3};
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_config::{OutputChoice, RuntimeConfig};
use openvrx_core::pose::Pose;
use openvrx_ipc::overlay::{OverlayAnchor, OverlayPurpose, OverlayState};
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::MIRROR_BOTH;
use openvrx_ipc::status::RefreshTiming;
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::testing::{HEADSET, LEFT};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

use crate::common::{connect, Panel, Patch, Program, Room, Setup, Stop};
use crate::scene;

/// What to show and how.
pub struct Options {
    seconds: f32,
    adapter: AdapterChoice,
    output: OutputChoice,
}

impl Options {
    /// From the command line.
    pub fn read() -> Result<Self, String> {
        let mut options = Self { seconds: 12.0, adapter: AdapterChoice::First, output: OutputChoice::Window };
        for argument in std::env::args().skip(1) {
            match argument.as_str() {
                "--software" => options.adapter = AdapterChoice::Software,
                "--no-window" => options.output = OutputChoice::Nothing,
                other => match other.parse() {
                    Ok(seconds) if (1.0..=3600.0).contains(&seconds) => options.seconds = seconds,
                    _ => return Err(format!("{other} is neither a number of seconds nor --software or --no-window")),
                },
            }
        }
        Ok(options)
    }
}

/// How far the user has walked towards the wall in front, in thousandths.
type Walked = AtomicU32;

/// A head that is never quite still.
fn head(seconds: f32, walked: f32) -> Pose {
    let at = |t: f32| {
        let turned = Quat::from_euler(EulerRot::YXZ, 0.35 * (t * 0.9).sin(), -0.08 + 0.06 * (t * 1.3).sin(), 0.03 * (t * 0.7).sin());
        let place = Vec3::new(0.05 * (t * 0.8).sin(), 1.65 + 0.01 * (t * 1.9).sin(), -walked);
        (place, turned)
    };
    const STEP: f32 = 1e-3;
    let ((position, orientation), (next, turned)) = (at(seconds), at(seconds + STEP));
    Pose {
        position,
        orientation,
        linear_velocity: (next - position) / STEP,
        angular_velocity: (turned * orientation.inverse()).to_scaled_axis() / STEP,
        ..Pose::identity_valid()
    }
}

/// Numbers of one part of the show.
struct Part {
    name: &'static str,
    timings: Vec<RefreshTiming>,
    /// Processor cores that were busy with everything in this program: the
    /// compositor, the session manager, and whoever draws.
    busy: f32,
}

/// Time the processor has spent on this program so far.
fn processor_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: plain call for this process that fills in the four times.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) }.expect("every process may ask that");
    let ticks = |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_nanos((ticks(&times[2]) + ticks(&times[3])) * 100)
}

/// Lowest, middle, 99th percentile and highest.
fn spread(mut values: Vec<f32>) -> String {
    values.sort_by(f32::total_cmp);
    let at = |share: f32| values.get((values.len().saturating_sub(1) as f32 * share) as usize).copied().unwrap_or(0.0);
    format!("{:6.2} {:6.2} {:6.2} {:6.2}", at(0.0), at(0.5), at(0.99), at(1.0))
}

impl Part {
    fn print(&self) {
        let timings = &self.timings;
        let (Some(first), Some(last)) = (timings.first(), timings.last()) else { return println!("{:<14} nothing was shown", self.name) };
        let missed: u32 = timings.iter().map(|t| t.missed).sum();
        let mistimed: u32 = timings.iter().map(|t| t.mistimed).sum();
        let fresh = timings.iter().filter(|t| t.fresh).count() * 100 / timings.len();
        let rate = (timings.len() - 1) as f64 * 1000.0 / (last.at_ms - first.at_ms).max(1e-3);
        println!("{:<14} {:4} pictures, {rate:5.1} per second, {missed} missed, {mistimed} at the wrong refresh, {fresh} % with a new frame", self.name, timings.len());
        let column = |name: &str, value: fn(&RefreshTiming) -> f32| println!("    {name:<22} {} ms", spread(timings.iter().map(value).collect()));
        column("processor", |t| t.compositor_cpu_ms);
        column("graphics card", |t| t.compositor_gpu_ms);
        column("age of the head pose", |t| t.pose_age_ms);
        println!("    {:<22} {:6.2} cores", "everything together", self.busy);
    }
}

fn room_anchor(at: Vec3, yaw: f32) -> OverlayAnchor {
    let (sin, cos) = yaw.sin_cos();
    OverlayAnchor::Room { transform: [[cos, 0.0, sin, at.x], [0.0, 1.0, 0.0, at.y], [-sin, 0.0, cos, at.z]], seated: false }
}

/// Something that looks like a window with text.
fn page(bar: [f32; 4]) -> Vec<Patch> {
    let mut patches = vec![([0, 0, 640, 48], bar)];
    for line in 0..7 {
        let width = [520, 560, 480, 540, 360, 550, 420][line as usize];
        patches.push(([40, 96 + line * 40, 40 + width, 110 + line * 40], [0.12, 0.2, 0.22, 1.0]));
    }
    patches
}

const PAPER: [f32; 4] = [0.9, 0.95, 0.95, 1.0];
const BLUE: [f32; 4] = [0.15, 0.4, 0.6, 1.0];
const SAND: [f32; 4] = [0.8, 0.55, 0.25, 1.0];

/// A program with forty small pictures on a wall around the user.  Three of
/// them have nearly as many as the session manager allows.
fn crowd(part: u32) -> (Program, Vec<Panel>) {
    let program = Program::start(&format!("watch.crowd.{part}"), AppKind::Overlay);
    let panels = (0..40)
        .map(|i| {
            let (column, row) = (i % 10 + part * 10, i / 10);
            let angle = (column as f32 - 14.5) * 0.07;
            let at = Vec3::new(2.0 * angle.sin(), 1.3 + row as f32 * 0.16, -2.0 * angle.cos());
            let state = OverlayState { visible: true, width_m: 0.12, anchor: room_anchor(at, -angle), ..Default::default() };
            let color = [PAPER, BLUE, SAND][(i + i / 10) as usize % 3];
            program.panel(&format!("watch.crowd.{part}.{i}"), OverlayPurpose::World, [64, 64], (color, &[]), &state)
        })
        .collect();
    (program, panels)
}

/// Show everything.
pub fn run(options: &Options) {
    let room_setup = RoomSetup { floor_height: Some(0.0), play_area_size: glam::Vec2::new(3.0, 2.6), ..RoomSetup::default() };
    let room = Room::with(Setup {
        config: RuntimeConfig { output: options.output.clone(), ..RuntimeConfig::default() },
        adapter: options.adapter,
        // A quarter of a Vive's panel, so that the window is small; the
        // images are as large as they would be for the whole one.
        panel: [540, 600],
        room: room_setup,
        display: |display| display.recommended_size = [1512, 1680],
        ..Setup::default()
    });
    let (stop, walked) = (AtomicBool::new(false), Walked::new(0));
    let (timings, parts) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let part_time = Duration::from_secs_f32(options.seconds / 7.0);
    let show = |name: &'static str| {
        // Cross-fades belong to the part they lead to.
        timings.lock().unwrap().clear();
        let (start, before) = (Instant::now(), processor_time());
        std::thread::sleep(part_time);
        let busy = (processor_time() - before).as_secs_f32() / start.elapsed().as_secs_f32();
        let part = Part { name, timings: std::mem::take(&mut timings.lock().unwrap()), busy };
        parts.lock().unwrap().push(part);
        room.look(MIRROR_BOTH, [1200, 667]).save(name);
    };

    std::thread::scope(|threads| {
        let over = Stop(&stop);
        threads.spawn(|| move_head(&room, &stop, &walked));
        threads.spawn(|| {
            let mut next = 0;
            while !stop.load(Ordering::Acquire) {
                let (new, number) = room.renderer.frame_timing(next);
                next = number;
                timings.lock().unwrap().extend(new);
                std::thread::sleep(Duration::from_millis(50));
            }
        });

        show("surroundings");
        let quit = AtomicBool::new(false);
        let issued = std::thread::scope(|threads| {
            let left = Stop(&quit);
            let game = threads.spawn(|| {
                let program = Program::scene("watch.scene");
                scene::run(&program, || !quit.load(Ordering::Acquire))
            });
            show("program");
            println!("{:?}", room.renderer.status());

            let helper = Program::start("watch.overlay", AppKind::Overlay);
            let state = OverlayState { visible: true, width_m: 0.8, anchor: room_anchor(Vec3::new(-0.75, 1.6, -1.3), 0.5), ..Default::default() };
            let flat = helper.panel("watch.flat", OverlayPurpose::World, [640, 400], (PAPER, &page(BLUE)), &state);
            let anchor = OverlayAnchor::Device { index: LEFT, transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.5, 0.866, 0.08], [0.0, -0.866, 0.5, 0.0]] };
            let state = OverlayState { visible: true, width_m: 0.25, anchor, ..Default::default() };
            let _hand = helper.panel("watch.hand", OverlayPurpose::World, [640, 400], (PAPER, &page(SAND)), &state);
            show("overlays");

            let dashboard = Program::on(connect("watch.dashboard", ClientKind::ControlPanel), AppKind::Overlay);
            let ahead = room_anchor(Vec3::new(0.0, 1.5, -1.2), 0.0);
            let state = OverlayState { visible: true, width_m: 1.6, curvature: 0.12, anchor: ahead, ..Default::default() };
            let panel = dashboard.panel("openvrx.dashboard", OverlayPurpose::Dashboard, [640, 400], (PAPER, &page(BLUE)), &state);
            room.test.manager.show_dashboard(true).expect("the dashboard opens");
            show("dashboard");
            room.test.manager.show_dashboard(false).expect("the dashboard closes");
            // The way to the boundary leads through both.
            drop((flat, panel));

            walked.store(950, Ordering::Release);
            show("boundary");
            walked.store(0, Ordering::Release);

            let crowds = [0, 1, 2].map(crowd);
            show("120-overlays");
            drop(crowds);
            drop(left);
            game.join().expect("the program ends well")
        });
        show("surroundings-again");
        drop(over);

        println!("{:<26} {:>6} {:>6} {:>6} {:>6}", "", "least", "middle", "99 %", "most");
        for part in parts.lock().unwrap().iter() {
            part.print();
        }
        match issued {
            Ok(issued) => {
                let between = issued.windows(2).map(|w| w[1].saturating_sub(w[0]) as f32 / 1e6);
                println!("{:<26} {} ms", "from ticket to ticket", spread(between.collect()));
            }
            Err(error) => println!("the program had to stop: {error}"),
        }
    });
}

/// Move the head until it is over.
fn move_head(room: &Room, stop: &AtomicBool, walked: &Walked) {
    let (start, mut at) = (Instant::now(), 0.0_f32);
    while !stop.load(Ordering::Acquire) {
        let wanted = walked.load(Ordering::Acquire) as f32 / 1000.0;
        at += (wanted - at) * 0.01;
        room.test.set_pose(HEADSET, head(start.elapsed().as_secs_f32(), at));
        std::thread::sleep(Duration::from_millis(2));
    }
}
