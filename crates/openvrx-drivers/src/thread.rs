//! The one thread on which all drivers run.
//!
//! SteamVR calls its drivers from a single thread, one after the other, and
//! they count on it.  A driver that takes its time holds up all others; most
//! have threads of their own for that reason.  No lock is ever held while a
//! driver's code runs.

use std::collections::HashMap;
use std::ffi::CString;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use openvrx_core::crash_report::{self, Utc};
use openvrx_core::device::DeviceId;
use openvrx_core::events::RuntimeEvent;
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::provider::ProviderContext;
use tokio::sync::broadcast::{self, error::TryRecvError};

use crate::config_folder;
use crate::device;
use crate::display;
use crate::driver::{property_event, Driver, Run, Shared, NOT_RUNNING, NO_DEVICE};
use crate::interfaces::{forget_queues, HostObjects};
use crate::library::{in_words, is_loaded, without_headset, DriverLibrary, LET_GO, STAYS_LOADED};
use crate::marker::Stage;
use crate::openhouse;
use crate::openvr::driver_side::call;
use crate::openvr::numbers::{event, vr_state};
use crate::openvr::EventData;
use crate::select::{self, Reason};
use crate::status::DriverState;
use crate::system;

/// Time between two rounds while a driver runs.
const PAUSE: Duration = Duration::from_millis(1);
/// The same while none does.  Settings may have to be saved.
const IDLE: Duration = Duration::from_secs(1);
/// A driver that has run for this long counts as started.
const PROVEN_AFTER: Duration = Duration::from_secs(5);
/// The note about a driver's start is a file, and virus scanners or backups
/// may keep one for a moment.  Time until it is tried again to remove it, and
/// how long that may hold up the end.
const FORGET_AGAIN: Duration = Duration::from_secs(1);
const FORGET_AT_END: Duration = Duration::from_secs(1);
/// How long the compositor may take to leave a driver's display.
const LEAVE_DISPLAY: Duration = Duration::from_secs(2);
/// How long drivers run on after they were told that everything ends, so
/// that they can still turn their devices off.
const FAREWELL: Duration = Duration::from_millis(250);
/// Room for the answer to a debug request; the header's
/// `k_unMaxDriverDebugResponseSize`.
const ANSWER_SIZE: usize = 32 * 1024;

/// What the thread is told to do.
enum Command {
    /// Load a driver and start it.  It's void when the ticket isn't the
    /// driver's last one any more.
    Start { number: usize, ticket: u64, context: ProviderContext },
    /// Stop a driver and unload it.
    Stop { number: usize, done: Sender<()> },
    /// Have a device turn itself off.
    Sleep(DeviceId),
    /// Pass a request on to a device's driver.
    Ask { device: DeviceId, request: CString, answer: Sender<String> },
    /// Stop everything, and end the thread.
    Shutdown { restart: bool, done: Sender<()> },
}

/// The other end of the thread.
pub(crate) struct DriversThread {
    commands: Sender<Command>,
    id: ThreadId,
}

impl DriversThread {
    pub fn spawn(shared: Arc<Shared>) -> io::Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let worker = move || {
            let prepared = system::DriversThreadSetup::enter();
            let (running, leftovers, to_forget) = (Vec::new(), HashMap::new(), HashMap::new());
            let waiting = Worker { shared, commands: receiver, running, leftovers, to_forget, timer: None }.run();
            // Whoever waits may end the program at once, and nothing should
            // be going on here then.
            drop(prepared);
            if let Some(done) = waiting {
                // Fails when nobody waits for it any more.
                let _ = done.send(());
            }
        };
        let thread = thread::Builder::new().name("openvrx-drivers".into()).spawn(worker)?;
        Ok(Self { commands, id: thread.thread().id() })
    }

    /// Have a driver started.  Returns whether the thread still takes orders.
    pub fn start(&self, number: usize, ticket: u64, context: ProviderContext) -> bool {
        self.commands.send(Command::Start { number, ticket, context }).is_ok()
    }

    /// Have a driver stopped, and wait for it.  Returns whether it was done
    /// in time.
    pub fn stop(&self, number: usize, patience: Duration) -> bool {
        self.wait_for(patience, |done| Command::Stop { number, done })
    }

    /// Stop everything and end the thread.  Returns whether it was done in
    /// time.
    pub fn shutdown(&self, restart: bool, patience: Duration) -> bool {
        self.wait_for(patience, |done| Command::Shutdown { restart, done })
    }

    /// Have a device turn itself off.  Returns whether the thread still
    /// takes orders.
    pub fn sleep(&self, device: DeviceId) -> bool {
        self.commands.send(Command::Sleep(device)).is_ok()
    }

    /// Pass a request on to a device's driver.  `None` if no driver has the
    /// device or the answer takes too long.
    pub fn ask(&self, device: DeviceId, request: CString, patience: Duration) -> Option<String> {
        // It can't wait for itself.
        if thread::current().id() == self.id {
            return None;
        }
        let (answer, answered) = mpsc::channel();
        self.commands.send(Command::Ask { device, request, answer }).ok()?;
        answered.recv_timeout(patience).ok()
    }

    fn wait_for(&self, patience: Duration, command: impl FnOnce(Sender<()>) -> Command) -> bool {
        let (done, is_done) = mpsc::channel();
        if self.commands.send(command(done)).is_err() {
            // The thread has ended, and everything with it.
            return true;
        }
        // Something a driver's call led to ends up here too.  It can't wait
        // for itself.
        thread::current().id() == self.id || !matches!(is_done.recv_timeout(patience), Err(RecvTimeoutError::Timeout))
    }
}

