//! Where everything is made that takes longer than the frame loop has time:
//! opening windows and displays, reading pictures and models, and setting up
//! the graphics device again after it was lost.
//!
//! It is a thread of its own that gets jobs and sends what it has made to the
//! loop.  Both the front and the loop give it jobs, so everything that
//! concerns the display happens in one order.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openvrx_assets::library::AssetLibrary;
use openvrx_assets::Rgba;
use openvrx_config::OutputChoice;
use openvrx_core::display::{DisplayGeometry, HeadsetOutput};

use super::calm::Calm;
use super::command::{Command, Link, Opened, Panel, Part};
use super::edge::Edge;
use super::machine::Machine;
use super::models::Models;
use super::output::{self, Refused, Runners, Wanted};
use super::paint::models::picture;
use super::paint::shaders::Compiled;
use super::paint::Canvas;
use super::picture::Sampled;
use super::reports::lock;
use super::settings::Settings;
use crate::api::{BoundaryShape, CompositorServices, Headset};
use crate::gpu::{AdapterChoice, Card, Gpu, Rank};

/// How often to look for new devices and models.
const ROUND: Duration = Duration::from_millis(250);
/// Time between two attempts to open a display that isn't there, or to get
/// the graphics device back.
const RETRY: Duration = Duration::from_secs(2);
/// Widest panorama that is kept; more than any headset can show.
const PANORAMA_WIDTH: u32 = 8192;

/// The graphics device everybody uses at the moment.
#[derive(Clone)]
pub struct Device {
    /// The device.
    pub gpu: Gpu,
    /// Its number.
    pub generation: u64,
}

/// Something to make.
pub enum Job {
    /// The settings changed.
    Configure(Box<Settings>),
    /// A headset was connected or changed, or it is gone.
    Headset(Option<Headset>),
    /// The play area changed.
    Boundary(BoundaryShape),
    /// The output with this number doesn't work any more.
    OutputGone(u64, Refused),
    /// The graphics device with this number is lost.
    DeviceLost(u64),
    /// Go home.
    Stop,
}

/// The jobs that wait, in their order.
struct Jobs {
    new: Receiver<Job>,
    waiting: VecDeque<Job>,
}

impl Jobs {
    /// The next one, if there is one within `patience`.
    ///
    /// Somebody who draws a boundary changes it faster than it can be made at
    /// times.  Only the newest shape counts then, or the line would lag
    /// behind the hand.
    fn next(&mut self, patience: Duration) -> Result<Job, RecvTimeoutError> {
        if self.waiting.is_empty() {
            self.waiting.push_back(self.new.recv_timeout(patience)?);
        }
        self.waiting.extend(self.new.try_iter());
        let newest = self.waiting.iter().rposition(|job| matches!(job, Job::Boundary(_)));
        let mut index = 0;
        self.waiting.retain(|job| {
            index += 1;
            !matches!(job, Job::Boundary(_)) || Some(index - 1) == newest
        });
        self.waiting.pop_front().ok_or(RecvTimeoutError::Timeout)
    }
}

/// What the workshop is made with.
pub struct Tools {
    /// For the registry.
    pub services: CompositorServices,
    /// To the frame loop.
    pub link: Link,
    /// The device, for whoever makes textures.
    pub device: Arc<Mutex<Option<Device>>>,
    /// Where models come from.
    pub assets: Option<Arc<AssetLibrary>>,
    /// The shaders.
    pub shaders: Arc<Compiled>,
    /// Use the debug layer.
    pub debug: bool,
}

/// The headset as it was last.
struct Known {
    headset: Headset,
    geometry: Arc<DisplayGeometry>,
    output: HeadsetOutput,
}

