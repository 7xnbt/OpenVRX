//! Closing the game that runs when another one starts.
//!
//! As in SteamVR there is one game at a time, and starting the next one
//! closes it.  Asking alone isn't enough: many games don't listen, and others
//! leave VR and go on in their window, on the same graphics card.  So a game
//! that is being closed goes through steps until its process is gone
//! ([`Patience`] says how long each may take):
//!
//! 1. it is asked to quit, the way VR runtimes do;
//! 2. the windows it shows are asked to close, as by Alt+F4;
//! 3. its process is ended.
//!
//! OpenVR's programs can answer the first step (`AcknowledgeQuit_*`) and get
//! more time, but not without end.
//!
//! What the user made with a program must not be lost.  One that shows
//! another window once it was asked to quit probably asks something, so it
//! gets time for the answer, and that window isn't asked to close.  And one
//! that did what it was asked and left VR may be a program for the desktop
//! too, which may ask inside its own window: its process is only ended if it
//! is known to be a game ([`Host::is_game`]) or doesn't react any more, and
//! not at all if it was the user who made it quit.  Once it has been out of
//! VR for a while it is no game that runs.
//!
//! [`Host::is_game`]: super::Host::is_game
//!
//! A program that the user makes quit is only asked, whatever it does then:
//! nothing ends it by itself.  The user sees that it is still there
//! ([`SessionManager::closing_by_user`]), and may have its process ended when
//! it has had its time ([`SessionManager::end_by_user`]).
//!
//! On Linux nobody knows the windows of other programs, so their process is
//! asked to end instead (`SIGTERM`), which most do at once and without a
//! question to the user.  One that has left VR may have something to ask, so it
//! isn't even asked to end unless it is known to be a game.
//!
//! Only programs that draw the world are closed, never overlays and tools.
//! The new game's own family is left alone, since a launcher may be a VR
//! program too.  That a game started the runtime, and the runtime the next
//! game, makes them no family.  And a program that starts itself again is only asked, as is
//! everything when the user has switched this off
//! ([`openvrx_config::GamesConfig`]).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_core::events::{NotificationLevel, RuntimeEvent};
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppKind, AppResponse};
use openvrx_ipc::switching::{self, ClosingStep};

use super::sessions::{go_on, stop, Session};
use super::{Answer, Inner, SessionManager};
use crate::lock;
use crate::process::{program_of, Families, RunningProcess, WindowNumber, STEAM, SYSTEM, WINDOWS_ARE_UNKNOWN};

/// How long a game may take to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patience {
    /// From asking it to quit until its windows are closed.
    pub before_windows: Duration,
    /// From there until its process is ended.  Games save in this time.
    pub before_end: Duration,
    /// What one gets that says it is quitting, from when it says so.
    pub quitting: Duration,
    /// The same for one that asks the user something first.
    pub asks_user: Duration,
    /// No game gets more time than this from when it was asked, whatever it
    /// says, before the steps go on.
    pub longest: Duration,
    /// So long after its last session, a program that was only asked to quit
    /// still counts as a game that might have to go.
    pub remembered: Duration,
    /// So long after the user asked one to quit, they may have it ended.
    pub before_user_ends: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        let s = Duration::from_secs;
        Self { before_windows: s(5), before_end: s(10), quitting: s(20), asks_user: s(45), longest: s(90), remembered: s(30), before_user_ends: s(8) }
    }
}

/// What is to be done to a game that hasn't gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    CloseWindows,
    End,
}

/// When a game that is being closed gets the next step.
#[derive(Debug, Clone)]
struct Timetable {
    patience: Patience,
    asked: Instant,
    step: ClosingStep,
    /// When the next step is due; `None` after the last one.
    due: Option<Instant>,
}

impl Timetable {
    /// For one that is asked to quit now.
    fn asked(now: Instant, patience: Patience) -> Self {
        Self { patience, asked: now, step: ClosingStep::Asked, due: Some(now + patience.before_windows) }
    }

    /// For one that can't be asked, because it hasn't got as far as using VR.
    fn not_asked(now: Instant, patience: Patience) -> Self {
        Self { due: Some(now), ..Self::asked(now, patience) }
    }

    /// It says that it needs time.
    fn more_time(&mut self, now: Instant, asks_user: bool) {
        let more = if asks_user { self.patience.asks_user } else { self.patience.quitting };
        let wanted = (now + more).min(self.asked + self.patience.longest);
        if let Some(due) = self.due.as_mut().filter(|due| **due < wanted) {
            *due = wanted;
            self.step = ClosingStep::MoreTime;
        }
    }

