//! What a game's start consists of, for the log.
//!
//! Between the click and a game that runs smoothly lie several programs and
//! often minutes.  [`Launches`] notes when each step happened, and says it in
//! one line once the game draws steadily, or when it has gone before that:
//!
//! ```text
//! asked at 0.0 s, its process 0.1 s, VR 6.4 s, first picture 21.0 s, steady from 33.5 s; ...
//! ```
//!
//! Steam and others start games too; those are followed from the start of
//! their process.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use openvrx_ipc::session::{AppKind, SessionRequest};

use super::SessionManager;
use crate::lock;

/// Pictures come steadily when none is further from the last one than this
/// ...
const GAP: Duration = Duration::from_millis(250);
/// ... for so long.
const STEADY: Duration = Duration::from_secs(3);
/// A game that has left VR may come back within this time.
const AWAY: Duration = Duration::from_secs(60);
/// Nothing is waited for longer than this.
const LONGEST: Duration = Duration::from_secs(600);
/// Launches that are followed at once.
const MOST: usize = 8;

/// A start of a game that isn't over yet.
#[derive(Debug)]
struct Launch {
    key: String,
    name: String,
    /// When the user asked for it, if it was here.
    asked: Option<Instant>,
    /// Its process.
    pid: Option<u32>,
    /// When that started, unless it was long before it used VR.
    process: Option<Instant>,
    /// It has used VR without a picture of its own.  Tools do that, and games
    /// that look for a headset before they draw.
    only_looked: bool,
    /// When it first used VR.
    vr: Option<Instant>,
    /// The session it has.
    session: Option<u32>,
    /// When it left VR, while it is away.
    left: Option<Instant>,
    /// How often it has left VR and come back, and how long it was away.
    returns: u32,
    away: Duration,
    /// When its first picture was in the headset.
    shown: Option<Instant>,
    /// Pictures it has handed over, in this session and altogether, and when
    /// the last one came.
    frames: u64,
    total: u64,
    last_frame: Option<Instant>,
    /// Since when no picture was late, and how many there were before.
    even_since: Option<Instant>,
    before_even: u64,
    /// The longest time without a picture, after the first one.
    longest_gap: Duration,
}

impl Launch {
    fn new(key: &str, name: &str) -> Self {
        Self {
            key: key.to_owned(),
            name: name.to_owned(),
            asked: None,
            pid: None,
            process: None,
            only_looked: false,
            vr: None,
            session: None,
            left: None,
            returns: 0,
            away: Duration::ZERO,
            shown: None,
            frames: 0,
            total: 0,
            last_frame: None,
            even_since: None,
            before_even: 0,
            longest_gap: Duration::ZERO,
        }
    }

    /// When it began, as far as is known.
    fn began(&self) -> Option<Instant> {
        self.asked.or(self.process).or(self.vr)
    }

    /// The game has handed over `count` pictures in this session.
    fn count(&mut self, count: u64, now: Instant) {
        if count <= self.frames {
            return;
        }
        let gap = self.last_frame.map(|last| now.saturating_duration_since(last));
        self.longest_gap = self.longest_gap.max(gap.unwrap_or_default());
        if gap.is_none_or(|gap| gap > GAP) {
            (self.even_since, self.before_even) = (Some(now), self.total);
        }
        self.total += count - self.frames;
        (self.frames, self.last_frame) = (count, Some(now));
    }

    /// Since when it draws steadily, once it does.
    fn steady(&self, now: Instant) -> Option<Instant> {
        let (since, last) = (self.even_since?, self.last_frame?);
        let is_steady = last.saturating_duration_since(since) >= STEADY && now.saturating_duration_since(last) <= GAP;
        (is_steady && self.session.is_some()).then_some(since)
    }

