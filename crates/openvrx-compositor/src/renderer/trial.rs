//! Shows a test picture on a headset's display without the rest of the runtime,
//! and says how that went: for whoever has a headset that nobody has tried on
//! Linux yet.  It goes through the same code as the compositor.
//!
//! Nothing it says names the user, or has a serial number in it.

use std::fmt::Write;
use std::sync::Arc;

use openvrx_config::OutputChoice;
use openvrx_core::display::{DisplayGeometry, DistortionGrid, EyeGeometry, Fov, HeadsetDisplay, HeadsetOutput, PixelRect};
use openvrx_core::time::shared_now_ns;
use openvrx_hardware::Connector;
use openvrx_ipc::shared::Placement;
use openvrx_vulkan::{Instance, InstanceRequest, Kind};

use super::backend;
use super::output::{self, Feedback, Moment, Output, Runners, Shown, Wanted};
use super::paint::shaders::Compiled;
use super::paint::targets::Image;
use super::paint::tools::{fill, Level};
use super::paint::{Canvas, Painter};
use super::rank;
use super::schedule::Schedule;
use super::wait::{Precedence, Sleeper};
use crate::gpu::{AdapterChoice, Gpu};

/// Where the test picture goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// To the headset at this connector, or to the only one there is.
    Headset(Option<String>),
    /// To a window on the desktop.
    Window,
    /// To this monitor of the desktop, which a window covers meanwhile.
    Monitor(String),
}

/// What to try.
#[derive(Debug, Clone, PartialEq)]
pub struct Trial {
    /// Where the picture goes.
    pub place: Place,
    /// Pixels of the panel, if not those of its first mode.
    pub size: Option<[u32; 2]>,
    /// The refresh rate to look for.
    pub hz: f32,
    /// How long to show the picture.
    pub seconds: f32,
    /// Draw with the processor.
    pub software: bool,
}

/// Size of the picture in a window, when nobody says anything else.
const USUAL: [u32; 2] = [2160, 1200];

struct Dummy {
    geometry: Arc<DisplayGeometry>,
}

impl HeadsetDisplay for Dummy {
    fn geometry(&self) -> Arc<DisplayGeometry> {
        Arc::clone(&self.geometry)
    }

    fn output(&self) -> HeadsetOutput {
        HeadsetOutput::Display
    }
}

/// A panel without lenses: each eye has a half.
fn geometry([width, height]: [u32; 2], hz: f32, connector: Option<&Connector>) -> DisplayGeometry {
    let half = (width / 2).max(1);
    let eye = |x: u32| EyeGeometry {
        viewport: PixelRect { x: x as i32, y: 0, width: half, height },
        fov: Fov::symmetric(50.0),
        eye_to_head: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        distortion: DistortionGrid::identity(),
        hidden_area: Vec::new(),
    };
    DisplayGeometry {
        window: PixelRect { x: 0, y: 0, width, height },
        on_desktop: false,
        real: true,
        recommended_size: [half, height],
        eyes: [eye(0), eye(half)],
        refresh_hz: hz,
        wanted_hz: None,
        vsync_to_photons_secs: 0.0,
        edid: connector.map(|it| it.edid),
        dsc: None,
        straight_cameras: false,
    }
}

/// The modes the kernel lists for a connector, the display's favourite first.
fn modes(connector: &Connector) -> Vec<String> {
    let file = format!("/sys/class/drm/{}-{}/modes", connector.card.name, connector.name);
    std::fs::read_to_string(file).unwrap_or_default().lines().map(str::to_owned).collect()
}

fn size_of(mode: &str) -> Option<[u32; 2]> {
    let (width, height) = mode.split_once('x')?;
    // Interlaced ones have a letter at the end.
    Some([width.parse().ok()?, height.parse().ok()?])
}