    /// It asks the user something instead of closing: what was to be done now
    /// has time.
    fn put_off(&mut self, now: Instant) {
        (self.step, self.due) = (ClosingStep::MoreTime, Some(now + self.patience.asks_user));
    }

    /// What is to be done now, if anything.  The step counts as done.
    fn next(&mut self, now: Instant, windows_closed: &mut bool) -> Option<Act> {
        if self.due.is_none_or(|due| due > now) {
            return None;
        }
        if *windows_closed {
            (self.step, self.due) = (ClosingStep::Ended, None);
            return Some(Act::End);
        }
        *windows_closed = true;
        (self.step, self.due) = (ClosingStep::Windows, Some(now + self.patience.before_end));
        Some(Act::CloseWindows)
    }
}

/// A program that was asked to quit and whose process still runs.
pub(super) struct Leaving {
    process: Arc<RunningProcess>,
    name: String,
    /// The key it had, if that is known.
    key: String,
    /// When the user asked it to quit, if it was the user and no other game.
    by_user: Option<Instant>,
    /// It was started and hasn't been in VR since.
    starting: bool,
    /// When it was asked to quit, or was to go before it could be asked.
    asked: Instant,
    /// The windows it had then, and later those that were asked to close:
    /// any other one is a question.  `None` if the system doesn't tell.
    windows: Option<BTreeSet<WindowNumber>>,
    /// Since when it has no session.
    out_of_vr: Option<Instant>,
    /// `None` for one that was only asked, and may stay.
    closing: Option<Closing>,
}

struct Closing {
    timetable: Timetable,
    windows_closed: bool,
    /// It got time because it said that it asks the user something.
    said_it_asks: bool,
    /// It got its time to ask the user something, and did.
    has_asked: bool,
    /// The sessions that were told to stop for this.
    stopped: Vec<u32>,
    /// Name of the game it makes room for.
    room_for: String,
}

impl Closing {
    fn new(timetable: Timetable, room_for: &str) -> Self {
        Self { timetable, windows_closed: false, said_it_asks: false, has_asked: false, stopped: Vec::new(), room_for: room_for.to_owned() }
    }
}

/// Which windows of a program are questions to the user, before its windows
/// are asked to close.  `before`: those it had when it was asked to quit.
fn questions(before: &BTreeSet<WindowNumber>, now: &BTreeSet<WindowNumber>) -> BTreeSet<WindowNumber> {
    // One without any of its old windows has changed them for others, as from
    // VR to the desktop, or was only starting.  Then only one that belongs to
    // another is a question.
    let others = before.is_disjoint(now);
    now.difference(before).filter(|window| !others || window.belongs_to_another()).copied().collect()
}

/// The windows of a program; `None` if the system doesn't tell.
fn windows_of(process: &RunningProcess, name: &str) -> Option<BTreeSet<WindowNumber>> {
    if WINDOWS_ARE_UNKNOWN {
        return None;
    }
    process.windows().inspect_err(|error| tracing::warn!(app = name, %error, "its windows can't be looked at")).ok()
}

/// A program that draws the world, or did, and might have to go.
struct Candidate {
    pid: u32,
    name: String,
    key: String,
    process: Option<Arc<RunningProcess>>,
}

/// What happens to one whose time is over.
enum Next {
    /// Its process is ended.
    End,
    /// It gets time for the user's answer.
    Wait,
    /// It stays.
    Spare,
}

/// What happens to a [`Candidate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// It is closed, step by step.
    Close,
    /// It is only asked to quit.
    Ask,
    /// Nothing.
    Spare,
}

/// The program that takes over.
struct Newcomer {
    pid: u32,
    name: String,
    key: String,
    program: Option<PathBuf>,
}

/// Letter case doesn't tell files apart.
fn same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Whether two processes are the same application, one of them started again
/// under another number: the same program, or one that was given the same
/// key.  Programs that nobody gave a key are called like their file, and there
/// may be another one with that name.
fn same_application(old: (&str, Option<&Path>), new: (&str, Option<&Path>)) -> bool {
    if old.1.zip(new.1).is_some_and(|(old, new)| same_file(old, new)) {
        return true;
    }
    let is_file_name = new.1.and_then(Path::file_name).is_some_and(|file| file.to_string_lossy().to_lowercase() == new.0.to_lowercase());
    old.0 == new.0 && !is_file_name
}

