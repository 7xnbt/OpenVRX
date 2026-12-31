//! Checks and updates on threads of their own, and what the app shows of
//! them.

use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::address::{Address, ADDRESS_VARIABLE};
use crate::client::{self, Client, Problem};
use crate::download::{download, Downloaded};
use crate::handover::{self, Request};
use crate::release::Release;
use crate::store::{self, Last};
use crate::version::Version;
use crate::{folder, place};

/// The first question comes this long after the start, when the app has less
/// to do.
const FIRST: Duration = Duration::from_secs(8);
/// How long until the next one.
const EVERY: Duration = Duration::from_secs(12 * 3600);
/// The same after one that wasn't answered.
const AGAIN: Duration = Duration::from_secs(3600);
/// An answer from before the start that is younger than this will do.
const RECENT: Duration = Duration::from_secs(600);
/// The clock is looked at this often, as waiting doesn't count the time in
/// which the PC sleeps.
const LOOK: Duration = Duration::from_secs(600);
/// How often it is tried to delete an old file that still runs.
const CLEAN: Duration = Duration::from_secs(20);
/// How often the progress of a download is shown anew.
const PACE: Duration = Duration::from_millis(80);

/// A published version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Newer {
    pub version: Version,
    /// How large its installer is.
    pub size: u64,
}

/// What there is to show about updates.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    /// A version that is newer than this program.
    pub newer: Option<Newer>,
    /// When GitHub answered last.
    pub checked: Option<SystemTime>,
    pub activity: Activity,
}

/// What goes on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Activity {
    #[default]
    Nothing,
    /// GitHub is asked for the newest version.
    Checking,
    /// That didn't work.  It is asked again later.
    CheckFailed(Problem),
    /// Bytes that are here, and all there are.
    Downloading { done: u64, total: u64 },
    /// The installer is here and right.  [`Updater::install`] goes on.
    Ready,
    /// It is looked at again and started, and something has to be heard of it.
    Starting,
    /// It runs, and waits for OpenVRX to close.
    Started,
    /// Nothing was changed.
    UpdateFailed(Problem),
}

impl Activity {
    /// An update is on its way.
    pub fn is_update(&self) -> bool {
        matches!(self, Activity::Downloading { .. } | Activity::Ready | Activity::Starting | Activity::Started)
    }
}

/// What an [`Updater`] works with.
#[derive(Debug, Clone)]
pub struct Options {
    /// The file that an update replaces.
    pub program: PathBuf,
    /// For downloads, and for what was found out last.
    pub folder: PathBuf,
    /// Who is asked in place of GitHub, see [`ADDRESS_VARIABLE`].
    pub address: Option<String>,
    /// Look for newer versions without being told.
    pub automatic: bool,
}

impl Options {
    /// As OpenVRX uses it, for this `program`.
    pub fn usual(program: PathBuf, automatic: bool) -> Options {
        Options { program, folder: folder(), address: std::env::var(ADDRESS_VARIABLE).ok(), automatic }
    }
}

/// Looks for newer versions and downloads one when it is told to.
pub struct Updater {
    shared: Arc<Shared>,
}

/// Who is asked.
struct Source {
    client: Box<dyn Client>,
    /// Where the newest release is described, or why nobody can be asked.
    newest: Result<Address, Problem>,
}

/// What runs now.
struct Program {
    version: Version,
    /// It is a build for trying out this version, such as 0.2.0-beta.1.
    is_unfinished: bool,
    /// An update replaces this.
    file: PathBuf,
    since: SystemTime,
}

impl Program {
    /// Whether somebody who has this program would want that version.
    fn is_older_than(&self, published: Version) -> bool {
        published > self.version || self.is_unfinished && published == self.version
    }
}

struct Shared {
    source: Source,
    program: Program,
    folder: PathBuf,
    /// Tells the app that there is something new to show.
    changed: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
    /// Wakes the thread that looks at the clock.
    wake: Condvar,
}