/// The graphics cards with their drivers, and what else is loaded into every
/// program that draws: layers of overlays and recorders have made drivers crash.
fn cards() -> Result<Vec<String>, openvrx_vulkan::Error> {
    let vulkan = Instance::new(&InstanceRequest { name: c"OpenVRX", extensions: &[], debug: false })?;
    let mut lines: Vec<String> = vulkan.cards()?.iter().map(line_of).collect();
    if !lines.iter().any(|line| line.starts_with(CARD)) {
        lines.insert(0, format!("{CARD}: none that Vulkan knows"));
    }
    // SAFETY: a plain call.
    let layers = unsafe { vulkan.entry().enumerate_instance_layer_properties() }.unwrap_or_default();
    let names = layers.iter().filter_map(|layer| layer.layer_name_as_c_str().ok());
    let mut names: Vec<String> = names.map(|name| name.to_string_lossy().into_owned()).collect();
    names.sort();
    names.dedup();
    lines.push(format!("Vulkan's layers: {}", if names.is_empty() { "none".to_owned() } else { names.join(", ") }));
    Ok(lines)
}

const CARD: &str = "Graphics card";

fn line_of(card: &openvrx_vulkan::Card) -> String {
    let what = if card.kind == Kind::Software { "Software renderer" } else { CARD };
    let displays = card.display_file.map_or("unknown".to_owned(), |file| format!("{}:{}", file.major, file.minor));
    format!("{what}: {}, driver {}, Vulkan {}, displays at {displays}", card.name, card.driver, card.version_text())
}

/// What this PC has, one line for each thing: the desktop, the graphics cards
/// and the connected displays.  Takes a moment.
pub fn surroundings() -> Vec<String> {
    let mut lines = vec![format!("OpenVRX {}", env!("CARGO_PKG_VERSION"))];
    if let Ok(version) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        lines.push(format!("Linux {}", version.trim()));
    }
    lines.extend(output::describe_session());
    lines.extend(cards().unwrap_or_else(|error| vec![format!("Graphics card: {error}")]));
    let connectors = output::connectors();
    if connectors.is_empty() {
        lines.push("Connected displays: none that Linux knows".into());
    }
    lines.extend(connectors.iter().map(|it| {
        let mut line = format!("Connected display: {} of {}", it.name, it.card.name);
        let number = it.card.node_number.map_or(String::new(), |node| format!(" ({}:{})", node.major, node.minor));
        // The name the display has for itself can be one its owner gave it.
        let _ = write!(line, "{number}, driver {}, {}", it.card.driver.as_deref().unwrap_or("unknown"), it.edid);
        line.push_str(if it.headset { ", a headset's" } else { ", a monitor" });
        line.push_str(if it.in_use { ", in use" } else { ", dark" });
        let modes = modes(it);
        if it.headset && !modes.is_empty() {
            let _ = write!(line, ", modes {}", modes.join(" "));
        }
        line
    }));
    lines
}

fn connector_for<'a>(connectors: &'a [Connector], name: Option<&str>) -> Result<&'a Connector, String> {
    let mut like_it = connectors.iter().filter(|it| match name {
        Some(name) => it.name.eq_ignore_ascii_case(name),
        None => it.headset,
    });
    match (like_it.next(), like_it.next(), name) {
        // A mistake here would take away what the user works on.
        (Some(one), None, _) if !one.headset => Err(format!("{} is a monitor, not a headset's display.", one.name)),
        (Some(one), None, _) => Ok(one),
        (Some(_), Some(_), None) => Err("There is more than one headset. Say which one with --connector.".into()),
        (Some(_), Some(_), Some(name)) => Err(format!("Two graphics cards have a connector {name}. Unplug the display at the other one.")),
        (None, _, Some(name)) => Err(format!("Nothing is connected at {name}.")),
        (None, _, None) => Err(
            "Linux finds no headset's display. Check its cable to the graphics card and its power supply. If it is connected and listed \
             above as a monitor, tell us what its line says."
                .into(),
        ),
    }
}

/// What the display has said.
#[derive(Debug, Default)]
struct Notes {
    last_ns: Option<u64>,
    /// Times between two refreshes that were told.
    between: Vec<u64>,
    shown: u32,
    busy: u32,
    late: u32,
    repeated: u32,
    mistimed: u32,
    behind: u32,
    longest_way_ns: u64,
    longest_call_ns: u64,
}

