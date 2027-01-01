//! The frame loop: at every refresh of the display, the newest picture.
//!
//! ```text
//!        sleep            take over   head pose   draw   hand over   tickets
//!  ├────────────────────────┼───────────┼──────────┼─────────┼──────────┤
//!  last refresh             start                                  next refresh
//! ```
//!
//! It starts as late as it can afford, because the head pose it reads is then
//! as new as it can be.  Nothing it does waits for anybody: not for programs,
//! whose frames are simply not there yet, not for locks, files or the graphics
//! card, and what has to be said is said by another thread.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openvrx_core::time::{shared_now_ns, SystemClock};
use openvrx_ipc::shared::{DisplayClock, MirrorBlock, RUNTIME_DASHBOARD_OPEN, RUNTIME_PRESENTING};
use openvrx_ipc::status::{CompositorStatus, RefreshTiming};

use super::camera::CameraLayer;
use super::command::{Command, Panel, Part};
use super::machine::{Machine, Trouble};
use super::mirror::Courier;
use super::output::{Moment, Shown};
use super::picture::Picture;
use super::plan::Head;
use super::reports::{try_lock, Journal, Note, Reports};
use super::schedule::{Schedule, Turn, DEFAULT_REFRESH_NS};
use super::sessions::{Timing, Took};
use super::settings::Settings;
use super::summary::{Start, Summary};
use super::wait::{Precedence, Signal, Sleeper};
use super::workshop::Job;
use super::world::World;
use crate::api::{CompositorEvent, CompositorServices};
use crate::timing::Vsync;

/// Time from a refresh until its picture lights up, without a display.
const DEFAULT_PHOTONS_NS: u64 = 11_000_000;
/// Longest way to a display in refreshes; more is a misunderstanding.
const MOST_BEHIND: u32 = 3;
/// How often to look while a program or the graphics card is still at work.
const SLICE_NS: u64 = 500_000;
/// How often to look whether the graphics device is still there while there
/// is nothing to do.
const IDLE: Duration = Duration::from_millis(500);
/// Pictures the graphics card may have in front of it.  If it is so busy that
/// it doesn't get to them, every further one would be shown even later, and
/// programs would wait longer and longer for their images.
const MOST_PENDING: u64 = 3;
/// Commands carried out at one refresh; the rest waits for the next.
const MOST_COMMANDS: usize = 4096;

/// What the loop is made with.
pub struct Wiring {
    /// What it works with.
    pub services: CompositorServices,
    /// What it has to do.
    pub commands: Receiver<Command>,
    /// Set whenever there is a new command.
    pub wake: Arc<Signal>,
    /// The workshop.
    pub jobs: Sender<Job>,
    /// What has to be said.
    pub notes: Sender<Note>,
    /// What anybody may read.
    pub reports: Arc<Mutex<Reports>>,
    /// Supplies the VR View.
    pub courier: Option<Courier>,
}

/// The loop.
pub struct FrameLoop {
    wiring: Wiring,
    world: World,
    machine: Option<Box<Machine>>,
    panel: Option<Panel>,
    schedule: Schedule,
    sleeper: Sleeper,
    /// For the log every half minute.
    summary: Summary,
    journal: Journal,
    picture: Picture,
    clock: SystemClock,
    /// Why the picture goes nowhere.
    problem: Option<String>,
    /// The last picture reached the output.
    reached: bool,
    /// Refreshes by which pictures appear later than the one they are for.
    behind: u32,
    told: CompositorStatus,
    /// The runtime block says that there is a display.
    published: bool,
    /// Refreshes that showed the same picture again since the last report, as
    /// the display says, if it does, and as far as this loop can tell: those it
    /// had no new picture for.
    repeated: Option<u32>,
    without: u32,
    /// Pictures the display showed at another refresh than theirs since the last
    /// report.
    mistimed: u32,
    /// A program's new frame was in a picture that the display had no room for.
    unseen: bool,
    /// Errors that were logged already.
    complained: Vec<String>,
    lose_device: bool,
    stopping: bool,
}

/// What became of a refresh.
struct Outcome {
    head: Option<Head>,
    work: Option<u64>,
    handed_ns: u64,
    /// The display or the graphics card had no room for a picture.
    left_out: bool,
}

