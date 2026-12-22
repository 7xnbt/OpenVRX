//! Where everything is made that takes longer than the frame loop has time:
//! opening windows and displays, reading pictures and models, and setting up
//! the graphics device again after it was lost.
//!
//! It is a thread of its own that gets jobs and sends what it has made to the
//! loop.  Both the front and the loop give it jobs, so everything that
//! concerns the display happens in one order.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openvrx_assets::library::AssetLibrary;
use openvrx_assets::Rgba;
use openvrx_core::display::{DisplayGeometry, HeadsetOutput};

use super::command::{Command, Link, Opened, Panel, Part};
use super::machine::Machine;
use super::models::Models;
use super::output::{self, Refused, Runners, Wanted};
use super::paint::boundary::BoundaryMesh;
use super::paint::models::picture;
use super::paint::shaders::Compiled;
use super::paint::Canvas;
use super::picture::Sampled;
use super::plan::{Boundary, NewLine};
use super::reports::lock;
use super::settings::Settings;
use crate::api::{BoundaryShape, CompositorServices, Headset};
use crate::gpu::{AdapterChoice, Card, Gpu};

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
    jobs: Receiver<Job>,
    settings: Settings,
    current: Device,
    /// The device is lost, and there isn't another one yet.
    lost: bool,
    adapter: AdapterChoice,
    /// The graphics card the compositor moved to for the headset's display.
    /// Should that fail, it doesn't try again.
    moved_to: Option<u64>,
    headset: Option<Known>,
    /// The loop has images for the headset's display.
    drawable: bool,
    boundary: BoundaryShape,
    models: Models,
    /// Number of the output that is open, if one is.
    open: Option<u64>,
    outputs: u64,
    /// For drivers that show pictures themselves.
    runners: Runners,
    /// The problem that was logged last.
    said: Option<String>,
    retry: Option<Instant>,
    /// Panorama that is shown or couldn't be read.
    panorama: Option<PathBuf>,
}

fn same_output(a: &HeadsetOutput, b: &HeadsetOutput) -> bool {
    match (a, b) {
        (HeadsetOutput::Display, HeadsetOutput::Display) => true,
        (HeadsetOutput::DriverDirect(a), HeadsetOutput::DriverDirect(b)) => Arc::ptr_eq(a, b),
        (HeadsetOutput::Virtual(a), HeadsetOutput::Virtual(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// The panel is the same one, driven in the same way.
fn same_place(a: &DisplayGeometry, b: &DisplayGeometry) -> bool {
    let place = |g: &DisplayGeometry| (g.window, g.on_desktop, g.real, g.edid, g.refresh_hz.to_bits(), g.dsc);
    place(a) == place(b)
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
            jobs,
            settings,
            adapter: same_again(choice, &device.gpu),
            moved_to: None,
            current: device,
            lost: false,
            headset: None,
            drawable: false,
            boundary: BoundaryShape::default(),
            open: None,
            outputs: 0,
            runners: Runners::default(),
            said: None,
            retry: None,
            panorama: None,
        }
    }

    /// Work until there is nothing left to do.
    pub fn run(mut self) {
        self.make_panorama();
        loop {
            match self.jobs.recv_timeout(ROUND) {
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
                Err(RecvTimeoutError::Timeout) => {}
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
            if !self.lost {
                if let Some(models) = self.models.look(&self.current.gpu) {
                    self.deliver(Part::Models(models));
                }
            }
        }
    }

    fn deliver(&self, part: Part) {
        self.tools.link.send(Command::Made(self.current.generation, part));
    }

    fn configure(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings.clone());
        self.tools.link.send(Command::Configure(Box::new(settings)));
        // Whoever chooses an output again wants it to be tried again.
        if old.output != self.settings.output || (self.open.is_none() && self.headset.is_some()) {
            self.open_output();
        }
        self.make_panorama();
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
            self.drawable = false;
            self.open = None;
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
                && same_place(&old.geometry, &new.geometry)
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
                self.said = None;
                tracing::info!("the headset's picture goes to: {}", output.name());
                self.deliver(Part::Output(Opened { number: self.outputs, output }));
            }
            Ok(None) => self.deliver(Part::NoOutput(None)),
            Err(refused) => self.give_up(refused),
        }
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
                "the headset's display is connected to {} ({}), so the compositor draws there instead of on {}",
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
    fn give_up(&mut self, Refused { problem, retry }: Refused) {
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

    fn make_boundary(&self) {
        if self.lost {
            return;
        }
        let BoundaryShape { floor, corners, drawing } = &self.boundary;
        let gpu = &self.current.gpu;
        let made = |mesh: windows::core::Result<BoundaryMesh>| match mesh {
            Ok(mesh) => Some(Arc::new(mesh)),
            Err(e) => {
                tracing::error!("the edge of the play area can't be drawn: {e}");
                None
            }
        };
        let mesh = (corners.len() >= 3).then(|| made(BoundaryMesh::new(gpu, corners))).flatten();
        let drawing = drawing.as_ref().and_then(|line| {
            let mesh = made(BoundaryMesh::of_line(gpu, &line.points))?;
            Some(NewLine { floor: line.floor.unwrap_or(*floor), mesh, wrong: line.wrong })
        });
        let corners = if mesh.is_some() { corners.clone() } else { Vec::new() };
        let boundary = (mesh.is_some() || drawing.is_some()).then(|| Boundary { floor: *floor, corners, mesh, drawing });
        self.deliver(Part::Boundary(boundary));
    }

    /// Load the user's panorama if it is another one than before.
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
                self.make_panorama();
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

/// Put the compositor's work first on the graphics card, and say how that
/// went.
pub(super) fn report_precedence(gpu: &Gpu) {
    let crate::gpu::Precedence { process, device } = gpu.take_precedence();
    match (&process, &device) {
        (Ok(()), Ok(())) => tracing::info!("the graphics card runs the compositor's work before that of programs"),
        _ => tracing::warn!(
            process = process.err().unwrap_or_else(|| "high".into()),
            device = device.err().unwrap_or_else(|| "highest".into()),
            "the compositor's work may wait behind that of programs on the graphics card; the picture may stutter when a game keeps it busy"
        ),
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::display::StreamCompression;

    use super::*;
    use crate::renderer::paint::tests::bench::display;

    #[test]
    fn a_panel_that_wants_another_compression_is_opened_again() {
        let dsc = StreamCompression { version: 0x12, slices: 4, bits_per_pixel_x16: 128 };
        let (plain, compressed) = (display(), DisplayGeometry { dsc: Some(dsc), ..display() });
        let finer = DisplayGeometry { dsc: Some(StreamCompression { bits_per_pixel_x16: 160, ..dsc }), ..display() };
        assert!(same_place(&plain, &plain) && same_place(&compressed, &compressed.clone()));
        assert!(!same_place(&plain, &compressed) && !same_place(&compressed, &finer));
        // The images are made again for another size, but the panel stays.
        assert!(same_place(&plain, &DisplayGeometry { recommended_size: [64, 64], ..display() }));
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