struct State {
    view: View,
    automatic: bool,
    /// When somebody was asked last since the start, and whether they
    /// answered.
    asked: Option<(SystemTime, bool)>,
    /// What runs on a thread of its own.  Only the job with this number may
    /// still change something.
    job: Job,
    downloaded: Option<Downloaded>,
    /// The file of the installer that runs.  Nobody can change it as long as
    /// this is open.
    installer: Option<File>,
    ended: bool,
}

#[derive(Debug, Clone, Default)]
struct Job {
    number: u64,
    canceled: Arc<AtomicBool>,
}

impl Updater {
    /// Look for newer versions than this one from now on.  `changed` is
    /// called, from any thread, when there is something new to show.
    ///
    /// `None` where OpenVRX doesn't update itself.
    pub fn start(options: Options, changed: impl Fn() + Send + Sync + 'static) -> Option<Updater> {
        let client = client::of_this_system()?;
        let newest = Address::of_newest(options.address.as_deref());
        match &newest {
            Ok(address) => tracing::debug!(%address, "where the newest version is asked for"),
            Err(problem) => tracing::warn!(%problem, "{ADDRESS_VARIABLE} can't be used"),
        }
        let program =
            Program { version: Version::own(), is_unfinished: Version::own_is_unfinished(), file: options.program, since: SystemTime::now() };
        Some(Self::with(Source { client, newest }, program, options.folder, options.automatic, changed))
    }

    fn with(source: Source, program: Program, folder: PathBuf, automatic: bool, changed: impl Fn() + Send + Sync + 'static) -> Updater {
        // Nothing is being downloaded yet.
        store::remove_partial(&folder);
        let last = Last::read(&folder);
        let view = View {
            newer: last.as_ref().map(|last| last.newest).filter(|newest| program.is_older_than(newest.version)),
            checked: last.map(|last| last.checked),
            activity: Activity::Nothing,
        };
        let state = State { view, automatic, asked: None, job: Job::default(), downloaded: None, installer: None, ended: false };
        let (state, wake) = (Mutex::new(state), Condvar::new());
        let shared = Arc::new(Shared { source, program, folder, changed: Box::new(changed), state, wake });
        let clock = Arc::clone(&shared);
        let started = std::thread::Builder::new().name("updates".into()).spawn(move || clock.watch_the_clock());
        if let Err(error) = started {
            tracing::error!(%error, "OpenVRX doesn't look for updates by itself");
        }
        Updater { shared }
    }

    pub fn view(&self) -> View {
        self.shared.lock().view.clone()
    }

    /// Whether to look for newer versions without being told.
    pub fn set_automatic(&self, automatic: bool) {
        let mut state = self.shared.lock();
        if state.automatic != automatic {
            state.automatic = automatic;
            self.shared.wake.notify_all();
        }
    }

    /// Look for a newer version now.
    pub fn check(&self) {
        self.shared.start_check(self.shared.lock());
    }

    /// Download the newest version's installer.  It is started with
    /// [`install`](Self::install) when it is [`Activity::Ready`].
    pub fn update(&self) {
        let mut state = self.shared.lock();
        if state.view.activity.is_update() {
            return;
        }
        let total = state.view.newer.map_or(0, |newer| newer.size);
        let job = state.next_job(Activity::Downloading { done: 0, total });
        drop(state);
        self.shared.run("update", job, |shared, job| {
            let done = shared.bring(job);
            shared.change(job, |state| {
                state.view.activity = match done {
                    Ok(Some(downloaded)) => {
                        state.downloaded = Some(downloaded);
                        Activity::Ready
                    }
                    Ok(None) => Activity::Nothing,
                    Err(problem) => {
                        tracing::error!(%problem, "the update didn't work");
                        Activity::UpdateFailed(problem)
                    }
                }
            });
        });
    }