/// `own`: OpenVRX's processes.  Who was started through them isn't related.
fn judge(old: &Candidate, new: &Newcomer, families: Option<&Families>, own: &[u32]) -> Verdict {
    // Several programs in one process, or somebody whose process nobody
    // knows: this one must never end itself.
    let Some(process) = old.process.as_ref().filter(|_| old.pid != std::process::id()) else { return Verdict::Ask };
    let Some(families) = families else { return Verdict::Ask };
    if families.are_related(old.pid, new.pid, own) {
        return Verdict::Spare;
    }
    let program = process.program();
    if program.as_deref().and_then(Path::file_name).is_some_and(|name| name.eq_ignore_ascii_case(STEAM)) {
        return Verdict::Spare;
    }
    if same_application((&old.key, program.as_deref()), (&new.key, new.program.as_deref())) {
        return Verdict::Ask;
    }
    Verdict::Close
}

/// Those that draw the world and those that did and still run, without
/// `except`.  Every process once.
fn candidates(inner: &Inner, except: Option<(u32, u32)>) -> Vec<Candidate> {
    let draws = |s: &&Session| s.request.kind == AppKind::Scene && !s.trusted;
    // Of two that open their sessions at the same time, the newer one counts.
    let older = |id: u32, s: &Session| except.is_none_or(|(newest, pid)| id < newest && s.pid != pid);
    let sessions = inner.sessions.iter().filter(|(id, s)| draws(s) && older(**id, s)).map(|(_, session)| Candidate {
        pid: session.pid,
        name: session.request.name.clone(),
        key: session.request.app_key.clone(),
        process: session.running.clone(),
    });
    let others = inner.leaving.iter().filter(|l| except.is_none_or(|(_, pid)| l.process.pid() != pid)).map(|leaving| Candidate {
        pid: leaving.process.pid(),
        name: leaving.name.clone(),
        key: leaving.key.clone(),
        process: Some(Arc::clone(&leaving.process)),
    });
    let mut all: Vec<Candidate> = Vec::new();
    for candidate in sessions.chain(others) {
        if !all.iter().any(|known| known.pid == candidate.pid) {
            all.push(candidate);
        }
    }
    all
}

/// Note that a program is asked to quit, and what happens if it doesn't.  To
/// be called before it can know, so that its windows are those from before.
fn note(inner: &mut Inner, process: &Arc<RunningProcess>, name: &str, key: &str, closing: Option<Closing>) {
    match inner.leaving.iter_mut().find(|l| l.process.pid() == process.pid()) {
        Some(known) => match (&mut known.closing, closing) {
            // The steps of one that is being closed already go on.
            (Some(known), Some(new)) => known.room_for = new.room_for,
            (Some(_), None) => {}
            (old, new) => {
                *old = new;
                // It goes on since then, and what it shows now is its own.
                if known.asked.elapsed() > inner.patience.longest {
                    (known.asked, known.windows) = (Instant::now(), windows_of(process, name));
                }
            }
        },
        None => inner.leaving.push(Leaving {
            starting: false,
            asked: Instant::now(),
            windows: windows_of(process, name),
            process: Arc::clone(process),
            name: name.to_owned(),
            key: key.to_owned(),
            by_user: None,
            out_of_vr: None,
            closing,
        }),
    }
}

/// Note that the user wants a program to quit.  Nothing more happens to it
/// until another game starts.
pub(super) fn note_asked(inner: &mut Inner, session: u32) {
    let Some(record) = inner.sessions.get(&session).filter(|s| s.request.kind == AppKind::Scene && !s.trusted) else { return };
    // Asking again doesn't give it more time, but one that the user came back
    // to begins anew.
    let again = record.stopping;
    if let Some(process) = record.running.clone() {
        let (name, key) = (record.request.name.clone(), record.request.app_key.clone());
        note(inner, &process, &name, &key, None);
        if let Some(leaving) = inner.leaving.iter_mut().find(|l| l.process.pid() == process.pid() && l.closing.is_none()) {
            leaving.by_user = leaving.by_user.filter(|_| again).or(Some(Instant::now()));
        }
    }
}

