//! Starting an application for the user: only once, and a game only when the
//! one before it is out of the way.
//!
//! A game that starts while another still runs shares the graphics card with
//! it for as long as it loads.  So when it is known that something draws a
//! world, the game that runs is asked to quit at once
//! ([`SessionManager::make_room`](openvrx_sessions::SessionManager::make_room)),
//! and the new one starts when that has gone, or after [`GRACE`].  What isn't
//! known to be a game starts at once; if it turns out to be one, the other is
//! closed when it opens its session.  A game that still waits doesn't start
//! any more then, unless that program is known to be a tool: the user wants
//! the last thing they picked.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_ipc::shared::SessionState;
use openvrx_ipc::switching::{Closing, ClosingStep, WaitingStart};
use openvrx_sessions::lock;
use openvrx_sessions::process::program_of;

use super::{Apps, Started};
use crate::daemon::Daemon;

/// How long a game waits for the one before it, unless that one says that it
/// needs time.
const GRACE: Duration = Duration::from_secs(8);
/// The same when both are the same program: many don't run twice.
const GRACE_SAME: Duration = Duration::from_secs(25);
/// How often to look whether the old one is gone.
const LOOK: Duration = Duration::from_millis(50);

/// A game that starts once the one before it is gone.
pub(super) struct Waiting {
    /// Tells it from another one with the same key.
    number: u64,
    /// The processes it waits for.
    pids: Vec<u32>,
    shown: WaitingStart,
}

impl Apps {
    /// What starts once the game before it is gone.
    pub fn waiting(&self) -> Option<WaitingStart> {
        lock(&self.waiting).as_ref().map(|waiting| waiting.shown.clone())
    }
}

impl Daemon {
    /// The programs that the user asked to quit and that are still there,
    /// under the keys and names the library has for them.
    pub fn closing_programs(&self) -> Vec<Closing> {
        let called = |closing: Closing| match self.apps.library.application(&closing.key) {
            Some(application) => Closing { key: application.key, name: application.name, ..closing },
            None => closing,
        };
        self.sessions.closing_by_user().into_iter().map(called).collect()
    }

    /// Start an application that the user wants, by its key.  Takes a
    /// moment; a game may have to wait for the one before it, which
    /// [`Apps::waiting`] tells.
    pub fn launch(&self, key: &str) -> Result<(), String> {
        self.apps.know(key);
        let _changing = lock(&self.apps.changing);
        let library = &self.apps.library;
        let Some(application) = library.application(key) else { return self.start_now(key) };
        let name = application.name.clone();
        if self.apps.waiting().is_some_and(|waiting| application.is_called(&waiting.key)) || self.is_starting(&application) {
            tracing::info!(key, "it is being started already, so this start is left out");
            return Ok(());
        }
        let runs = |s: &openvrx_ipc::status::SessionSummary| {
            s.state != SessionState::Stopping && application.runs_as(&s.app_key, program_of(s.pid).as_deref())
        };
        if self.sessions.application_sessions().iter().any(runs) {
            return Err(format!("{name} is already running."));
        }
        self.sessions.launch_asked(&application.key, &name);
        if !self.settings.current().games.close_running || !library.expects_world(key) {
            let may_draw = library.may_draw_world(key);
            self.start_now(key)?;
            if may_draw {
                self.prefer(&name);
            }
            return Ok(());
        }
        // Nothing is closed for something that can't start.
        self.apps.with_known(key, |library| library.check(key, self.apps.files()))?;
        let mut pids = self.sessions.make_room(&name);
        pids.extend(self.close_starting(&name));
        let Some((closing, step)) = self.sessions.still_leaving(&pids) else {
            *lock(&self.apps.waiting) = None;
            return self.start_now(key);
        };
        let runs_the_same = |pid: &u32| program_of(*pid).zip(application.program.as_deref()).is_some_and(|(old, new)| is_same_file(&old, new));
        let grace = if pids.iter().any(runs_the_same) { GRACE_SAME } else { GRACE };
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        tracing::info!(key, closing, "it starts when the game before it has closed");
        let shown = WaitingStart { key: application.key, name, closing, step };
        *lock(&self.apps.waiting) = Some(Waiting { number, pids, shown });
        let daemon = self.me.clone();
        let wait = move || {
            let start = Instant::now();
            loop {
                std::thread::sleep(LOOK);
                let Some(daemon) = daemon.upgrade() else { return };
                if !daemon.wait_on(number, start, grace) {
                    return;
                }
            }
        };
        std::thread::Builder::new().name("next-game".into()).spawn(wait).map(|_| ()).or_else(|error| {
            tracing::warn!(%error, "nobody can wait for the game that runs, so the next one starts at once");
            *lock(&self.apps.waiting) = None;
            self.start_now(key)
        })
    }