/// A driver that was initialized.
struct Running {
    number: usize,
    run: Arc<Run>,
    library: DriverLibrary,
    /// What happens in the runtime the driver belongs to.
    news: broadcast::Receiver<RuntimeEvent>,
    /// When it started, until it counts as a success.
    on_trial: Option<Instant>,
    /// The state of VR it was told last (`VREvent_StatusUpdate`), if any.
    told_state: Option<u32>,
}

/// The thread's own side.
struct Worker {
    shared: Arc<Shared>,
    commands: Receiver<Command>,
    /// In the order in which they were started.
    running: Vec<Running>,
    /// Drivers whose library couldn't be unloaded, and why.
    leftovers: HashMap<usize, String>,
    /// Drivers that started or ended well, but whose note is still there, and
    /// when to try again.  The next start would count it against them.
    to_forget: HashMap<usize, Instant>,
    /// Keeps the system's clock ticking fast enough while a driver runs.
    timer: Option<system::FineTimer>,
}

impl Worker {
    /// Do as told until everything ends.  Returns where to tell that.
    fn run(mut self) -> Option<Sender<()>> {
        loop {
            match self.commands.recv_timeout(if self.running.is_empty() { IDLE } else { PAUSE }) {
                Ok(Command::Shutdown { restart, done }) => {
                    guarded(|| self.end(restart));
                    return Some(done);
                }
                Ok(command) => guarded(|| self.obey(command)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    guarded(|| self.end(false));
                    return None;
                }
            }
            guarded(|| self.turn());
        }
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::Start { number, ticket, context } => self.start(number, ticket, &context),
            Command::Stop { number, done } => {
                self.stop(number);
                // Fails when nobody waits for it any more.
                let _ = done.send(());
            }
            Command::Sleep(id) => {
                if let Some((running, device)) = self.find(id) {
                    let driver = &self.shared.drivers[running.number];
                    // SAFETY: the driver is running, so its object is alive.
                    self.shared.inside(driver, "EnterStandby", || unsafe { call!(device.object, enter_standby) });
                }
            }
            Command::Ask { device: id, request, answer } => {
                if let Some((running, device)) = self.find(id) {
                    let mut buffer = vec![0u8; ANSWER_SIZE];
                    let driver = &self.shared.drivers[running.number];
                    // SAFETY: the driver is running, so its object is alive,
                    // and the buffer has the size that's passed along.
                    self.shared.inside(driver, "DebugRequest", || unsafe {
                        call!(device.object, debug_request, request.as_ptr(), buffer.as_mut_ptr().cast(), ANSWER_SIZE as u32);
                    });
                    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
                    // Fails when nobody waits for it any more.
                    let _ = answer.send(String::from_utf8_lossy(&buffer[..end]).into_owned());
                }
            }
            Command::Shutdown { .. } => unreachable!("it's handled where the thread ends"),
        }
    }

    /// The running driver that has this device, and its side of it.
    fn find(&self, id: DeviceId) -> Option<(&Running, Arc<device::DriverDevice>)> {
        self.running.iter().find_map(|running| Some((running, running.run.device_by_id(id).filter(|device| device.active())?)))
    }

    /// One round: everybody's news, new devices, `RunFrame`, the display.
    fn turn(&mut self) {
        let shared = Arc::clone(&self.shared);
        let state = if self.running.iter().any(|running| running.run.device(0).is_some_and(|headset| headset.active())) {
            vr_state::READY
        } else {
            vr_state::SEARCHING
        };
        let mut proven = Vec::new();
        for running in &mut self.running {
            let driver = &shared.drivers[running.number];
            tell_state(driver, running, state);
            pass_on_news(driver, &running.run, &mut running.news);
            activate_waiting(&shared, driver, &running.run);
            run_frame(&shared, driver, running);
            // A headset always has this index.
            if let Some(headset) = running.run.device(0) {
                headset.look_whether_away(&running.run);
                shared.inside(driver, "the functions of its display", || display::refresh(&shared, driver, &running.run, &headset));
            }
            if running.on_trial.is_some_and(|start| start.elapsed() >= PROVEN_AFTER) {
                running.on_trial = None;
                proven.push(running.number);
            }
        }
        proven.into_iter().for_each(|number| self.forget_marker(number));
        self.forget_what_is_due();
        if let Some(running) = self.running.first() {
            shared.bridge.look_after(&shared, running.run.context.now());
        }
        shared.settings.save_when_due();
    }

    fn start(&mut self, number: usize, ticket: u64, context: &ProviderContext) {
        let shared = Arc::clone(&self.shared);
        let driver = &shared.drivers[number];
        // It may have been stopped while this waited for its turn.
        if !driver.take_turn(&shared, ticket) {
            return;
        }
        if let Some(problem) = self.still_loaded(driver) {
            tracing::warn!(driver = driver.name(), "the driver couldn't be started: {problem}");
            driver.set_needs_restart(&shared, problem.clone());
            context.emit(RuntimeEvent::ProviderError { provider: driver.name().to_owned(), message: problem });
        } else if select::needs_hardware(&driver.installed) && select::steamvr_runs() {
            // SteamVR has come up while this waited for its turn.  The driver
            // hasn't failed: it is left out, as `select::choose` would have
            // done, until SteamVR has ended.
            let problem = Reason::SteamVrRuns.to_string();
            tracing::warn!(driver = driver.name(), "the driver couldn't be started: {problem}");
            driver.set_state(&shared, DriverState::Stopped, not_running_because(&Reason::SteamVrRuns));
            context.emit(RuntimeEvent::ProviderError { provider: driver.name().to_owned(), message: problem });
        } else if let Err(problem) = self.try_to_start(&shared, driver, context) {
            tracing::warn!(driver = driver.name(), "the driver couldn't be started: {problem}");
            driver.set_state(&shared, DriverState::Failed, problem.clone());
            let provider = driver.name().to_owned();
            context.emit(if without_headset(&problem) {
                RuntimeEvent::ProviderUnused { provider, message: problem }
            } else {
                RuntimeEvent::ProviderError { provider, message: problem }
            });
        }
        if self.running.is_empty() {
            self.timer = None;
        }
    }

    /// Why a driver can't be started again in this process, if its library
    /// is still loaded since the last time.
    fn still_loaded(&mut self, driver: &Driver) -> Option<String> {
        if !is_loaded(&driver.installed.library()) {
            self.leftovers.remove(&driver.number);
        }
        self.leftovers.get(&driver.number).map(|why| format!("it can only start again after a restart of the runtime: {why}"))
    }

    fn try_to_start(&mut self, shared: &Arc<Shared>, driver: &Driver, context: &ProviderContext) -> Result<(), String> {
        let file = driver.installed.library();
        if !file.is_file() {
            return Err(Reason::LibraryMissing(file).to_string());
        }
        self.timer.get_or_insert_with(system::FineTimer::start);
        // The new note takes the place of one that couldn't be removed.
        self.to_forget.remove(&driver.number);
        leave_marker(shared, driver, Stage::Start);
        tell_which(shared, driver, &file);
        let started = self.load_and_init(shared, driver, context);
        if started.is_err() {
            self.forget_marker(driver.number);
        }
        started
    }

    fn load_and_init(&mut self, shared: &Arc<Shared>, driver: &Driver, context: &ProviderContext) -> Result<(), String> {
        let objects = driver.objects.get_or_init(|| HostObjects::leak(shared, driver.number));
        first_properties(shared, driver);
        let run = Arc::new(Run::new(context.clone()));
        let news = context.events().subscribe();
        // From here on the driver may call.
        driver.set_run(Some(Arc::clone(&run)));
        let file = driver.installed.library();
        openhouse::prepare(shared, driver, &file);
        let library = shared.inside(driver, "the start of its library", || DriverLibrary::load(&file)).inspect_err(|_| driver.set_run(None))?;
        crash_report::watch_again();
        driver.set_interfaces(library.interfaces());
        // SAFETY: the library is loaded, so its provider is alive, and the
        // context stays forever.
        let error = shared.inside(driver, "Init", || unsafe { call!(library.provider, init, objects.context()) });
        crash_report::watch_again();
        if error != 0 {
            run.end(shared);
            forget_run(shared, driver, &run);
            // SteamVR doesn't clean up a driver that couldn't start, so none
            // expects it.
            if !STAYS_LOADED {
                self.unload(driver, library);
            }
            return Err(in_words(error));
        }
        tracing::info!(driver = driver.name(), devices = run.device_count(), "a driver was started");
        driver.set_state(shared, DriverState::Running, "it is running");
        activate_waiting(shared, driver, &run);
        leave_marker(shared, driver, Stage::Trial);
        self.running.push(Running { number: driver.number, run, library, news, on_trial: Some(Instant::now()), told_state: None });
        Ok(())
    }

    fn stop(&mut self, number: usize) {
        let Some(place) = self.running.iter().position(|running| running.number == number) else {
            return;
        };
        let running = self.running.remove(place);
        self.retire(&running);
        self.clean_up(running);
        if self.running.is_empty() {
            self.timer = None;
        }
    }

    /// Take a driver's devices out of use.
    fn retire(&self, running: &Running) {
        let (shared, run) = (&self.shared, &running.run);
        let driver = &shared.drivers[running.number];
        driver.set_state(shared, DriverState::Stopping, "it is being stopped");
        leave_marker(shared, driver, Stage::Stop);
        run.end(shared);
        let devices = run.devices();
        for device in &devices {
            display::withdraw(run, device);
        }
        if !run.gate.close(LEAVE_DISPLAY) {
            tracing::error!(driver = driver.name(), "the driver's display is still busy with a picture while the driver is being stopped");
        }
        for device in devices.iter().rev() {
            shared.inside(driver, "Deactivate", || device::deactivate(shared, run, device));
        }
    }

    /// Have a driver free everything, and unload it.
    fn clean_up(&mut self, running: Running) {
        let shared = Arc::clone(&self.shared);
        let driver = &shared.drivers[running.number];
        // SAFETY: the library is loaded, so its provider is alive.
        shared.inside(driver, "Cleanup", || unsafe { call!(running.library.provider, cleanup) });
        forget_run(&shared, driver, &running.run);
        let text = if running.run.gate.close(Duration::ZERO) {
            self.unload(driver, running.library)
        } else {
            self.keep(driver, "its display is still busy with a picture".into())
        };
        self.forget_marker(driver.number);
        tracing::info!(driver = driver.name(), "a driver was stopped");
        driver.set_state(&shared, DriverState::Stopped, text);
    }

    /// Nothing went wrong with this driver, so the next start isn't to know of
    /// this one.
    fn forget_marker(&mut self, number: usize) {
        let driver = self.shared.drivers[number].name();
        match self.shared.markers.clear(driver) {
            Ok(()) => {
                if self.to_forget.remove(&number).is_some() {
                    tracing::info!(driver, "the note about the driver's start is removed by now");
                }
            }
            Err(error) => {
                if self.to_forget.insert(number, Instant::now() + FORGET_AGAIN).is_none() {
                    tracing::warn!(driver, %error, "the note about the driver's start can't be removed yet; it is tried again");
                }
            }
        }
    }

    fn forget_what_is_due(&mut self) {
        if self.to_forget.is_empty() {
            return;
        }
        let now = Instant::now();
        let due: Vec<usize> = self.to_forget.iter().filter(|(_, at)| **at <= now).map(|(number, _)| *number).collect();
        due.into_iter().for_each(|number| self.forget_marker(number));
    }

    /// Unload a library, or remember that it stays.  Returns what is to be
    /// told about the driver.
    fn unload(&mut self, driver: &Driver, library: DriverLibrary) -> String {
        // When everything ends, nobody will start it again.
        let patience = if self.shared.exiting.load(Ordering::SeqCst) { Duration::ZERO } else { LET_GO };
        match self.shared.inside(driver, "the end of its library", || library.unload(patience)) {
            Ok(()) => NOT_RUNNING.into(),
            Err(why) => self.keep(driver, why),
        }
    }

    fn keep(&mut self, driver: &Driver, why: String) -> String {
        if self.shared.exiting.load(Ordering::SeqCst) {
            tracing::info!(driver = driver.name(), "the driver's library stays loaded until OpenVRX has ended: {why}");
        } else {
            tracing::warn!(driver = driver.name(), "the driver's library stays loaded: {why}");
        }
        let text = format!("{NOT_RUNNING}: it can only start again after a restart of the runtime: {why}");
        self.leftovers.insert(driver.number, why);
        text
    }

    /// Stop everything.  Unless OpenVRX is about to start again, drivers may
    /// turn their devices off.
    fn end(&mut self, restart: bool) {
        let shared = Arc::clone(&self.shared);
        shared.exiting.store(true, Ordering::SeqCst);
        for driver in &shared.drivers {
            driver.leave_line(&shared);
        }
        if !restart && !self.running.is_empty() {
            // SteamVR does the same when it quits; it's how the controllers
            // of `lighthouse` learn that they can go to sleep.
            for running in &self.running {
                let driver = &shared.drivers[running.number];
                // SAFETY: the driver is running, so its provider is alive.
                shared.inside(driver, "EnterStandby", || unsafe { call!(running.library.provider, enter_standby) });
            }
            let start = Instant::now();
            while start.elapsed() < FAREWELL {
                self.turn();
                thread::sleep(PAUSE);
            }
        }
        let all = std::mem::take(&mut self.running);
        for running in all.iter().rev() {
            self.retire(running);
        }
        for running in all.into_iter().rev() {
            self.clean_up(running);
        }
        self.timer = None;
        let start = Instant::now();
        while !self.to_forget.is_empty() && start.elapsed() < FORGET_AT_END {
            thread::sleep(Duration::from_millis(50));
            let left: Vec<usize> = self.to_forget.keys().copied().collect();
            left.into_iter().for_each(|number| self.forget_marker(number));
        }
        for number in self.to_forget.keys() {
            let driver = shared.drivers[*number].name();
            tracing::error!(driver, "the next start will count this one against the driver, though nothing went wrong");
        }
        // It's logged where it happens.
        let _ = shared.settings.save();
    }
}