/// Since when a program should be gone because the user asked it to quit.
/// `None` for all others: those that go on because the user came back to
/// them, that make room for another game, that have ended, and this process.
fn user_waits_since(inner: &Inner, leaving: &Leaving) -> Option<Instant> {
    let pid = leaving.process.pid();
    let goes_on = inner.sessions.values().any(|s| s.pid == pid && s.request.kind == AppKind::Scene && !s.stopping);
    let waits = leaving.closing.is_none() && !goes_on && pid != std::process::id() && !leaving.process.has_ended();
    leaving.by_user.filter(|_| waits)
}

/// Whether a process is being closed.
fn is_being_closed(inner: &Inner, pid: u32) -> bool {
    inner.leaving.iter().any(|l| l.process.pid() == pid && l.closing.is_some())
}

/// A program opens the session `id`.  One that is being closed doesn't get
/// the user back with that, unless what it makes room for is taken back.  One
/// that was only asked to quit does, and that they asked is over: when it
/// leaves VR later, it does so by itself.
pub(super) fn keep_out(inner: &mut Inner, id: u32, session: &mut Session) {
    let Some(leaving) = inner.leaving.iter_mut().find(|l| l.process.pid() == session.pid) else { return };
    if let Some(closing) = &mut leaving.closing {
        stop(session);
        closing.stopped.push(id);
    } else if session.request.kind == AppKind::Scene && !session.trusted {
        leaving.by_user = None;
    }
}

/// Stop closing what is still there.
pub(super) fn leave_all_alone(inner: &mut Inner) {
    inner.leaving.iter_mut().for_each(|l| l.closing = None);
}

impl SessionManager {
    /// Give games more or less time to close.
    pub fn set_patience(&self, patience: Patience) {
        lock(&self.inner).patience = patience;
    }

    /// The game `name` is about to be started: begin to close the one that
    /// runs.  Returns the processes that are on their way out, for
    /// [`still_leaving`](Self::still_leaving); none when the user wants games
    /// left alone, or nothing runs.
    pub fn make_room(&self, name: &str) -> Vec<u32> {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        if !inner.config.games.close_running {
            return Vec::new();
        }
        let old = candidates(inner, None).into_iter().filter(|c| c.pid != std::process::id());
        let mut leaving = Vec::new();
        for candidate in old {
            let Some(process) = &candidate.process else {
                tracing::warn!(
                    app = candidate.name,
                    pid = candidate.pid,
                    "{SYSTEM} doesn't let OpenVRX look at this program, so it is only asked to quit when the next one uses VR"
                );
                continue;
            };
            self.begin_closing(inner, &candidate, process, name);
            leaving.push(candidate.pid);
        }
        leaving
    }

    /// The programs that the user asked to quit and that are still there, the
    /// last one first.
    pub fn closing_by_user(&self) -> Vec<switching::Closing> {
        let inner = lock(&self.inner);
        let waits = inner.leaving.iter().filter_map(|l| Some((user_waits_since(&inner, l)?, l)));
        let mut all: Vec<(Instant, &Leaving)> = waits.collect();
        all.sort_by_key(|(since, _)| std::cmp::Reverse(*since));
        let describe = |(since, leaving): (Instant, &Leaving)| {
            let pid = leaving.process.pid();
            switching::Closing {
                pid,
                key: leaving.key.clone(),
                name: leaving.name.clone(),
                seconds: since.elapsed().as_secs().try_into().unwrap_or(u32::MAX),
                in_vr: inner.sessions.values().any(|s| s.pid == pid),
                can_end: since.elapsed() >= inner.patience.before_user_ends,
            }
        };
        all.into_iter().map(describe).collect()
    }

    /// End the process of a program that the user asked to quit, because they
    /// want that now.  Any other process is refused, and so is one that has
    /// only just been asked.
    pub fn end_by_user(&self, pid: u32) -> Result<(), String> {
        let (process, name) = {
            let inner = lock(&self.inner);
            let asked = inner.leaving.iter().filter(|l| l.process.pid() == pid).find_map(|l| Some((user_waits_since(&inner, l)?, l)));
            let Some((since, leaving)) = asked else { return Err("It isn't being closed any more, so it wasn't ended.".into()) };
            if since.elapsed() < inner.patience.before_user_ends {
                return Err(format!("{} was only just asked to quit. Give it a few seconds.", leaving.name));
            }
            (Arc::clone(&leaving.process), leaving.name.clone())
        };
        process.end().map_err(|error| {
            tracing::warn!(app = name, pid, %error, "the user wants it ended, but its process can't be");
            format!("{SYSTEM} doesn't let OpenVRX end {name} ({error}). Close it on the PC.")
        })?;
        tracing::warn!(app = name, pid, "it didn't quit, so the user had its process ended");
        Ok(())
    }