    /// Give up an update that didn't start its installer yet.
    pub fn cancel(&self) {
        let mut state = self.shared.lock();
        if matches!(state.view.activity, Activity::Downloading { .. } | Activity::Ready) {
            tracing::info!("the update was canceled");
            state.next_job(Activity::Nothing);
        }
    }

    /// Start the installer that is [`Activity::Ready`] with `request`.  Once
    /// it is [`Activity::Started`], OpenVRX has to close.
    pub fn install(&self, request: Request) {
        let mut state = self.shared.lock();
        if state.view.activity != Activity::Ready {
            return;
        }
        let Some(downloaded) = state.downloaded.take() else { return };
        let job = state.next_job(Activity::Starting);
        drop(state);
        self.shared.run("update", job, move |shared, job| {
            let done = handover::start(&downloaded, &request);
            shared.change(job, |state| {
                state.view.activity = match done {
                    Ok(file) => {
                        state.installer = Some(file);
                        Activity::Started
                    }
                    Err(problem) => {
                        tracing::error!(%problem, "the update didn't work");
                        Activity::UpdateFailed(problem)
                    }
                }
            });
        });
    }

    /// The installer gave up while OpenVRX was still open.
    pub fn failed(&self, problem: String) {
        let mut state = self.shared.lock();
        // The next download may take its place.
        state.installer = None;
        state.next_job(Activity::UpdateFailed(Problem::Other(problem)));
    }
}

impl Drop for Updater {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.ended = true;
        // OpenVRX goes on for a moment, and the installer waits for its end.
        // The file stays open until then.
        std::mem::forget(state.installer.take());
        state.next_job(Activity::Nothing);
        self.shared.wake.notify_all();
    }
}