impl FrameLoop {
    /// A loop that has a device already.
    pub fn new(wiring: Wiring, machine: Box<Machine>, settings: Settings) -> Self {
        let now_ns = shared_now_ns();
        Self {
            world: World::new(settings, CameraLayer::new(Arc::clone(wiring.services.registry.camera())), wiring.notes.clone()),
            wiring,
            machine: Some(machine),
            panel: None,
            schedule: Schedule::new(now_ns),
            sleeper: Sleeper::new(),
            summary: Summary::default(),
            journal: Journal::default(),
            picture: Picture::default(),
            clock: SystemClock::new(),
            problem: None,
            reached: false,
            behind: 0,
            told: CompositorStatus::default(),
            published: false,
            repeated: None,
            without: 0,
            mistimed: 0,
            unseen: false,
            complained: Vec::new(),
            lose_device: false,
            stopping: false,
        }
    }

    /// Work until the compositor is shut down.
    pub fn run(mut self) {
        let _precedence = Precedence::take();
        self.report();
        while !self.stopping {
            if self.panel.is_none() && self.world.is_empty() {
                self.rest();
                continue;
            }
            let asked_ns = shared_now_ns();
            let turn = self.schedule.next(asked_ns);
            self.sleep_until(turn.start_ns);
            self.refresh(&turn, turn.start_ns.max(asked_ns));
        }
        self.publish_clock(None);
    }

    fn note(&self, note: Note) {
        // The receiver outlives this loop.
        let _ = self.wiring.notes.send(note);
    }

    fn viewer(&self) -> Option<Arc<openvrx_ipc::shared::SharedBlock<MirrorBlock>>> {
        self.wiring.services.mirror.clone()
    }

    /// Nobody takes part and there is no display: wait for something to do.
    fn rest(&mut self) {
        self.publish_clock(None);
        self.journal.give_up();
        self.report();
        self.wiring.wake.wait(Some(IDLE));
        let now_ns = shared_now_ns();
        self.carry_out(now_ns);
        self.check_device();
        self.schedule.resume(now_ns);
    }

    /// Wait for the start of the next refresh, and meanwhile see how far
    /// everybody is.
    fn sleep_until(&mut self, time_ns: u64) {
        loop {
            let now_ns = shared_now_ns();
            if now_ns >= time_ns {
                return;
            }
            let mut busy = self.world.watch(now_ns);
            if let Some(machine) = &mut self.machine {
                busy |= machine.collect(self.wiring.courier.as_ref());
                let done = machine.progress.done();
                busy |= done < machine.progress.submitted();
                self.world.let_go(done);
            }
            self.measure();
            self.sleeper.until(if busy { time_ns.min(now_ns + SLICE_NS) } else { time_ns });
        }
    }

    /// Read how long the graphics card needed for the last pictures.
    fn measure(&mut self) {
        let Some(machine) = &mut self.machine else { return };
        while let Some((work, took)) = machine.progress.measured() {
            if let Some(took) = took {
                self.schedule.budget().gpu_took(took.as_nanos() as u64);
            }
            self.journal.measured(work, took);
        }
    }

    fn refresh(&mut self, turn: &Turn, planned_ns: u64) {
        let now_ns = shared_now_ns();
        // A lost device makes every fence look like that of a dead program,
        // so this comes first.
        self.check_device();
        self.world.look(now_ns, turn.vsync.time_ns, self.schedule.period_ns());
        self.carry_out(now_ns);
        if self.stopping {
            return;
        }
        let refresh_ns = self.schedule.period_ns();
        let photons_ns = self.panel.as_ref().map_or(DEFAULT_PHOTONS_NS, photons_ns) + u64::from(self.behind) * refresh_ns;
        let lights_up_ns = turn.vsync.time_ns + photons_ns;
        let before = self.schedule.before(turn.vsync, now_ns);
        self.publish_clock(self.panel.is_some().then_some(DisplayClock {
            refresh_ns,
            // Readers count from a refresh that has been.
            vsync_ns: before.time_ns,
            vsync_index: before.index,
            vsync_to_photons_ns: photons_ns,
        }));

        let machine = self.machine.as_ref();
        let read_until = machine.map_or(0, |m| m.progress.submitted());
        self.world.take_over(now_ns, lights_up_ns, read_until, || machine.is_none_or(|m| m.gpu().is_lost()));
        let open = self.wiring.services.runtime.flags.load(Ordering::Acquire) & RUNTIME_DASHBOARD_OPEN != 0;
        self.world.advance(now_ns, open);
        let outcome = self.draw(turn.vsync, now_ns, lights_up_ns, refresh_ns);
        if outcome.head.is_some() {
            self.schedule.budget().cpu_took(outcome.handed_ns.saturating_sub(planned_ns));
        }

        if let Some(machine) = &self.machine {
            self.world.let_go(machine.progress.done());
        }
        self.world.offer_tickets(&Timing {
            now_ns: shared_now_ns(),
            vsync: turn.vsync,
            refresh_ns,
            lead_ns: self.schedule.lead_ns(),
            photons_ns,
            presenting: self.panel.is_some(),
        });
        self.listen(turn.vsync, refresh_ns);
        self.without += turn.skipped;
        if outcome.left_out {
            // Counted with the next picture, which has what this one had.
            if let Some(doing) = self.world.shown(now_ns) {
                self.unseen |= doing.fresh;
                self.summary.finished(&doing);
            }
        } else if self.panel.is_some() {
            self.write_down(turn.vsync, [planned_ns, now_ns, lights_up_ns], &outcome);
        }
        self.report();
    }