/// What is told about a driver that was left out for this reason, the same as
/// [`Driver::explain`] says.
pub(crate) fn not_running_because(reason: &Reason) -> String {
    format!("{NOT_RUNNING}: {reason}")
}

/// Run something that must not end the thread.  Only mistakes of OpenVRX
/// itself end up here; one in a driver ends the program.
fn guarded(work: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(work)).is_err() {
        tracing::error!("OpenVRX made a mistake while it ran its drivers; please report this");
        // It may happen again at once, and again.
        thread::sleep(Duration::from_secs(1));
    }
}

fn run_frame(shared: &Shared, driver: &Driver, running: &Running) {
    // SAFETY: the driver is running, so its provider is alive.
    shared.inside(driver, "RunFrame", || unsafe { call!(running.library.provider, run_frame) });
}

/// Forget everything a driver made while it ran.
fn forget_run(shared: &Shared, driver: &Driver, run: &Run) {
    for device in run.devices() {
        run.remove(shared, &device);
    }
    forget_queues(shared, driver.number);
    driver.set_run(None);
}

/// Activate the devices that were added since the last time.
fn activate_waiting(shared: &Shared, driver: &Driver, run: &Run) {
    while let Some(device) = run.next_waiting() {
        shared.inside(driver, "Activate", || device::activate(shared, driver, run, &device));
    }
}