    /// Close a program that was started and hasn't used VR yet, because the
    /// user wants the game `room_for` instead.  Returns whether it runs.
    pub fn close_started(&self, pid: u32, name: &str, room_for: &str) -> bool {
        let Some(process) = RunningProcess::open(pid).filter(|p| pid != std::process::id() && !p.has_ended()) else { return false };
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        tracing::info!(app = name, pid, room_for, "closing a program that was still starting, because another one starts");
        let closing = Closing::new(Timetable::not_asked(Instant::now(), inner.patience), room_for);
        note(inner, &Arc::new(process), name, "", Some(closing));
        let in_vr = inner.sessions.values().any(|s| s.pid == pid);
        inner.leaving.iter_mut().filter(|l| l.process.pid() == pid && !in_vr).for_each(|l| l.starting = true);
        true
    }

    /// Ask a program to quit, and see to it that it goes.
    fn begin_closing(&self, inner: &mut Inner, old: &Candidate, process: &Arc<RunningProcess>, room_for: &str) {
        if !is_being_closed(inner, old.pid) {
            tracing::info!(app = old.name, pid = old.pid, room_for, "closing the program that runs, because another one starts: asking it to quit");
        }
        let closing = Closing::new(Timetable::asked(Instant::now(), inner.patience), room_for);
        note(inner, process, &old.name, &old.key, Some(closing));
        let going_on = inner.sessions.iter_mut().filter(|(_, s)| s.pid == old.pid && !s.stopping);
        let stopped: Vec<u32> = going_on.map(|(id, session)| (*id, stop(session)).0).collect();
        if let Some(leaving) = inner.leaving.iter_mut().find(|l| l.process.pid() == old.pid && !stopped.is_empty()) {
            // The user has come back to it since they made it quit.
            leaving.by_user = None;
            leaving.closing.iter_mut().for_each(|closing| closing.stopped.extend(&stopped));
        }
    }

    /// The first of these processes that is still being closed: its name, and
    /// how far that is.
    pub fn still_leaving(&self, pids: &[u32]) -> Option<(String, ClosingStep)> {
        let inner = lock(&self.inner);
        let mut leaving = inner.leaving.iter().filter(|l| pids.contains(&l.process.pid()) && !l.process.has_ended());
        leaving.find_map(|l| Some((l.name.clone(), l.closing.as_ref()?.timetable.step)))
    }

    /// Don't go on closing these: what they were to make room for doesn't
    /// come.  They have been asked to quit all the same, but who stays is
    /// shown again.
    pub fn leave_alone(&self, pids: &[u32]) {
        let shown = {
            let mut guard = lock(&self.inner);
            let inner = &mut *guard;
            for leaving in inner.leaving.iter_mut().filter(|l| pids.contains(&l.process.pid())) {
                let Some(closing) = leaving.closing.take() else { continue };
                tracing::info!(app = leaving.name, pid = leaving.process.pid(), "it isn't closed any further");
                // Not what somebody else told to stop.
                for id in closing.stopped {
                    if let Some(session) = inner.sessions.get_mut(&id) {
                        go_on(session);
                    }
                }
            }
            self.choose_scene(inner)
        };
        if let (Some(scene), Some(compositor)) = (shown, self.compositor()) {
            compositor.show_scene(scene);
        }
        self.update_states();
    }

    /// Give up closing a process.
    fn give_up(&self, pid: u32) {
        for leaving in lock(&self.inner).leaving.iter_mut().filter(|l| l.process.pid() == pid) {
            leaving.closing = None;
        }
    }