    /// Draw the picture, if anybody sees it, and pass it on.
    fn draw(&mut self, vsync: Vsync, now_ns: u64, lights_up_ns: u64, refresh_ns: u64) -> Outcome {
        let nothing = Outcome { head: None, work: None, handed_ns: now_ns, left_out: false };
        let viewer = self.viewer();
        let viewer = viewer.as_ref().map(|block| &***block);
        let Some(machine) = &mut self.machine else { return nothing };
        let Some(geometry) = machine.canvas.as_ref().map(|c| Arc::clone(&c.geometry)) else { return nothing };
        let watched = machine.is_watched(viewer, now_ns, refresh_ns);
        if machine.output.is_none() && !watched {
            return nothing;
        }
        if machine.progress.pictures_pending() >= MOST_PENDING {
            self.without += 1;
            return Outcome { left_out: true, ..nothing };
        }
        let open = self.wiring.services.runtime.flags.load(Ordering::Acquire) & RUNTIME_DASHBOARD_OPEN != 0;
        let camera = self.world.camera.refresh(machine.gpu(), &self.world.settings.camera, open, now_ns).err();
        let under_way = self.schedule.pictures_under_way();
        let headset_turns = machine.output.as_ref().is_some_and(|o| o.output.turns_pictures());
        let head = self.world.plan(&self.wiring.services.runtime, &geometry, headset_turns, now_ns, lights_up_ns, &mut self.picture);
        let shown = machine.draw(&self.picture, &Moment { vsync, lights_up_ns, head: head.placement, under_way });
        let work = Some(machine.progress.submitted());
        let handed_ns = shared_now_ns();
        let passed_on = if watched || !matches!(shown, Ok(Some(Shown::Yes))) {
            machine.pass_on(&mut self.picture, head.placement.rotation(), viewer, now_ns, refresh_ns)
        } else {
            Ok(())
        };
        // The picture mustn't keep images of programs alive.
        self.picture.clear();
        let left_out = matches!(shown, Ok(Some(Shown::Busy)));
        match shown {
            Ok(Some(Shown::Yes)) => self.reached = true,
            Ok(Some(Shown::Busy)) => self.without += 1,
            Ok(None) => {}
            Err(Trouble::Drawing(error)) => self.complain(format!("a picture can't be drawn: {error}")),
            Err(Trouble::Output(number, refused)) => {
                machine.output = None;
                self.reached = false;
                self.behind = 0;
                self.schedule.move_to(1);
                self.repeated = None;
                self.problem = Some(refused.problem.clone());
                // The workshop only goes away after this loop.
                let _ = self.wiring.jobs.send(Job::OutputGone(number, refused));
                self.set_rhythm();
            }
        }
        if let Err(error) = passed_on {
            self.complain(format!("the picture can't be given to the VR View: {error}"));
        }
        if let Some(error) = camera {
            self.complain(format!("the camera's picture can't be put on the graphics card: {error}"));
        }
        Outcome { head: Some(head), work, handed_ns, left_out }
    }

    /// Log an error, but not at every refresh again.
    fn complain(&mut self, text: String) {
        // A lost device makes everything fail; that is reported by itself.
        let lost = self.machine.as_ref().is_none_or(|m| m.gpu().is_lost());
        if !lost && !self.complained.contains(&text) && self.complained.len() < 100 {
            self.note(Note::Warning(text.clone()));
            self.complained.push(text);
        }
    }