impl Notes {
    fn take(&mut self, feedback: &Feedback) {
        if let Some(now) = feedback.vsync_ns {
            if let Some(last) = self.last_ns.replace(now) {
                self.between.push(now.saturating_sub(last));
            }
        }
        self.late += u32::from(feedback.late);
        self.repeated += feedback.repeated.unwrap_or(0);
        self.mistimed += feedback.mistimed;
        self.behind = feedback.behind;
        self.longest_way_ns = self.longest_way_ns.max(feedback.way_ns.unwrap_or(0));
        self.longest_call_ns = self.longest_call_ns.max(feedback.call_ns.unwrap_or(0));
    }

    fn lines(mut self) -> Vec<String> {
        let ms = |ns: u64| ns as f64 / 1e6;
        let mut lines = vec![format!("Pictures shown: {}, left out: {}", self.shown, self.busy)];
        self.between.sort_unstable();
        let at = |part: f64| self.between.get(((self.between.len() as f64 - 1.0) * part) as usize).copied().unwrap_or(0);
        if self.between.is_empty() {
            lines.push("Refreshes: the display said nothing about them".into());
            return lines;
        }
        lines.push(format!(
            "Refreshes heard of: {}, time between them: {:.3} ms in the middle, {:.3} at least, {:.3} for 95 of 100, {:.3} at most",
            self.between.len() + 1,
            ms(at(0.5)),
            ms(at(0.0)),
            ms(at(0.95)),
            ms(at(1.0))
        ));
        lines.push(format!(
            "Late: {}, shown twice: {}, at another refresh than theirs: {}, all later by {} refreshes",
            self.late, self.repeated, self.mistimed, self.behind
        ));
        lines.push(format!(
            "The longest a picture took: {:.3} ms on the graphics card, {:.3} ms to hand it over",
            ms(self.longest_way_ns),
            ms(self.longest_call_ns)
        ));
        lines
    }
}

/// Lines, colours, and one square for the left eye and two for the right one.
fn card(size: [u32; 2], eye: usize) -> Vec<u8> {
    const COLORS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];
    let [width, height] = size.map(i64::from);
    let line = (height / 300).max(1);
    let cell = (height / 12).max(4);
    let square = cell * 2;
    let mut pixels = Vec::with_capacity((width * height * 4).max(0) as usize);
    for y in 0..height {
        for x in 0..width {
            let (across, down) = (x - width / 2, y - height / 2);
            let mark = |n: i64| (across - (n * 2 - eye as i64) * square).abs() < square / 2;
            let marked = (down + square * 2).abs() < square / 2 && (0..=eye as i64).any(mark);
            let color = if marked {
                [255, 255, 255]
            } else if (down - square * 2).abs() < square / 2 && across.abs() < square * 2 {
                COLORS[((across + square * 2) / square).clamp(0, 3) as usize]
            } else if across.rem_euclid(cell) < line || down.rem_euclid(cell) < line {
                [90, 90, 90]
            } else {
                [16, 16, 24]
            };
            pixels.extend([color[0], color[1], color[2], 255]);
        }
    }
    pixels
}

/// What the test picture is made of.
struct Scene {
    cards: [Image; 2],
    bar: Image,
}

fn image(gpu: &Gpu, size: [u32; 2], pixels: &[u8]) -> backend::Result<Image> {
    let image = Image::new(gpu, size)?;
    fill(gpu, &image.texture, Level { size, pixels })?;
    Ok(image)
}

impl Scene {
    fn new(gpu: &Gpu, size: [u32; 2]) -> backend::Result<Self> {
        let white: Vec<u8> = vec![255; 4 * 4 * 4];
        Ok(Self { cards: [image(gpu, size, &card(size, 0))?, image(gpu, size, &card(size, 1))?], bar: image(gpu, [4, 4], &white)? })
    }

    /// The bar goes on by the same step at every refresh, so that a picture that
    /// was left out or shown twice can be seen.
    fn draw(&self, painter: &Painter, canvas: &Canvas, refresh: u64) -> backend::Result<()> {
        const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
        for (eye, card) in self.cards.iter().enumerate() {
            let target = canvas.eye(eye);
            let [width, height] = target.size.map(|side| side as f32);
            painter.copy(card, WHOLE, &target.target, target.area())?;
            let x = (refresh % 120) as f32 / 120.0 * width;
            painter.copy(&self.bar, WHOLE, &target.target, [x, height * 0.45, width / 60.0, height * 0.1])?;
        }
        Ok(())
    }
}