impl State {
    /// Whatever runs has nothing to say any more; something new does.
    fn next_job(&mut self, activity: Activity) -> Job {
        self.job.canceled.store(true, Ordering::Relaxed);
        self.job = Job { number: self.job.number + 1, canceled: Arc::default() };
        self.view.activity = activity;
        self.job.clone()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Change what is shown, unless something else took the place of `job`.
    fn change(&self, job: &Job, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        if state.job.number == job.number {
            change(&mut state);
            drop(state);
            (self.changed)();
        }
    }

    /// Do `work` on a thread of its own.
    fn run(self: &Arc<Self>, name: &str, job: Job, work: impl FnOnce(&Shared, &Job) + Send + 'static) {
        let (shared, own) = (Arc::clone(self), job.clone());
        if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(move || work(&shared, &own)) {
            let problem = Problem::Other(format!("Windows starts no thread for it: {}.", place::reason(&error)));
            self.change(&job, |state| state.view.activity = Activity::UpdateFailed(problem));
        }
    }

    /// Ask for the newest version, unless something goes on already.
    fn start_check(self: &Arc<Self>, mut state: MutexGuard<'_, State>) {
        if state.view.activity == Activity::Checking || state.view.activity.is_update() {
            return;
        }
        let job = state.next_job(Activity::Checking);
        drop(state);
        self.run("update-check", job, |shared, job| {
            let release = shared.ask(job);
            shared.change(job, |state| state.view.activity = release.map_or_else(Activity::CheckFailed, |_| Activity::Nothing));
        });
    }

    /// Ask for the newest version, and remember the answer.
    fn ask(&self, job: &Job) -> Result<Release, Problem> {
        let release = self.source.newest.clone().and_then(|address| Release::newest(&*self.source.client, &address));
        let now = SystemTime::now();
        match &release {
            Ok(release) => {
                let newest = Newer { version: release.version, size: release.installer.size };
                tracing::info!(newest = %newest.version, own = %self.program.version, "GitHub was asked for the newest version");
                if let Err(error) = (Last { checked: now, newest }).write(&self.folder) {
                    tracing::warn!(%error, folder = %self.folder.display(), "what GitHub answered can't be remembered");
                }
                self.change(job, |state| {
                    state.view.newer = Some(newest).filter(|newest| self.program.is_older_than(newest.version));
                    state.view.checked = Some(now);
                    state.asked = Some((now, true));
                });
            }
            Err(problem) => {
                tracing::info!(%problem, "the newest version isn't known");
                self.change(job, |state| state.asked = Some((now, false)));
            }
        }
        release
    }

    /// Bring the newest version's installer here.  `None` when this program
    /// is the newest after all.
    fn bring(&self, job: &Job) -> Result<Option<Downloaded>, Problem> {
        place::can_be_replaced(&self.program.file)?;
        // Asked again: the addresses aren't remembered, and there may be a
        // still newer one.
        let release = self.ask(job)?;
        if !self.program.is_older_than(release.version) {
            return Ok(None);
        }
        if job.canceled.load(Ordering::Relaxed) {
            return Err(Problem::Canceled);
        }
        let installer = release.installer;
        std::fs::create_dir_all(&self.folder).map_err(|error| Problem::Disk(place::reason(&error)))?;
        for folder in [Some(&*self.folder), self.program.file.parent()].into_iter().flatten() {
            place::has_room(folder, installer.size)?;
        }
        tracing::info!(version = %release.version, from = %installer.address, "downloading the installer");
        let total = installer.size;
        let mut shown: Option<Instant> = None;
        let progress = |done| {
            if done == total || shown.is_none_or(|at| at.elapsed() >= PACE) {
                shown = Some(Instant::now());
                self.change(job, |state| state.view.activity = Activity::Downloading { done, total });
            }
        };
        download(&*self.source.client, &installer, &self.folder, job.number, &job.canceled, progress).map(Some)
    }

    /// Ask when it is time, and delete what is left of earlier updates.
    fn watch_the_clock(self: &Arc<Self>) {
        let since = self.program.since;
        let mut is_clean = false;
        loop {
            let mut wait = LOOK;
            if !is_clean {
                // Not in the first seconds: an installer may be waiting to
                // see whether this version works.
                let early = FIRST.saturating_sub(since.elapsed().unwrap_or(FIRST));
                is_clean = early.is_zero() && self.clean();
                wait = if is_clean { LOOK } else { early.max(CLEAN) };
            }
            let mut state = self.lock();
            // Why an update failed stays until the user has seen it.
            if state.automatic && !matches!(state.view.activity, Activity::UpdateFailed(_)) {
                let left = time_left(state.asked, state.view.checked, since, SystemTime::now());
                if left.is_zero() {
                    self.start_check(state);
                    state = self.lock();
                } else {
                    wait = wait.min(left);
                }
            }
            if state.ended {
                return;
            }
            drop(self.wake.wait_timeout(state, wait));
        }
    }

    /// Delete old downloads and the program that was replaced.  Returns
    /// whether all are gone.
    fn clean(&self) -> bool {
        let (busy, newer) = {
            let state = self.lock();
            (state.view.activity.is_update(), state.view.newer)
        };
        if busy || handover::Outcome::read(&self.folder.join("result.json")).is_some() {
            return false;
        }
        // One that was downloaded and didn't work yet is good for another try.
        let installers = store::remove_installers(&self.folder, newer.map(|newer| newer.version));
        store::remove_replaced(&self.program.file) && installers
    }
}

/// How long until GitHub is asked again.  `asked`: when that was last since
/// the start, and whether it answered.  `checked`: when it answered last.
/// The clock may have been set back since; then it is time.
fn time_left(asked: Option<(SystemTime, bool)>, checked: Option<SystemTime>, started: SystemTime, now: SystemTime) -> Duration {
    let left = |pause: Duration, since: SystemTime| pause.saturating_sub(now.duration_since(since).unwrap_or(Duration::MAX));
    match asked {
        Some((at, true)) => left(EVERY, at),
        Some((at, false)) => left(AGAIN, at),
        None => left(FIRST, started).max(checked.map_or(Duration::ZERO, |at| left(RECENT, at))),
    }
}

#[cfg(test)]
mod tests;