/// What a driver's own container holds before its code runs, as in SteamVR.
fn first_properties(shared: &Shared, driver: &Driver) {
    driver.clear_properties(shared);
    let root = driver.installed.root.to_string_lossy();
    driver.set_property(prop::INSTALL_PATH, PropertyValue::string(&root));
    driver.set_property(prop::TRACKING_SYSTEM_NAME, PropertyValue::string(driver.name()));
    driver.set_property(prop::ACTUAL_TRACKING_SYSTEM_NAME, PropertyValue::string(driver.name()));
    match config_folder::prepare(&shared.data.join("config"), driver.name(), shared.places.steamvr_config.as_deref()) {
        Ok(folder) => driver.set_property(prop::USER_CONFIG_PATH, PropertyValue::string(&folder.to_string_lossy())),
        Err(error) => tracing::error!(driver = driver.name(), %error, "there can be no folder for the driver's own files"),
    }
}

/// Log which driver is about to start.  If the log ends there, this says
/// whether it is the one that others have.  The numbers of SteamVR and of the
/// file are what tells them apart: Valve gives all of them the same version.
fn tell_which(shared: &Shared, driver: &Driver, file: &Path) {
    let steamvr = shared.places.steamvr.as_ref().and_then(|folder| std::fs::read_to_string(folder.join("bin/version.txt")).ok());
    let steamvr = steamvr.as_deref().map_or("unknown", str::trim);
    match std::fs::metadata(file) {
        Ok(about) => {
            let changed = about.modified().map_or_else(|_| "unknown".to_owned(), |at| Utc(at).to_string());
            tracing::info!(driver = driver.name(), steamvr, size = about.len(), %changed, "a driver is about to start");
        }
        Err(error) => tracing::warn!(driver = driver.name(), steamvr, %error, "a driver is about to start, and nothing is known about its file"),
    }
}