/// Show the test picture, and say what happens.
pub fn show(trial: &Trial, say: &mut dyn FnMut(String)) -> Result<(), String> {
    let connectors = output::connectors();
    let connector = match &trial.place {
        Place::Headset(name) => Some(connector_for(&connectors, name.as_deref())?),
        Place::Window | Place::Monitor(_) => None,
    };
    let first = connector.and_then(|it| modes(it).iter().find_map(|mode| size_of(mode)));
    let size = match (trial.size.or(first), connector) {
        (Some(size), _) => size,
        (None, None) => USUAL,
        (None, Some(it)) => return Err(format!("Linux doesn't tell the size of the display at {}. Say it with --size.", it.name)),
    };
    let geometry = Arc::new(geometry(size, trial.hz, connector));
    geometry.validate()?;
    let wanted = Wanted {
        choice: match &trial.place {
            Place::Headset(_) => OutputChoice::Automatic,
            Place::Window => OutputChoice::Window,
            Place::Monitor(name) => OutputChoice::Monitor(name.clone()),
        },
        headset: connector.map_or("Test picture".to_owned(), |it| format!("headset at {}", it.name)),
        display: Arc::new(Dummy { geometry: Arc::clone(&geometry) }),
        output: HeadsetOutput::Display,
        geometry,
    };
    let choice = if trial.software { AdapterChoice::Software } else { AdapterChoice::Fastest };
    let open = |choice| rank::open(choice, false).map_err(|error| format!("The graphics card can't be used: {error}"));
    let mut gpu = open(choice)?;
    if let Some(card) = output::better_card(&gpu, &wanted) {
        gpu = open(AdapterChoice::Luid(card.luid))?;
    }
    let shown = match output::open(&gpu, &wanted, &mut Runners) {
        // The desktop knew better than the kernel which card it is.
        Err(refused) if refused.card.is_some() => {
            say(refused.problem);
            gpu = open(refused.card.map_or(choice, |card| AdapterChoice::Luid(card.luid)))?;
            output::open(&gpu, &wanted, &mut Runners)
        }
        opened => opened,
    };
    let mut output = shown.map_err(|refused| refused.problem)?.ok_or("There is nothing to show pictures on.")?;
    say(format!("Drawing with {}, {}", gpu.name, gpu.device.card().driver));
    say(format!("Showing the test picture on: {}", output.name()));
    if let Some(refresh_ns) = output.refresh_ns() {
        say(format!("Its mode: {} x {} at {:.3} Hz; other rates: {:?}", size[0], size[1], 1e9 / refresh_ns as f64, output.rates()));
    }
    let (notes, problem) = run(&gpu, &wanted, &mut *output, trial.seconds)?;
    notes.lines().into_iter().for_each(say);
    problem.map_or(Ok(()), Err)
}

/// Show pictures for so long.  A problem on the way comes with what was seen
/// before it.
fn run(gpu: &Gpu, wanted: &Wanted, output: &mut dyn Output, seconds: f32) -> Result<(Notes, Option<String>), String> {
    let failed = |error: backend::Error| format!("The test picture can't be drawn: {error}");
    let shaders = Compiled::get().map_err(|error| error.to_string())?;
    let painter = Painter::new(gpu, &shaders).map_err(failed)?;
    let canvas = Canvas::new(gpu, &wanted.geometry).map_err(failed)?;
    let scene = Scene::new(gpu, canvas.eye(0).size).map_err(failed)?;
    let _precedence = Precedence::take();
    let (sleeper, mut schedule, mut notes) = (Sleeper::new(), Schedule::new(shared_now_ns()), Notes::default());
    schedule.set_refresh(output.refresh_ns().unwrap_or(super::schedule::DEFAULT_REFRESH_NS));
    schedule.move_to(output.deepest());
    let end_ns = shared_now_ns() + (seconds.clamp(0.1, 3600.0) * 1e9) as u64;
    while shared_now_ns() < end_ns {
        let turn = schedule.next(shared_now_ns());
        sleeper.until(turn.start_ns);
        let moment = Moment {
            vsync: turn.vsync,
            lights_up_ns: turn.vsync.time_ns,
            head: Placement::default(),
            under_way: schedule.pictures_under_way(),
        };
        scene.draw(&painter, &canvas, turn.vsync.index).map_err(failed)?;
        let shown = output.draw(&painter, &canvas, &moment);
        gpu.context.flush().map_err(failed)?;
        match shown.and_then(|()| output.present(&moment)) {
            Ok(Shown::Yes) => notes.shown += 1,
            Ok(Shown::Busy) => notes.busy += 1,
            Err(refused) => return Ok((notes, Some(refused.problem))),
        }
        if let Some(feedback) = output.feedback(schedule.period_ns()) {
            notes.take(&feedback);
            if let Some(vsync_ns) = feedback.vsync_ns {
                schedule.observe(vsync_ns);
            }
        }
    }
    Ok((notes, None))
}