/// The workshop.
pub struct Workshop {
    tools: Tools,
    jobs: Jobs,
    settings: Settings,
    current: Device,
    /// The device is lost, and there isn't another one yet.
    lost: bool,
    adapter: AdapterChoice,
    /// The graphics card the compositor moved to for the headset's display.
    /// Should that fail, it doesn't try again.
    moved_to: Option<u64>,
    /// Cards it went to because a driver's textures are there, so that a driver
    /// that keeps changing its mind doesn't send it back and forth for ever.
    followed: Vec<u64>,
    headset: Option<Known>,
    /// The loop has images for the headset's display.
    drawable: bool,
    boundary: BoundaryShape,
    /// Its mesh, for as long as it fits.
    edge: Edge,
    models: Models,
    /// Number of the output that is open, if one is.
    open: Option<u64>,
    /// How often its display refreshes, if it is the output that knows.
    open_hz: Option<f32>,
    outputs: u64,
    /// For drivers that show pictures themselves.
    runners: Runners,
    /// The problem that was logged last.
    said: Option<String>,
    retry: Option<Instant>,
    /// Panorama that is shown or couldn't be read.
    panorama: Option<PathBuf>,
    /// Whether what moves by itself may move.
    calm: Calm,
}

fn same_output(a: &HeadsetOutput, b: &HeadsetOutput) -> bool {
    match (a, b) {
        (HeadsetOutput::Display, HeadsetOutput::Display) => true,
        (HeadsetOutput::DriverDirect(a), HeadsetOutput::DriverDirect(b)) => Arc::ptr_eq(a, b),
        (HeadsetOutput::Virtual(a), HeadsetOutput::Virtual(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// Whether OpenVRX opens the headset's panel itself, and so decides how often
/// it refreshes.  A driver that shows the pictures, a window and a monitor of
/// the user's have a rate of their own.
fn opens_the_panel(choice: &OutputChoice, output: &HeadsetOutput, geometry: &DisplayGeometry) -> bool {
    *choice == OutputChoice::Automatic && matches!(output, HeadsetOutput::Display) && geometry.real
}

/// The panel is the same one, driven in the same way.  `own_panel`: OpenVRX
/// opens it itself ([`opens_the_panel`]).  `runs_at`: how often it refreshes
/// now, if that is known.
fn same_place(a: &DisplayGeometry, b: &DisplayGeometry, own_panel: bool, runs_at: Option<f32>) -> bool {
    let place = |g: &DisplayGeometry| (g.window, g.on_desktop, g.real, g.edid, g.dsc);
    // The rate the panel turned out to have comes back from the headset's
    // driver, which is no reason to open it again.
    let same_rate = !own_panel || a.mode_hz() == b.mode_hz() || runs_at.is_some_and(|hz| (hz - b.mode_hz()).abs() < 0.5);
    place(a) == place(b) && same_rate
}

/// The adapter to use again, should the device on `gpu` get lost: the
/// textures of programs have to be on the one the headset is connected to.
fn same_again(choice: AdapterChoice, gpu: &Gpu) -> AdapterChoice {
    match choice {
        AdapterChoice::Software => AdapterChoice::Software,
        _ => AdapterChoice::Luid(gpu.luid),
    }
}

impl Workshop {
    /// A workshop for a device that works already, and what it was chosen by.
    pub fn new(tools: Tools, jobs: Receiver<Job>, settings: Settings, device: Device, choice: AdapterChoice) -> Self {
        Self {
            models: Models::new(tools.assets.clone(), Arc::clone(&tools.services.registry)),
            tools,
            jobs: Jobs { new: jobs, waiting: VecDeque::new() },
            settings,
            adapter: same_again(choice, &device.gpu),
            moved_to: None,
            followed: Vec::new(),
            current: device,
            lost: false,
            headset: None,
            drawable: false,
            boundary: BoundaryShape::default(),
            edge: Edge::default(),
            open: None,
            open_hz: None,
            outputs: 0,
            runners: Runners::default(),
            said: None,
            retry: None,
            panorama: None,
            calm: Calm::new(),
        }
    }

    /// Work until there is nothing left to do.
    pub fn run(mut self) {
        loop {
            match self.jobs.next(ROUND) {
                Ok(Job::Configure(settings)) => self.configure(*settings),
                Ok(Job::Headset(headset)) => self.set_headset(headset),
                Ok(Job::Boundary(boundary)) => {
                    self.boundary = boundary;
                    self.make_boundary();
                }
                Ok(Job::OutputGone(number, refused)) => {
                    if self.open == Some(number) {
                        self.give_up(refused);
                    }
                }
                Ok(Job::DeviceLost(generation)) => {
                    if generation == self.current.generation {
                        tracing::error!("the graphics device was lost; everything on it has to be made again");
                        *lock(&self.tools.device) = None;
                        self.lost = true;
                        self.retry = Some(Instant::now());
                    }
                }
                Ok(Job::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                // A large picture takes a while to load.  The headset, and
                // the settings that say which picture it is, go first.
                Err(RecvTimeoutError::Timeout) => self.make_panorama(),
            }
            if self.retry.is_some_and(|at| at <= Instant::now()) {
                self.retry = None;
                if self.lost {
                    self.replace_device();
                } else if self.open.is_none() {
                    self.open_output();
                }
            }
            self.follow_driver();
            if self.settings.walls.speed > 0.0 && self.calm.look() {
                self.pass_on_settings();
            }
            if !self.lost {
                if let Some(models) = self.models.look(&self.current.gpu) {
                    self.deliver(Part::Models(models));
                }
            }
        }
    }

    fn deliver(&self, part: Part) {
        if matches!(part, Part::NoOutput(_)) {
            lower_rank();
        }
        self.tools.link.send(Command::Made(self.current.generation, part));
    }

    fn configure(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        if self.settings.walls.speed > 0.0 {
            self.calm.look();
        }
        self.pass_on_settings();
        // Whoever chooses an output again wants it to be tried again.
        if old.output != self.settings.output || (self.open.is_none() && self.headset.is_some()) {
            self.open_output();
        }
    }

    /// Give the frame loop the settings, without motion if the user wants
    /// less of it.
    fn pass_on_settings(&self) {
        let mut settings = self.settings.clone();
        if self.calm.wanted() {
            settings.walls.speed = 0.0;
        }
        self.tools.link.send(Command::Configure(Box::new(settings)));
    }

    /// A driver that has lost its textures wants to be given pictures through
    /// another object from then on.  Nobody reports that.
    fn follow_driver(&mut self) {
        let Some(known) = &self.headset else { return };
        if !same_output(&known.output, &known.headset.display.output()) {
            self.set_headset(Some(known.headset.clone()));
        }
    }

    fn set_headset(&mut self, headset: Option<Headset>) {
        let Some(headset) = headset else {
            self.headset = None;
            self.followed.clear();
            self.drawable = false;
            self.open = None;
            lower_rank();
            self.tools.link.send(Command::Panel(None));
            return;
        };
        let known = Known { geometry: headset.display.geometry(), output: headset.display.output(), headset };
        let old = self.headset.replace(known);
        let Some(known) = &self.headset else { return };
        self.tools.link.send(Command::Panel(Some(Panel { geometry: Arc::clone(&known.geometry) })));
        self.drawable &= old.as_ref().is_some_and(|o| o.geometry == known.geometry);
        let same = old.as_ref().zip(self.headset.as_ref()).is_some_and(|(old, new)| {
            // Only a driver that takes the images of the eyes sees how large
            // they are.
            let fits = !matches!(new.output, HeadsetOutput::DriverDirect(_)) || old.geometry.recommended_size == new.geometry.recommended_size;
            fits && old.headset.name == new.headset.name
                && same_output(&old.output, &new.output)
                && same_place(&old.geometry, &new.geometry, opens_the_panel(&self.settings.output, &new.output, &new.geometry), self.open_hz)
        });
        if !same || self.open.is_none() {
            self.open_output();
        } else if let Err(refused) = self.make_canvas() {
            self.give_up(refused);
        }
    }

    /// Make the images that go with the headset's display, unless the loop
    /// has them already.
    fn make_canvas(&mut self) -> Result<(), Refused> {
        let Some(known) = self.headset.as_ref().filter(|_| !self.lost && !self.drawable) else { return Ok(()) };
        let canvas = Canvas::new(&self.current.gpu, &known.geometry).map_err(|e| {
            let [width, height] = known.geometry.recommended_size;
            Refused::for_now(format!(
                "The graphics card has no room for images of {width}x{height} pixels for each eye ({e}). \
                 Choose a lower resolution in the settings, or close other programs."
            ))
        })?;
        self.drawable = true;
        self.deliver(Part::Canvas(Box::new(canvas)));
        Ok(())
    }

    /// Open the output that fits the headset and the settings.
    fn open_output(&mut self) {
        self.retry = None;
        let Some(known) = self.headset.as_ref().filter(|_| !self.lost) else {
            self.open = None;
            return;
        };
        if self.open.take().is_some() {
            // The old one goes first: a driver gets its textures back, and no
            // window is in the way.
            self.deliver(Part::NoOutput(None));
        }
        let wanted = Wanted {
            choice: self.settings.output.clone(),
            headset: known.headset.name.clone(),
            display: Arc::clone(&known.headset.display),
            output: known.output.clone(),
            geometry: Arc::clone(&known.geometry),
        };
        let better = output::better_card(&self.current.gpu, &wanted).filter(|card| self.moved_to != Some(card.luid));
        if let Some(card) = better.filter(|card| self.adapter != AdapterChoice::Software || self.works(card)) {
            self.move_to(card);
            return;
        }
        // Without images there is nothing to show anywhere.
        match self.make_canvas().and_then(|()| output::open(&self.current.gpu, &wanted, &mut self.runners)) {
            Ok(Some(output)) => {
                self.outputs += 1;
                self.open = Some(self.outputs);
                self.open_hz = output.refresh_ns().map(|ns| (1e9 / ns as f64) as f32);
                if let Some(hz) = self.open_hz.filter(|_| opens_the_panel(&wanted.choice, &wanted.output, &wanted.geometry)) {
                    wanted.display.runs_at(hz, &output.rates());
                }
                self.said = None;
                tracing::info!("the headset's picture goes to: {}", output.name());
                report_rank(output.rank());
                self.deliver(Part::Output(Opened { number: self.outputs, output }));
            }
            Ok(None) => self.deliver(Part::NoOutput(None)),
            Err(refused) => match refused.card.clone().filter(|card| self.may_follow(card)) {
                Some(card) => {
                    self.followed.push(card.luid);
                    self.move_to(card);
                }
                None => self.give_up(refused),
            },
        }
    }

    /// The compositor can go to the card of a driver's textures.
    fn may_follow(&self, card: &Card) -> bool {
        !self.followed.contains(&card.luid) && (self.adapter != AdapterChoice::Software || self.works(card))
    }

    /// The compositor can draw on this card.  The processor draws only because
    /// no card worked, and mustn't be given up for one that still doesn't.
    fn works(&self, card: &Card) -> bool {
        Gpu::new(AdapterChoice::Luid(card.luid), self.tools.debug)
            .and_then(|gpu| Machine::new(&gpu, self.current.generation + 1, &self.tools.shaders))
            .inspect_err(|e| tracing::debug!("{} can't be used yet: {e}", card.name))
            .is_ok()
    }

    /// Draw on another graphics card from now on.  Everything on the current
    /// one goes, as when the device is lost, and programs that run have to
    /// start over; the frame loop drops what it has and asks for a new device.
    fn move_to(&mut self, card: Card) {
        if self.adapter == AdapterChoice::Software {
            tracing::info!("{} ({}) can be used now, so the compositor draws there instead of on the processor", card.name, card.vendor.name());
        } else {
            tracing::info!(
                "the pictures for the headset have to be on {} ({}), so the compositor draws there instead of on {}",
                card.name,
                card.vendor.name(),
                self.current.gpu.name
            );
        }
        self.moved_to = Some(card.luid);
        self.adapter = AdapterChoice::Luid(card.luid);
        *lock(&self.tools.device) = None;
        self.lost = true;
        self.tools.link.send(Command::LoseDevice);
    }

    /// The picture goes nowhere for now.
    fn give_up(&mut self, Refused { problem, retry, .. }: Refused) {
        self.open = None;
        self.retry = retry.then(|| Instant::now() + RETRY);
        self.warn(&problem);
        self.deliver(Part::NoOutput(Some(problem)));
    }

    /// Log a problem, but not at every attempt again.
    fn warn(&mut self, problem: &str) {
        if self.said.as_deref() != Some(problem) {
            tracing::warn!("{problem}");
            self.said = Some(problem.to_owned());
        }
    }

    fn make_boundary(&mut self) {
        if self.lost {
            return;
        }
        let boundary = self.edge.boundary(&self.current, &self.boundary);
        self.deliver(Part::Boundary(boundary));
    }

    /// Load the panorama if the settings name another one than before.
    fn make_panorama(&mut self) {
        if self.lost || self.panorama == self.settings.panorama {
            return;
        }
        self.panorama = self.settings.panorama.clone();
        let image = self.panorama.as_deref().and_then(|path| match load_panorama(&self.current.gpu, path) {
            Ok(image) => Some(image),
            Err(why) => {
                tracing::warn!("the picture for the surroundings can't be shown: {why}");
                None
            }
        });
        self.deliver(Part::Panorama(image));
    }

    /// Try to get a graphics device again, and make everything on it.
    fn replace_device(&mut self) {
        let generation = self.current.generation + 1;
        let made = Gpu::new(self.adapter, self.tools.debug)
            .or_else(|e| match self.adapter {
                AdapterChoice::Software => Err(e),
                // The adapter itself is gone, or has another number after its
                // driver was replaced.
                _ => Gpu::new(AdapterChoice::Fastest, self.tools.debug),
            })
            .and_then(|gpu| Ok((Machine::new(&gpu, generation, &self.tools.shaders)?, gpu)));
        match made {
            Ok((machine, gpu)) => {
                tracing::info!("the graphics device works again: {}", gpu.name);
                report_precedence(&gpu);
                self.said = None;
                self.lost = false;
                self.drawable = false;
                self.current = Device { gpu, generation };
                self.adapter = same_again(self.adapter, &self.current.gpu);
                self.deliver(Part::Machine(Box::new(machine)));
                // Textures of programs go to the new device only after the
                // loop knows about it.
                *lock(&self.tools.device) = Some(self.current.clone());
                self.models.forget();
                self.panorama = None;
                self.open_output();
                self.make_boundary();
            }
            Err(e) => {
                self.warn(&format!("there is no working graphics device yet: {e}"));
                self.retry = Some(Instant::now() + RETRY);
            }
        }
    }
}

fn load_panorama(gpu: &Gpu, path: &Path) -> Result<Sampled, String> {
    let image = Rgba::load(path).map_err(|e| e.to_string())?.limited(PANORAMA_WIDTH);
    picture(gpu, &image).map_err(|e| format!("the graphics card doesn't take it: {e}"))
}

/// Put the compositor's work first on the graphics card, and say so if that
/// doesn't work.
pub(super) fn report_precedence(gpu: &Gpu) {
    if let Err(error) = gpu.go_first() {
        tracing::warn!("the compositor's device can't go before others on the graphics card: {error}");
    }
    report_rank(Rank::High);
}

/// There is no panel any more that needs the highest rank.  Comes before a
/// driver is asked for anything, which may set up a video encoder.
fn lower_rank() {
    if let Err(refused) = Rank::High.take() {
        // Said already when the device was made.
        tracing::debug!("no rank on the graphics card: {refused}");
    }
}

/// Take a rank on the graphics card, and say which one it became.
fn report_rank(wanted: Rank) {
    match wanted.take() {
        Ok(rank) => tracing::info!(?rank, "the graphics card runs the compositor's work before that of programs"),
        Err(refused) => tracing::warn!(
            "the compositor's work may wait behind that of programs on the graphics card ({refused}); the picture may stutter when a game keeps \
             it busy"
        ),
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::display::StreamCompression;

    use super::*;
    use crate::renderer::paint::tests::bench::display;

    #[test]
    fn only_the_newest_shape_of_the_boundary_is_made() {
        let (give, new) = std::sync::mpsc::channel();
        let mut jobs = Jobs { new, waiting: VecDeque::new() };
        let shape = |floor: f32| Job::Boundary(BoundaryShape { floor, ..BoundaryShape::default() });
        let mut next = |sent: Vec<Job>| {
            sent.into_iter().for_each(|job| give.send(job).expect("somebody listens"));
            match jobs.next(Duration::ZERO) {
                Ok(Job::Boundary(shape)) => format!("shape {}", shape.floor),
                Ok(Job::DeviceLost(number)) => format!("lost {number}"),
                Ok(Job::Stop) => "stop".into(),
                Ok(_) => "another".into(),
                Err(e) => e.to_string(),
            }
        };
        assert_eq!(next(vec![shape(1.0), shape(2.0), Job::DeviceLost(1), shape(3.0), Job::DeviceLost(2)]), "lost 1");
        // One that came meanwhile is newer still; nothing else is left out.
        assert_eq!(next(vec![shape(4.0), Job::Stop]), "lost 2");
        assert_eq!(next(vec![]), "shape 4");
        assert_eq!(next(vec![]), "stop");
        assert_eq!(next(vec![]), RecvTimeoutError::Timeout.to_string());
        assert_eq!(next(vec![shape(5.0)]), "shape 5");
    }

    #[test]
    fn a_panel_that_wants_another_compression_is_opened_again() {
        let dsc = StreamCompression { version: 0x12, slices: 4, bits_per_pixel_x16: 128 };
        let (plain, compressed) = (display(), DisplayGeometry { dsc: Some(dsc), ..display() });
        let finer = DisplayGeometry { dsc: Some(StreamCompression { bits_per_pixel_x16: 160, ..dsc }), ..display() };
        let same_place = |a: &DisplayGeometry, b: &DisplayGeometry| super::same_place(a, b, true, None);
        assert!(same_place(&plain, &plain) && same_place(&compressed, &compressed.clone()));
        assert!(!same_place(&plain, &compressed) && !same_place(&compressed, &finer));
        // The images are made again for another size, but the panel stays.
        assert!(same_place(&plain, &DisplayGeometry { recommended_size: [64, 64], ..display() }));
    }

    #[test]
    fn a_panel_is_opened_again_for_another_rate_but_not_for_its_own() {
        let at = |refresh_hz, wanted_hz| DisplayGeometry { refresh_hz, wanted_hz, ..display() };
        let same_place = |a: &DisplayGeometry, b: &DisplayGeometry, runs_at| super::same_place(a, b, true, runs_at);
        // The user chooses another rate, and the panel has it.
        assert!(!same_place(&at(90.0, None), &at(90.0, Some(144.0)), Some(90.0)));
        // Then its driver is told what the panel does.
        assert!(same_place(&at(90.0, Some(144.0)), &at(144.0, Some(144.0)), Some(144.0)));
        // The driver was wrong about a rate nobody had chosen.
        assert!(same_place(&at(90.0, None), &at(89.53, None), Some(89.53)));
        assert!(!same_place(&at(90.0, None), &at(120.0, None), Some(90.0)));
    }

    #[test]
    fn the_rate_counts_only_where_openvrx_opens_the_panel() {
        let real = DisplayGeometry { real: true, ..display() };
        let faster = DisplayGeometry { wanted_hz: Some(real.refresh_hz * 2.0), ..real.clone() };
        assert!(!super::same_place(&real, &faster, true, None) && super::same_place(&real, &faster, false, None));
        assert!(opens_the_panel(&OutputChoice::Automatic, &HeadsetOutput::Display, &real));
        assert!(!opens_the_panel(&OutputChoice::Window, &HeadsetOutput::Display, &real));
        assert!(!opens_the_panel(&OutputChoice::Automatic, &HeadsetOutput::Display, &DisplayGeometry { real: false, ..real }));
    }

    #[test]
    fn the_processor_draws_again_only_when_it_was_chosen() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        assert_eq!(same_again(AdapterChoice::Software, &gpu), AdapterChoice::Software);
        for choice in [AdapterChoice::First, AdapterChoice::Fastest, AdapterChoice::Luid(gpu.luid)] {
            assert_eq!(same_again(choice, &gpu), AdapterChoice::Luid(gpu.luid));
        }
    }
}