/// Write down what is about to happen to a driver, in case OpenVRX doesn't
/// live to tell.
fn leave_marker(shared: &Shared, driver: &Driver, stage: Stage) {
    if let Err(error) = shared.markers.set(driver.name(), &driver.installed.library(), stage) {
        tracing::error!(driver = driver.name(), %error, "if this driver crashes now, OpenVRX won't know at its next start");
    }
}

/// Tell a driver the state of VR as a whole when it changes, the way SteamVR
/// sends `VREvent_StatusUpdate` to its drivers: ready while a headset is
/// there, searching after it went.  Nothing is said before there was a
/// headset.  Sony's driver for the PS VR2 reports to its tracking whether VR
/// runs from this; its log then says "running PSVR2 driver 0 -> 1".
fn tell_state(driver: &Driver, running: &mut Running, state: u32) {
    if running.told_state == Some(state) || (running.told_state.is_none() && state != vr_state::READY) {
        return;
    }
    running.told_state = Some(state);
    let data = EventData::default().with(0, &state.to_le_bytes());
    driver.push_event(event::STATUS_UPDATE, NO_DEVICE, data, running.run.context.now());
    let state = if state == vr_state::READY { "ready" } else { "searching" };
    tracing::info!(driver = driver.name(), state, "the driver is told the state of VR (VREvent_StatusUpdate)");
}