#[cfg(test)]
mod tests {
    use openvrx_core::display::EdidId;

    use super::*;

    fn connector(name: &str, headset: bool) -> Connector {
        Connector {
            name: name.into(),
            id: None,
            edid: EdidId { vendor: 1, product: 2 },
            serial: 1234,
            serial_text: Some("LHR-00000001".into()),
            model: Some("somebody's".into()),
            headset,
            in_use: false,
            card: openvrx_hardware::Card {
                name: "card0".into(),
                node: "/dev/dri/card0".into(),
                node_number: None,
                render_node: None,
                render_node_number: None,
                pci: None,
                driver: None,
            },
        }
    }

    #[test]
    fn a_monitor_is_never_taken_for_a_headset() {
        let all = [connector("DP-1", false), connector("DP-2", true), connector("DP-3", true)];
        let name = |all: &[Connector], name| connector_for(all, name).map(|it| it.name.clone());
        assert_eq!(name(&all[..2], None).as_deref(), Ok("DP-2"));
        assert_eq!(name(&all, Some("dp-3")).as_deref(), Ok("DP-3"));
        assert!(name(&all, None).is_err_and(|why| why.contains("--connector")));
        assert!(name(&all, Some("DP-1")).is_err_and(|why| why.contains("monitor")));
        assert!(name(&all[..1], None).is_err_and(|why| why.contains("cable")));
        assert!(name(&all, Some("DP-9")).is_err());
    }

    #[test]
    fn the_report_says_how_regular_the_refreshes_were() {
        let mut notes = Notes { shown: 5, ..Default::default() };
        for (n, late) in [(1, false), (2, false), (3, true), (5, false)] {
            let (vsync_ns, way_ns) = (Some(n * 10_000_000), Some(n * 1_000_000));
            notes.take(&Feedback { vsync_ns, late, repeated: Some(u32::from(n == 5)), way_ns, ..Default::default() });
        }
        let lines = notes.lines().join("\n");
        for part in ["shown: 5", "heard of: 4", "10.000 ms in the middle", "20.000 at most", "Late: 1, shown twice: 1", "5.000 ms on"] {
            assert!(lines.contains(part), "{part:?} isn't in {lines}");
        }
        assert!(Notes::default().lines().join("\n").contains("said nothing"));
    }

    #[test]
    fn modes_are_read_as_the_kernel_writes_them() {
        assert_eq!(size_of("2160x1200"), Some([2160, 1200]));
        assert_eq!(size_of("1920x1080i"), None, "half the lines at a time are of no use");
    }

    #[test]
    fn the_eyes_can_be_told_apart() {
        let size = [120, 120];
        let white = |eye| card(size, eye).chunks_exact(4).filter(|pixel| pixel[..3] == [255; 3]).count();
        assert!(white(1) > white(0) + 100, "{} and {}", white(0), white(1));
        assert_eq!(card(size, 0).len(), 120 * 120 * 4);
    }

    #[test]
    fn what_is_told_of_this_pc_names_nobody() {
        let lines = surroundings();
        println!("{}", lines.join("\n"));
        let user = std::env::var("HOME").unwrap_or_default();
        assert!(lines.len() >= 3 && (user.len() < 3 || !lines.iter().any(|line| line.contains(&user))), "{lines:?}");
    }
}