    /// Follow what the display says about its refreshes.
    fn listen(&mut self, vsync: Vsync, refresh_ns: u64) {
        let Some(feedback) = self.machine.as_mut().and_then(|m| m.feedback(refresh_ns)) else { return };
        if let Some(vsync_ns) = feedback.vsync_ns {
            self.schedule.observe(vsync_ns);
        }
        self.behind = feedback.behind.min(MOST_BEHIND);
        if let Some(way_ns) = feedback.way_ns {
            self.schedule.budget().way_took(way_ns);
        }
        if let Some(repeated) = feedback.repeated {
            *self.repeated.get_or_insert(0) += repeated;
        }
        self.mistimed += feedback.mistimed;
        if let Some(given) = feedback.late_given {
            self.schedule.budget().refused(given, refresh_ns);
        }
        if feedback.late {
            self.schedule.budget().missed();
        }
        self.summary.heard(&feedback, vsync.index);
    }

    /// Note what the refresh was like.
    fn write_down(&mut self, vsync: Vsync, [planned_ns, now_ns, lights_up_ns]: [u64; 3], outcome: &Outcome) {
        let milliseconds = |ns: u64| ns as f32 / 1e6;
        let shown = self.world.shown(now_ns);
        let took = shown.map_or_else(Took::default, |doing| doing.took);
        let without = std::mem::take(&mut self.without);
        let timing = RefreshTiming {
            seq: 0,
            at_ms: self.clock.from_shared_ns(vsync.time_ns).as_secs_f64() * 1000.0,
            session: shown.map_or(0, |doing| doing.session),
            fresh: shown.is_some_and(|doing| doing.fresh | self.unseen),
            missed: self.repeated.as_mut().map_or(without, std::mem::take),
            mistimed: std::mem::take(&mut self.mistimed),
            app_cpu_ms: milliseconds(took.processor_ns),
            app_gpu_ms: milliseconds(took.card_ns),
            compositor_cpu_ms: milliseconds(shared_now_ns().saturating_sub(now_ns)),
            compositor_gpu_ms: 0.0,
            pose_age_ms: outcome.head.map_or(0.0, |head| milliseconds(lights_up_ns.saturating_sub(head.read_ns))),
        };
        self.unseen = false;
        let start = Start {
            lead_ns: self.schedule.lead_ns(),
            refresh_ns: self.schedule.period_ns(),
            early: self.schedule.pictures_under_way() > 1,
            closes_ns: self.schedule.budget().closes_ns(),
            handed_ns: outcome.head.is_some().then(|| outcome.handed_ns.saturating_sub(planned_ns)),
        };
        if let Some(line) = self.summary.add(&timing, &start, shown.as_ref()) {
            self.note(Note::Summary(line));
        }
        self.journal.write(outcome.work, timing);
    }

    /// Tell programs when the display refreshes, or that there is none.
    fn publish_clock(&mut self, clock: Option<DisplayClock>) {
        let runtime = &self.wiring.services.runtime;
        match clock {
            Some(clock) => {
                runtime.display.store_alone(clock);
                if !self.published {
                    runtime.flags.fetch_or(RUNTIME_PRESENTING, Ordering::AcqRel);
                }
            }
            None if self.published => {
                runtime.flags.fetch_and(!RUNTIME_PRESENTING, Ordering::AcqRel);
                runtime.display.store_alone(DisplayClock::default());
            }
            None => {}
        }
        self.published = clock.is_some();
    }

    fn status(&self) -> CompositorStatus {
        let output = self.machine.as_ref().and_then(|m| m.output.as_ref());
        let problem = match (&self.machine, &self.panel) {
            (None, _) => Some("The graphics driver was restarted or has crashed. The picture comes back as soon as it works again.".to_owned()),
            (_, None) => Some("No headset is connected.".to_owned()),
            _ => self.problem.clone(),
        };
        let geometry = self.panel.as_ref().map(|p| &p.geometry);
        let own_hz = output.and_then(|o| o.output.refresh_ns()).map(|ns| (1e9 / ns as f64) as f32);
        CompositorStatus {
            presenting: output.is_some() && self.reached,
            output: output.map_or_else(|| "Nowhere".to_owned(), |o| o.output.name()),
            adapter: self.machine.as_ref().map_or_else(String::new, |m| m.gpu().name.clone()),
            refresh_hz: own_hz.or(geometry.map(|g| g.refresh_hz)).unwrap_or(0.0),
            render_size: geometry.map_or([0; 2], |g| g.recommended_size),
            problem,
        }
    }

    /// Let others see what there is to know.  While somebody reads it right
    /// now, it waits for the next refresh.
    fn report(&mut self) {
        let status = self.status();
        let news = status != self.told;
        let reports = Arc::clone(&self.wiring.reports);
        let Some(mut reports) = try_lock(&reports) else { return };
        self.journal.deliver(&mut reports);
        self.world.report(&mut reports);
        if news {
            reports.status = status.clone();
            drop(reports);
            self.told = status;
            self.note(Note::Event(CompositorEvent::StatusChanged));
        }
    }