/// Put what happened in the runtime into a driver's queue of events.
fn pass_on_news(driver: &Driver, run: &Run, news: &mut broadcast::Receiver<RuntimeEvent>) {
    loop {
        match news.try_recv() {
            Ok(event) => tell(driver, run, &event),
            // A driver was busy for long.  What was missed is gone.
            Err(TryRecvError::Lagged(count)) => tracing::debug!(driver = driver.name(), count, "events were missed"),
            Err(TryRecvError::Empty | TryRecvError::Closed) => return,
        }
    }
}

fn tell(driver: &Driver, run: &Run, event: &RuntimeEvent) {
    let number = match event {
        RuntimeEvent::DeviceActivated { .. } => event::TRACKED_DEVICE_ACTIVATED,
        RuntimeEvent::DeviceDeactivated { .. } => event::TRACKED_DEVICE_DEACTIVATED,
        RuntimeEvent::DeviceUpdated { .. } => event::TRACKED_DEVICE_UPDATED,
        RuntimeEvent::PropertyChanged { .. } => event::PROPERTY_CHANGED,
        _ => return,
    };
    let Some(device) = event.device().and_then(|id| run.context.registry().get(id)) else {
        return;
    };
    let Some(index) = device.tracked_index() else {
        return;
    };
    let now = run.context.now();
    let RuntimeEvent::PropertyChanged { property, .. } = event else {
        driver.push_event(number, index, EventData::default(), now);
        return;
    };
    driver.push_event(number, index, property_event(index, *property), now);
    if *property == prop::USER_IPD_METERS && index == 0 {
        if let Some(ipd) = device.with_properties(|properties| properties.float(prop::USER_IPD_METERS)) {
            driver.push_event(event::IPD_CHANGED, index, EventData::default().with(0, &ipd.to_le_bytes()), now);
        }
    }
}