    /// Everything in one line.
    fn describe(&self, end: &str) -> String {
        let began = self.began();
        let at = |when: Option<Instant>| match (began, when) {
            (Some(began), Some(when)) => format!("{:.1} s", when.saturating_duration_since(began).as_secs_f32()),
            _ => "never".to_owned(),
        };
        let mut line = if self.asked.is_some() { "asked at 0.0 s, ".to_owned() } else { "started by something else, ".to_owned() };
        // Writing to a text can't fail.
        if self.process.is_some() {
            let _ = write!(line, "its process {}, ", at(self.process));
        }
        let _ = write!(line, "VR {}, first picture {}, {end}", at(self.vr), at(self.shown));
        if self.returns > 0 {
            let _ = write!(line, "; it left VR and came back {} times, away for {:.1} s", self.returns, self.away.as_secs_f32());
        }
        if self.total > 0 {
            let _ = write!(line, "; {} pictures before that, at most {:.1} s apart", self.before_even, self.longest_gap.as_secs_f32());
        }
        line
    }
}

/// A finished launch.
#[derive(Debug, PartialEq)]
struct Told {
    key: String,
    name: String,
    steps: String,
}

/// The starts of games that are under way.
#[derive(Debug, Default)]
pub(super) struct Launches(Vec<Launch>);

impl Launches {
    /// The launch of an application or a process, or a new one.
    fn of(&mut self, key: &str, pid: Option<u32>, name: &str) -> &mut Launch {
        let has_pid = |l: &Launch| pid.is_some() && l.pid == pid;
        // A launcher passes the key on to the game that it starts.
        let found = self.0.iter().rposition(has_pid).or_else(|| self.0.iter().rposition(|l| l.key == key && l.session.is_none()));
        let index = found.unwrap_or_else(|| {
            if self.0.len() >= MOST {
                self.0.remove(0);
            }
            self.0.push(Launch::new(key, name));
            self.0.len() - 1
        });
        &mut self.0[index]
    }

    fn with(&mut self, session: u32) -> Option<&mut Launch> {
        self.0.iter_mut().find(|launch| launch.session == Some(session))
    }

    /// The user wants it.
    pub fn asked(&mut self, key: &str, name: &str, now: Instant) {
        // What came of an earlier try doesn't count any more.
        self.0.retain(|launch| launch.key != key || launch.session.is_some());
        self.of(key, None, name).asked = Some(now);
    }

    /// It was started.
    pub fn started(&mut self, key: &str, pid: u32, now: Instant) {
        // A quick program uses VR before this is told.
        let launch = self.of(key, Some(pid), key);
        if launch.session.is_none() {
            (launch.pid, launch.process) = (Some(pid), Some(now));
        }
    }

    /// It uses VR, and draws the world.
    pub fn opened(&mut self, session: u32, key: &str, name: &str, process: (u32, Option<Duration>), now: Instant) {
        let (pid, age) = process;
        let launch = self.of(key, Some(pid), name);
        // An earlier session of the same process would have ended.
        name.clone_into(&mut launch.name);
        launch.session = Some(session);
        launch.only_looked = false;
        launch.frames = 0;
        if launch.process.is_none() {
            // One that ran for long already isn't being started.
            launch.process = age.filter(|age| *age < LONGEST).and_then(|age| now.checked_sub(age));
        }
        // From here on it is the game, and no launcher.
        launch.pid = Some(pid);
        launch.vr.get_or_insert(now);
        if let Some(left) = launch.left.take() {
            launch.returns += 1;
            launch.away += now.saturating_duration_since(left);
        }
    }

    /// A program draws over the world of others: nothing to follow.
    pub fn is_no_game(&mut self, key: &str, pid: u32) {
        self.0.retain(|l| l.session.is_some() || (l.key != key && l.pid != Some(pid)));
    }

    /// A program uses VR and draws nothing.  Whether it is a game shows only
    /// when it comes back to draw, and until then it holds nothing up for
    /// long.
    pub fn looked(&mut self, key: &str, pid: u32) {
        for launch in self.0.iter_mut().filter(|l| l.vr.is_none() && (l.key == key || l.pid == Some(pid))) {
            launch.only_looked = true;
        }
    }