    /// A program that draws the world has opened the session `id`: the others
    /// go.
    pub(super) fn displace_others(&self, id: u32) {
        let (new, old, close, own) = {
            let inner = lock(&self.inner);
            let Some(session) = inner.sessions.get(&id).filter(|s| s.request.kind == AppKind::Scene && !s.stopping) else { return };
            let program = session.running.as_ref().map_or_else(|| program_of(session.pid), |process| process.program());
            let new = Newcomer { pid: session.pid, name: session.request.name.clone(), key: session.request.app_key.clone(), program };
            let old = candidates(&inner, Some((id, session.pid)));
            let trusted = inner.sessions.values().filter(|s| s.trusted).map(|s| s.pid);
            let own: Vec<u32> = trusted.chain([std::process::id()]).collect();
            (new, old, inner.config.games.close_running, own)
        };
        if old.is_empty() {
            return;
        }
        // Without the list nobody knows what belongs together.
        let look =
            || Families::look().inspect_err(|error| tracing::warn!(%error, "the processes can't be listed, so programs are only asked to quit")).ok();
        let families = if close { look() } else { None };
        let verdicts: Vec<Verdict> = old.iter().map(|old| judge(old, &new, families.as_ref(), &own)).collect();
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        for (old, verdict) in old.iter().zip(verdicts) {
            let is_asked = !inner.sessions.values().any(|s| s.pid == old.pid && !s.stopping);
            match (verdict, &old.process) {
                (Verdict::Close, Some(process)) => self.begin_closing(inner, old, process, &new.name),
                (Verdict::Spare, _) => {
                    tracing::info!(app = old.name, pid = old.pid, new = new.name, "another program takes over; this one belongs to it and stays");
                }
                _ if is_asked => {}
                (_, process) => {
                    tracing::info!(app = old.name, "another program takes over; asking this one to quit");
                    if let Some(process) = process.as_ref().filter(|_| old.pid != std::process::id()) {
                        note(inner, process, &old.name, &old.key, None);
                    }
                    inner.sessions.values_mut().filter(|s| s.pid == old.pid && !s.stopping).for_each(stop);
                }
            }
        }
    }

    /// A program has heard that it is to quit.
    pub(super) fn quit_acknowledged(&self, client: &ClientIdentity, asks_user: bool) -> Answer {
        let mut inner = lock(&self.inner);
        let leaving = inner.leaving.iter_mut().find(|l| Some(l.process.pid()) == client.pid);
        if let Some(Leaving { name, closing: Some(closing), .. }) = leaving {
            tracing::info!(app = *name, asks_user, "it knows that it is to quit and gets more time");
            closing.timetable.more_time(Instant::now(), asks_user);
            closing.said_it_asks |= asks_user;
        }
        Ok(AppResponse::Done)
    }

    /// Do what is due to programs that are being closed.
    pub(super) fn follow_leaving(&self, now: Instant) {
        let due: Vec<(Arc<RunningProcess>, String, String, Act)> = {
            let mut guard = lock(&self.inner);
            let inner = &mut *guard;
            if inner.leaving.is_empty() {
                return;
            }
            let (sessions, remembered) = (&inner.sessions, inner.patience.remembered);
            inner.leaving.retain_mut(|l| {
                let in_vr = sessions.values().any(|s| s.pid == l.process.pid());
                l.out_of_vr = if in_vr { None } else { l.out_of_vr.or(Some(now)) };
                l.starting &= !in_vr;
                let forgotten = l.closing.is_none() && l.out_of_vr.is_some_and(|since| now.saturating_duration_since(since) >= remembered);
                if forgotten {
                    tracing::info!(app = l.name, pid = l.process.pid(), "it goes on without VR, so it doesn't have to make room for games any more");
                    return false;
                }
                let ended = l.process.has_ended();
                if let (true, Some(closing)) = (ended, &l.closing) {
                    let took_ms = now.saturating_duration_since(closing.timetable.asked).as_millis() as u64;
                    tracing::info!(app = l.name, pid = l.process.pid(), took_ms, step = ?closing.timetable.step, "the program has closed");
                }
                !ended
            });
            let next = |l: &mut Leaving| {
                let closing = l.closing.as_mut()?;
                let act = closing.timetable.next(now, &mut closing.windows_closed)?;
                Some((Arc::clone(&l.process), l.name.clone(), closing.room_for.clone(), act))
            };
            inner.leaving.iter_mut().filter_map(next).collect()
        };
        for (process, name, room_for, act) in due {
            match act {
                Act::CloseWindows => self.close_windows(&process, &name, &room_for),
                Act::End => self.end_process(&process, &name, &room_for),
            }
        }
    }