    /// Carry out what the other threads have asked for.
    fn carry_out(&mut self, now_ns: u64) {
        for _ in 0..MOST_COMMANDS {
            let command = match self.wiring.commands.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => return,
                // Nobody is left who could want anything.
                Err(TryRecvError::Disconnected) => Command::Stop,
            };
            match command {
                Command::World(change) => {
                    let generation = self.machine.as_ref().map(|m| m.generation);
                    let read_until = self.machine.as_ref().map_or(0, |m| m.progress.submitted());
                    self.world.change(change, now_ns, generation, read_until);
                }
                Command::Configure(settings) => self.world.settings = *settings,
                Command::Panel(panel) => self.set_panel(panel),
                Command::Mirror(eye, target) => {
                    if let Some(machine) = &mut self.machine {
                        machine.set_mirror(eye, target);
                    }
                }
                Command::Made(generation, part) => self.install(generation, part),
                Command::LoseDevice => self.lose_device = true,
                Command::Stop => {
                    self.stopping = true;
                    return;
                }
            }
        }
    }

    fn set_panel(&mut self, panel: Option<Panel>) {
        if panel.is_none() {
            self.problem = None;
            self.reached = false;
            if let Some(machine) = &mut self.machine {
                machine.canvas = None;
                machine.output = None;
            }
            self.schedule.move_to(1);
            self.repeated = None;
        }
        // For anything else than eyes that move the workshop makes another
        // canvas.
        if let (Some(panel), Some(canvas)) = (&panel, self.machine.as_mut().and_then(|machine| machine.canvas.as_mut())) {
            canvas.move_eyes(&panel.geometry);
        }
        self.panel = panel;
        self.set_rhythm();
    }

    /// Work at the rate of what shows the picture, if it has one of its own,
    /// or else at that of the headset.
    fn set_rhythm(&mut self) {
        let own = self.machine.as_ref().and_then(|m| m.output.as_ref()).and_then(|o| o.output.refresh_ns());
        let headset = self.panel.as_ref().map(|p| p.geometry.frame_interval().as_nanos() as u64);
        self.schedule.set_refresh(own.or(headset).unwrap_or(DEFAULT_REFRESH_NS));
    }

    /// Use something that was made in the workshop.
    fn install(&mut self, generation: u64, part: Part) {
        if let Part::Machine(machine) = part {
            self.lose_device = false;
            self.complained.clear();
            self.machine = Some(machine);
            return;
        }
        let Some(machine) = self.machine.as_mut().filter(|m| m.generation == generation) else { return };
        match part {
            Part::Machine(_) => {}
            Part::Canvas(canvas) => machine.canvas = Some(*canvas),
            Part::Output(opened) => {
                // Another display refreshes at other times, also when it does
                // so as often.
                self.schedule.move_to(opened.output.deepest());
                self.repeated = None;
                machine.output = Some(opened);
                self.problem = None;
                self.reached = false;
                self.behind = 0;
                self.set_rhythm();
            }
            Part::NoOutput(problem) => {
                machine.output = None;
                self.problem = problem;
                self.reached = false;
                self.behind = 0;
                self.schedule.move_to(1);
                self.repeated = None;
                self.set_rhythm();
            }
            Part::Boundary(boundary) => self.world.boundary = boundary,
            Part::Panorama(panorama) => self.world.panorama = panorama,
            Part::Models(models) => self.world.models = models,
        }
    }

    /// Find out whether the graphics device is still there.  If it isn't,
    /// the workshop makes another one; programs have to start over.
    fn check_device(&mut self) {
        if self.machine.as_ref().is_none_or(|m| !self.lose_device && !m.gpu().is_lost()) {
            return;
        }
        let Some(machine) = self.machine.take() else { return };
        self.picture.clear();
        self.world.lose_everything();
        self.journal.give_up();
        self.reached = false;
        // The workshop only goes away after this loop.
        let _ = self.wiring.jobs.send(Job::DeviceLost(machine.generation));
        self.note(Note::Trash(machine));
    }
}

fn photons_ns(panel: &Panel) -> u64 {
    let seconds = panel.geometry.vsync_to_photons_secs;
    // A driver can say anything; more than a tenth of a second is a mistake.
    if seconds.is_finite() {
        (f64::from(seconds.clamp(0.0, 0.1)) * 1e9) as u64
    } else {
        DEFAULT_PHOTONS_NS
    }
}

#[cfg(test)]
mod tests;