    /// The process that was started is gone without having used VR.  A
    /// launcher ends like that while its game loads, so the launch goes on
    /// for a while, but holds nothing up any more.
    pub fn ended(&mut self, pid: u32) {
        for launch in self.0.iter_mut().filter(|launch| launch.vr.is_none() && launch.pid == Some(pid)) {
            launch.pid = None;
        }
    }

    /// Its session has ended.
    pub fn closed(&mut self, session: u32, now: Instant) {
        if let Some(launch) = self.with(session) {
            (launch.session, launch.left) = (None, Some(now));
        }
    }

    /// Its first picture is in the headset.
    pub fn shown(&mut self, session: u32, now: Instant) {
        if let Some(launch) = self.with(session) {
            launch.shown.get_or_insert(now);
        }
    }

    /// Whether anything is.  What was asked for may never have started.
    fn under_way(&self, now: Instant) -> bool {
        let is_new = |asked: Instant| now.saturating_duration_since(asked) < AWAY;
        self.0.iter().any(|launch| launch.pid.is_some() && !launch.only_looked || launch.asked.is_some_and(is_new))
    }

    /// The sessions whose pictures count.
    fn sessions(&self) -> Vec<u32> {
        self.0.iter().filter_map(|launch| launch.session).collect()
    }

    /// The launches that are over, given how many pictures each session has
    /// handed over.
    fn follow(&mut self, frames: &[(u32, u64)], now: Instant) -> Vec<Told> {
        let mut told = Vec::new();
        for (session, count) in frames {
            if let Some(launch) = self.with(*session) {
                launch.count(*count, now);
            }
        }
        self.0.retain(|launch| {
            let since = |when: Option<Instant>| when.map(|when| now.saturating_duration_since(when)).unwrap_or_default();
            let end = if let Some(since) = launch.steady(now) {
                let after = launch.began().map(|began| since.saturating_duration_since(began)).unwrap_or_default();
                format!("steady from {:.1} s", after.as_secs_f32())
            } else if launch.left.is_some() && since(launch.left) > AWAY {
                "it left VR before it drew steadily".to_owned()
            } else if since(launch.began()) > LONGEST {
                if launch.pid.is_none() || launch.only_looked || launch.asked.is_none() && launch.vr.is_none() {
                    // It couldn't be started, or ended without a game; both
                    // were told when it happened.  Or it is a tool.
                    return false;
                }
                format!("not steady after {} minutes", LONGEST.as_secs() / 60)
            } else {
                return true;
            };
            told.push(Told { key: launch.key.clone(), name: launch.name.clone(), steps: launch.describe(&end) });
            false
        });
        told
    }
}

impl SessionManager {
    /// The user wants an application started.  It may have to wait for the
    /// one before it.
    pub fn launch_asked(&self, key: &str, name: &str) {
        tracing::info!(key, app = name, "the user starts an application");
        lock(&self.launches).asked(key, name, Instant::now());
    }

    /// An application's process was started.
    pub fn launch_started(&self, key: &str, pid: u32) {
        lock(&self.launches).started(key, pid, Instant::now());
    }

    /// The process of an application that was started has ended.
    pub fn launch_ended(&self, pid: u32) {
        lock(&self.launches).ended(pid);
    }

    /// A program opened a session.
    pub(super) fn launch_opened(&self, session: u32, request: &SessionRequest, pid: u32, age: Option<Duration>) {
        let mut launches = lock(&self.launches);
        match request.kind {
            AppKind::Scene => launches.opened(session, &request.app_key, &request.name, (pid, age), Instant::now()),
            AppKind::Overlay => launches.is_no_game(&request.app_key, pid),
            AppKind::Background | AppKind::Utility => launches.looked(&request.app_key, pid),
        }
    }

    /// Whether a game is being started: until it draws steadily, the PC has
    /// better things to do than what can wait.
    pub fn is_launching(&self) -> bool {
        lock(&self.launches).under_way(Instant::now())
    }