    /// Ask the windows of a program that hasn't closed to do so, but not
    /// those with which it asks the user something.  The first time it asks,
    /// all of them have time.
    fn close_windows(&self, process: &RunningProcess, name: &str, room_for: &str) {
        if WINDOWS_ARE_UNKNOWN {
            return self.ask_to_end(process, name);
        }
        let windows = windows_of(process, name);
        let asked = self.with_closing(process.pid(), |leaving, closing| {
            let questions = leaving.windows.as_ref().zip(windows.as_ref()).map(|(before, now)| questions(before, now)).unwrap_or_default();
            if !questions.is_empty() && !std::mem::replace(&mut closing.has_asked, true) && !closing.said_it_asks {
                closing.timetable.put_off(Instant::now());
                closing.windows_closed = false;
                return None;
            }
            leaving.windows = windows.map(|windows| &windows - &questions);
            Some(questions)
        });
        // Somebody may have taken it back meanwhile.
        let Some(asked) = asked else { return };
        let Some(questions) = asked else { return self.tell_it_asks(process, name, room_for) };
        match process.close_windows(&questions) {
            Ok(0) => tracing::info!(app = name, pid = process.pid(), "it hasn't closed, and has no window that could be asked to"),
            Ok(windows) => {
                tracing::info!(app = name, pid = process.pid(), windows, "it hasn't closed, so its windows are asked to");
            }
            Err(error) => tracing::warn!(app = name, pid = process.pid(), %error, "its windows can't be asked to close"),
        }
    }

    /// The same where a program has no windows that anybody knows of: its
    /// process is asked to end, unless the user may lose something with it.
    fn ask_to_end(&self, process: &RunningProcess, name: &str) {
        let left_vr = self.with_closing(process.pid(), |leaving, _| (leaving.key.clone(), leaving.out_of_vr.is_some() && !leaving.starting));
        // Somebody may have taken it back meanwhile.
        let Some((key, left_vr)) = left_vr else { return };
        if left_vr && !self.host.is_game(&key) {
            tracing::info!(app = name, pid = process.pid(), "it has left VR and may have something to ask, so it isn't asked to end");
            return;
        }
        match process.close_windows(&BTreeSet::new()) {
            Ok(_) => tracing::info!(app = name, pid = process.pid(), "it hasn't closed, so it is asked to end"),
            Err(error) => tracing::warn!(app = name, pid = process.pid(), %error, "it can't be asked to end"),
        }
    }

    fn tell_it_asks(&self, process: &RunningProcess, name: &str, room_for: &str) {
        tracing::info!(app = name, pid = process.pid(), "it shows another window instead of closing, so the user gets time to answer it");
        self.tell_user(NotificationLevel::Warning, format!("{name} asks something on the PC before it closes to make room for {room_for}."), true);
    }

    /// Look at a process that is being closed, if it still is.
    fn with_closing<T>(&self, pid: u32, look: impl FnOnce(&mut Leaving, &mut Closing) -> T) -> Option<T> {
        let mut inner = lock(&self.inner);
        let leaving = inner.leaving.iter_mut().find(|l| l.process.pid() == pid)?;
        let mut closing = leaving.closing.take()?;
        let seen = look(leaving, &mut closing);
        leaving.closing = Some(closing);
        Some(seen)
    }

    /// Whether the process of a program that hasn't closed may be ended now.
    /// If not, whatever happens instead is done.
    fn may_end(&self, process: &RunningProcess, name: &str, room_for: &str) -> bool {
        let windows = windows_of(process, name).unwrap_or_default();
        let Some(key) = self.with_closing(process.pid(), |leaving, _| leaving.key.clone()) else { return false };
        // It may ask in the window it always had.
        let may_ask = !self.host.is_game(&key) && (WINDOWS_ARE_UNKNOWN || windows.iter().any(WindowNumber::reacts));
        let next = self.with_closing(process.pid(), |leaving, closing| {
            let asks = leaving.windows.as_ref().is_some_and(|known| !windows.is_subset(known));
            if asks && !std::mem::replace(&mut closing.has_asked, true) {
                closing.timetable.put_off(Instant::now());
                return Next::Wait;
            }
            let stays = asks || leaving.by_user.is_some() || may_ask && !leaving.starting;
            if leaving.out_of_vr.is_some() && stays { Next::Spare } else { Next::End }
        });
        match next {
            Some(Next::End) => return true,
            Some(Next::Wait) => self.tell_it_asks(process, name, room_for),
            Some(Next::Spare) => {
                tracing::info!(app = name, pid = process.pid(), "it is still open, but it has left VR, so it stays");
                self.give_up(process.pid());
                self.tell_user(NotificationLevel::Warning, format!("{name} has left VR and is still open on the PC."), false);
            }
            // Somebody took it back meanwhile.
            None => {}
        }
        false
    }