    /// The user has started something else that may be a game, `name`: the
    /// one that waits doesn't start.  What was to make room for it still goes.
    fn prefer(&self, name: &str) {
        let Some(waiting) = lock(&self.apps.waiting).take() else { return };
        tracing::info!(key = waiting.shown.key, name, "the game that waited doesn't start, because the user picked another program");
        self.tell(format!("{} doesn't start, because you started {name}.", waiting.shown.name));
    }

    /// Whether the user has just started this, and it hasn't used OpenVRX
    /// yet.
    fn is_starting(&self, application: &openvrx_apps::Application) -> bool {
        let is_it = |l: &Arc<Started>| application.is_called(&l.key) && !l.has_ended();
        let starting = lock(&self.apps.starting).iter().find(|l| is_it(l)).cloned();
        // One that is being closed doesn't count: the user came back to it.
        starting.is_some_and(|l| l.process().is_none_or(|pid| self.sessions.still_leaving(&[pid]).is_none()))
    }

    /// Close games that were started and haven't used OpenVRX yet.  Returns
    /// their processes.  Those that Steam starts can't be closed yet, which
    /// the user is told.
    fn close_starting(&self, room_for: &str) -> Vec<u32> {
        let starting = lock(&self.apps.starting).clone();
        let games = starting.iter().filter(|l| !l.has_ended() && self.apps.library.expects_world(&l.key));
        let name = |key: &str| self.apps.library.application(key).map_or_else(|| key.to_owned(), |application| application.name);
        let close = |l: &Arc<Started>| {
            let name = name(&l.key);
            if l.by_steam() {
                self.tell(format!("Steam is still starting {name}, which OpenVRX can't stop. Stop it in Steam if you want to use {room_for}."));
                return None;
            }
            l.process().filter(|pid| self.sessions.close_started(*pid, &name, room_for))
        };
        games.filter_map(close).collect()
    }

    /// Look after the game that waits: start it when the way is free.  False
    /// when there is nothing more to wait for.
    fn wait_on(&self, number: u64, since: Instant, grace: Duration) -> bool {
        if self.is_ending() {
            *lock(&self.apps.waiting) = None;
            return false;
        }
        {
            let mut waiting = lock(&self.apps.waiting);
            let Some(waiting) = waiting.as_mut().filter(|w| w.number == number) else { return false };
            if let Some((closing, step)) = self.sessions.still_leaving(&waiting.pids) {
                // It asks the user something, or saves: it says when that
                // takes too long.
                if step == ClosingStep::MoreTime || since.elapsed() < grace {
                    (waiting.shown.closing, waiting.shown.step) = (closing, step);
                    return true;
                }
                tracing::info!(key = waiting.shown.key, closing, "it starts now, although the game before it is still closing");
            }
        }
        // Whoever takes it back meanwhile comes first.
        let _changing = lock(&self.apps.changing);
        let waiting = lock(&self.apps.waiting).take_if(|w| w.number == number);
        if let Some(waiting) = waiting {
            tracing::info!(key = waiting.shown.key, waited_ms = since.elapsed().as_millis() as u64, "the game that waited starts");
            if let Err(problem) = self.start_now(&waiting.shown.key) {
                self.tell(format!("{} can't be started: {problem}", waiting.shown.name));
            }
        }
        false
    }

    /// Take back a game that waits.  The one that was to go has been asked to
    /// quit, but isn't closed any further.  False when it doesn't wait.
    pub(super) fn stop_waiting(&self, key: &str) -> bool {
        let application = self.apps.library.application(key);
        let is_it = |waiting: &mut Waiting| waiting.shown.key == key || application.as_ref().is_some_and(|a| a.is_called(&waiting.shown.key));
        let Some(waiting) = lock(&self.apps.waiting).take_if(is_it) else { return false };
        tracing::info!(key, "the user took back a start before it began");
        self.sessions.leave_alone(&waiting.pids);
        true
    }
}

#[cfg(windows)]
fn is_same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// A program may be started through a link to it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_same_file(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    real(a) == real(b)
}