    /// Notice how far the games that start are.
    pub(super) fn follow_launches(&self) {
        let sessions = {
            let launches = lock(&self.launches);
            if launches.0.is_empty() {
                return;
            }
            launches.sessions()
        };
        let frames: Vec<(u32, u64)> = {
            let inner = lock(&self.inner);
            let submitted = |id: &u32| Some((*id, inner.sessions.get(id)?.block.submitted.load(std::sync::atomic::Ordering::Acquire)));
            sessions.iter().filter_map(submitted).collect()
        };
        for Told { key, name, steps } in lock(&self.launches).follow(&frames, Instant::now()) {
            tracing::info!(key, app = name, "how it started: {steps}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(seconds: f32) -> Duration {
        Duration::from_secs_f32(seconds)
    }

    /// Pictures every 11 ms from `from` until `to`; returns what is over.
    fn draw(launches: &mut Launches, session: u32, count: &mut u64, start: Instant, [from, to]: [f32; 2]) -> Vec<Told> {
        let mut told = Vec::new();
        let mut at = from;
        while at < to {
            *count += 1;
            told.extend(launches.follow(&[(session, *count)], start + s(at)));
            at += 0.011;
        }
        told
    }

    #[test]
    fn a_launch_is_told_once_with_all_its_steps() {
        let mut launches = Launches::default();
        let t = Instant::now();
        launches.asked("game", "A game", t);
        launches.started("game", 7, t + s(0.1));
        // It leaves VR while it loads, and comes back.
        launches.opened(1, "game", "A game", (7, None), t + s(6.0));
        launches.closed(1, t + s(7.0));
        assert!(launches.follow(&[], t + s(9.0)).is_empty(), "it may come back");
        launches.opened(2, "game", "A game", (7, None), t + s(17.0));
        launches.shown(2, t + s(20.0));
        let mut count = 0;
        assert!(draw(&mut launches, 2, &mut count, t, [20.0, 21.0]).is_empty());
        assert!(draw(&mut launches, 2, &mut count, t, [24.0, 26.0]).is_empty(), "two seconds are not enough");
        let told = draw(&mut launches, 2, &mut count, t, [28.5, 40.0]);
        assert_eq!(told.len(), 1, "{told:?}");
        let steps = &told[0].steps;
        assert!(
            steps.starts_with("asked at 0.0 s, its process 0.1 s, VR 6.0 s, first picture 20.0 s, steady from 28.5 s; it left VR and came back 1 times, away for 10.0 s; "),
            "{steps}"
        );
        assert!(steps.ends_with("at most 3.0 s apart"), "{steps}");
        assert_eq!(told[0].name, "A game");
        assert!(launches.0.is_empty());
    }

    #[test]
    fn games_that_something_else_starts_count_from_their_process() {
        let mut launches = Launches::default();
        let t = Instant::now() + s(100.0);
        launches.opened(3, "game", "A game", (8, Some(s(5.0))), t);
        launches.shown(3, t + s(1.0));
        let mut count = 0;
        let told = draw(&mut launches, 3, &mut count, t, [1.0, 6.0]);
        assert_eq!(told.len(), 1);
        assert!(told[0].steps.starts_with("started by something else, its process 0.0 s, VR 5.0 s, first picture 6.0 s, steady from 6.0 s; 0 pictures"), "{told:?}");
    }

    #[test]
    fn a_program_that_comes_back_to_vr_after_an_hour_counts_from_there() {
        let mut launches = Launches::default();
        let t = Instant::now();
        launches.opened(3, "game", "A game", (8, Some(s(3600.0))), t);
        launches.shown(3, t);
        let told = draw(&mut launches, 3, &mut 0, t, [1.0, 6.0]);
        assert!(told[0].steps.starts_with("started by something else, VR 0.0 s, first picture 0.0 s, steady from 1.0 s;"), "{told:?}");
    }

    #[test]
    fn a_launcher_and_its_game_are_one_launch() {
        let mut launches = Launches::default();
        let t = Instant::now();
        launches.asked("game", "A game", t);
        launches.started("game", 7, t);
        launches.ended(7);
        launches.opened(1, "game", "A game", (99, Some(s(1.0))), t + s(3.0));
        assert_eq!(launches.0.len(), 1);
        assert_eq!((launches.0[0].asked, launches.0[0].process), (Some(t), Some(t)));
    }

    #[test]
    fn a_game_that_uses_vr_before_its_start_is_told_is_one_launch() {
        let mut launches = Launches::default();
        let t = Instant::now();
        launches.asked("game", "A game", t);
        launches.opened(1, "game", "A game", (7, Some(s(0.1))), t + s(0.3));
        launches.started("game", 7, t + s(0.4));
        assert_eq!(launches.0.len(), 1, "{launches:?}");
        assert_eq!((launches.0[0].asked, launches.0[0].session), (Some(t), Some(1)));
        // The second one would hold up what can wait for ten minutes.
        assert_eq!(draw(&mut launches, 1, &mut 0, t, [1.0, 6.0]).len(), 1);
        assert!(!launches.under_way(t + s(6.0)));
    }

    #[test]
    fn a_game_that_looks_for_a_headset_first_is_still_the_one_that_was_asked_for() {
        let mut launches = Launches::default();
        let t = Instant::now();
        launches.asked("game", "A game", t);
        launches.started("game", 7, t + s(0.1));
        launches.looked("game", 7);
        assert!(launches.under_way(t + s(5.0)));
        launches.opened(1, "game", "A game", (7, None), t + s(6.0));
        assert!(launches.under_way(t + s(100.0)), "it draws nothing yet");
        let told = draw(&mut launches, 1, &mut 0, t, [101.0, 106.0]);
        assert!(told[0].steps.starts_with("asked at 0.0 s, its process 0.1 s, VR 6.0 s"), "{told:?}");

        // Tools never come back to draw, and those that start along may not
        // use VR at all.
        launches.started("tool", 8, t);
        launches.looked("tool", 8);
        assert!(!launches.under_way(t + s(1.0)));
        launches.started("other", 9, t);
        assert!(launches.follow(&[], t + s(601.0)).is_empty(), "neither is a game that never got steady");
        assert!(launches.0.is_empty());
    }

    #[test]
    fn what_comes_to_nothing_is_told_and_forgotten() {
        let mut launches = Launches::default();
        let t = Instant::now();
        launches.asked("game", "A game", t);
        launches.opened(1, "game", "A game", (7, None), t + s(2.0));
        launches.closed(1, t + s(3.0));
        let told = launches.follow(&[], t + s(64.0));
        assert_eq!(told[0].steps, "asked at 0.0 s, VR 2.0 s, first picture never, it left VR before it drew steadily");
        launches.asked("other", "Another", t);
        assert!(launches.under_way(t + s(59.0)) && !launches.under_way(t + s(61.0)), "it never started");
        launches.started("other", 6, t);
        assert!(launches.under_way(t + s(61.0)) && launches.follow(&[], t + s(599.0)).is_empty());
        assert_eq!(launches.follow(&[], t + s(601.0)).len(), 1);
        launches.asked("other", "Another", t);
        launches.started("other", 6, t);
        launches.ended(6);
        assert!(!launches.under_way(t + s(61.0)), "nothing has to wait for it");
        assert!(launches.follow(&[], t + s(601.0)).is_empty() && launches.0.is_empty(), "nothing to tell");
        // Tools are no games.
        launches.started("tool", 5, t);
        launches.is_no_game("tool", 5);
        assert!(launches.0.is_empty());
        // However many there are.
        (0..50).for_each(|pid| launches.started(&pid.to_string(), pid, t));
        assert_eq!(launches.0.len(), MOST);
    }
}