    fn end_process(&self, process: &RunningProcess, name: &str, room_for: &str) {
        if !self.may_end(process, name, room_for) {
            return;
        }
        let (text, needs_the_user) = match process.end() {
            Ok(()) => {
                tracing::warn!(app = name, pid = process.pid(), "it still hasn't closed, so its process was ended");
                (format!("{name} didn't close and was ended to make room for {room_for}."), false)
            }
            Err(error) => {
                tracing::warn!(app = name, pid = process.pid(), %error, "its process can't be ended");
                self.give_up(process.pid());
                (format!("{name} didn't close, and {SYSTEM} doesn't let OpenVRX end it ({error}). Close it on the PC."), true)
            }
        };
        self.tell_user(NotificationLevel::Warning, text, needs_the_user);
    }

    /// Tell the user something on the PC, and in the headset too if they
    /// have to do something: they are about to enter a game there.
    fn tell_user(&self, level: NotificationLevel, text: String, needs_the_user: bool) {
        if needs_the_user {
            self.passing_notice("OpenVRX", &text);
        }
        self.runtime.events().publish(RuntimeEvent::Notification { level, text });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    /// What happens, second by second, until everything is done.
    fn steps(mut timetable: Timetable, asked: Instant, answers: &[(u32, bool)]) -> Vec<(u32, Act)> {
        let (mut done, mut windows_closed) = (Vec::new(), false);
        for second in 0..400 {
            let now = asked + second * S;
            for (_, asks_user) in answers.iter().filter(|(at, _)| *at == second) {
                timetable.more_time(now, *asks_user);
            }
            done.extend(timetable.next(now, &mut windows_closed).map(|act| (second, act)));
        }
        done
    }

    #[test]
    fn a_game_that_ignores_everything_has_time_to_save_and_goes_in_the_end() {
        let now = Instant::now();
        let ignored = steps(Timetable::asked(now, Patience::default()), now, &[]);
        assert_eq!(ignored, [(5, Act::CloseWindows), (15, Act::End)]);
        let starting = steps(Timetable::not_asked(now, Patience::default()), now, &[]);
        assert_eq!(starting, [(0, Act::CloseWindows), (10, Act::End)]);
    }

    #[test]
    fn one_that_asks_for_time_gets_it_but_not_without_end() {
        let now = Instant::now();
        let with = |answers: &[(u32, bool)]| steps(Timetable::asked(now, Patience::default()), now, answers);
        assert_eq!(with(&[(1, false)]), [(21, Act::CloseWindows), (31, Act::End)]);
        assert_eq!(with(&[(1, true)]), [(46, Act::CloseWindows), (56, Act::End)]);
        // One that says so every second.
        let always: Vec<(u32, bool)> = (0..400).map(|second| (second, true)).collect();
        assert_eq!(with(&always), [(90, Act::CloseWindows), (100, Act::End)]);
        // An answer never makes the time shorter.
        assert_eq!(with(&[(1, true), (2, false)]), [(46, Act::CloseWindows), (56, Act::End)]);
    }

    #[test]
    fn a_program_started_again_is_the_same_and_one_with_the_same_name_is_not() {
        fn same(old: (&str, &str), new: (&str, &str)) -> bool {
            same_application((old.0, Some(Path::new(old.1))), (new.0, Some(Path::new(new.1))))
        }
        assert!(same(("steam.app.1", "C:/Games/One/one.exe"), ("one.exe", "c:/games/ONE/One.exe")));
        // A launcher passes the key it was given on to the game.
        assert!(same(("steam.app.1", "C:/Games/One/launcher.exe"), ("steam.app.1", "C:/Games/One/bin/one.exe")));
        // Two copies of a game in different folders, which nobody gave a key.
        assert!(!same(("one.exe", "C:/Games/One/one.exe"), ("one.exe", "D:/Old One/One.exe")));
        assert!(!same(("steam.app.1", "C:/Games/One/one.exe"), ("steam.app.2", "C:/Games/Two/two.exe")));
    }

    #[test]
    fn this_process_is_never_closed() {
        let me = std::process::id();
        let old = Candidate { pid: me, name: "Me".into(), key: "me".into(), process: RunningProcess::open(me).map(Arc::new) };
        let new = Newcomer { pid: 0, name: "New".into(), key: "new".into(), program: None };
        assert!(old.process.is_some());
        assert_eq!(judge(&old, &new, Families::look().ok().as_ref(), &[me]), Verdict::Ask);
    }
}
