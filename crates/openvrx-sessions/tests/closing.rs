//! Closing the game that runs when another one starts, with real processes.
//! Copies of this test program play the games: the runtime tells programs
//! apart by their files.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use openvrx_client::identity::AppIdentity;
use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_config::{GamesConfig, RuntimeConfig};
use openvrx_core::events::RuntimeEvent;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppKind, AppRequest};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::switching::ClosingStep;
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime};
use openvrx_sessions::Patience;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW, MSG, PM_REMOVE, WM_CLOSE, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

const PART: &str = "OPENVRX_TEST_GAME";
/// What a game ends with that closes because its window was closed.
const BY_WINDOW: i32 = 42;
/// The same because the runtime asked it to quit.
const BY_REQUEST: i32 = 43;
/// When nobody closed it.
const BY_ITSELF: i32 = 44;
/// Because the user answered its question.
const BY_ANSWER: i32 = 45;
/// Because its question was closed, and with it what it asked about.
const BY_CLOSED_QUESTION: i32 = 46;

const MS: Duration = Duration::from_millis(1);
/// Short, but long enough to tell the steps apart on a busy PC.
const PATIENCE: Patience = Patience {
    before_windows: Duration::from_millis(400),
    before_end: Duration::from_millis(400),
    quitting: Duration::from_millis(1500),
    asks_user: Duration::from_millis(1500),
    longest: Duration::from_millis(3000),
    remembered: Duration::from_millis(1000),
    before_user_ends: Duration::from_millis(1200),
};

/// Whether the user has answered what a game asks: a file next to it.
fn answered() -> bool {
    std::env::current_exe().unwrap().with_file_name("answer").exists()
}

/// A window where nobody sees it, and that doesn't take the focus.
unsafe fn show(class: PCWSTR, owner: Option<HWND>) -> HWND {
    let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    unsafe { CreateWindowExW(ex, class, w!("Test"), WS_POPUP | WS_VISIBLE, -20000, -20000, 8, 8, owner.unwrap_or_default(), None, None, None) }.unwrap()
}

const GAME: PCWSTR = w!("OpenVRX test game");
const QUESTION: PCWSTR = w!("OpenVRX test question");

unsafe extern "system" fn question(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        std::process::exit(BY_CLOSED_QUESTION);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

unsafe extern "system" fn window(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        let part = std::env::var(PART).unwrap_or_default();
        if part.contains("window") {
            std::process::exit(BY_WINDOW);
        }
        if part.split(' ').any(|p| p == "asks") {
            // "Save changes?"
            unsafe { show(QUESTION, Some(window)) };
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Not a test of its own: the tests below run it in other processes.  What it
/// does is in [`PART`]: `quits` when asked, closes with its `window`, says
/// that it `needs-time`, is an `overlay`, `starts-another`, `leaves-vr` when
/// asked and goes on without, `asks` the user something when its window is
/// closed or `asks-at-once` when asked to quit, `says-it-asks`, `replaces` its
/// window, shows it only then (`late`) or `hangs` when asked, `reopens` its session after a second, `goes-by-itself` out of VR a second after that, has a
/// `key=`, or `starts-the-runtime`, which is another one of these that starts
/// the next game.
#[test]
// A launcher doesn't wait for its game.
#[allow(clippy::zombie_processes)]
fn game() {
    let Ok(part) = std::env::var(PART) else { return };
    let plays = |what: &str| part.split(' ').any(|p| p == what);
    let name = std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().into_owned();
    let key = part.split(' ').find_map(|p| p.strip_prefix("key=")).map_or_else(|| format!("test.{name}"), str::to_owned);
    // Before the session, so that who sees that sees the window too.
    let main = unsafe {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window), lpszClassName: GAME, ..Default::default() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(question), lpszClassName: QUESTION, ..Default::default() });
        (!plays("late")).then(|| show(GAME, None))
    };
    let identity = AppIdentity { app_key: key, name, ..AppIdentity::current() };
    let client = if plays("runtime") { ClientKind::ControlPanel } else { ClientKind::Application };
    let link = RuntimeLink::connect(&ConnectOptions { client, ..ConnectOptions::application(identity, false) }).unwrap();
    let kind = match () {
        () if plays("overlay") => AppKind::Overlay,
        () if plays("runtime") => AppKind::Utility,
        () => AppKind::Scene,
    };
    let mut session = Some(link.open_session(AppApi::OpenVr, kind, None).unwrap());
    let beside = |name: &str| std::env::current_exe().unwrap().with_file_name(name);
    if plays("starts-another") || plays("runtime") {
        play(beside("started.exe"), "").spawn().unwrap();
    }
    if plays("starts-the-runtime") {
        play(beside("runtime.exe"), "runtime").spawn().unwrap();
    }
    let started = Instant::now();
    let (mut asked, mut said, mut reopened) = (false, false, false);
    while started.elapsed() < 15_000 * MS {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&message) };
        }
        if (plays("asks") || plays("asks-at-once")) && answered() {
            std::process::exit(BY_ANSWER);
        }
        if plays("reopens") && started.elapsed() > 1000 * MS && !std::mem::replace(&mut reopened, true) {
            drop(session.take());
            std::thread::sleep(100 * MS);
            session = Some(link.open_session(AppApi::OpenVr, kind, None).unwrap());
        }
        if plays("goes-by-itself") && started.elapsed() > 2000 * MS {
            session = None;
        }
        if session.as_ref().is_some_and(|session| session.should_quit()) {
            if plays("leaves-vr") {
                session = None;
            }
            if plays("quits") {
                std::process::exit(BY_REQUEST);
            }
            asked = true;
        }
        if asked && !std::mem::replace(&mut said, asked) {
            if plays("needs-time") || plays("says-it-asks") {
                link.tell(AppRequest::QuitAcknowledged { asks_user: plays("says-it-asks") }).unwrap();
            }
            if plays("asks-at-once") {
                unsafe { show(QUESTION, None) };
            }
            if plays("replaces") || plays("late") {
                unsafe {
                    show(GAME, None);
                    main.iter().for_each(|main| DestroyWindow(*main).unwrap());
                }
            }
            if plays("hangs") {
                std::thread::sleep(15_000 * MS);
            }
        }
        std::thread::sleep(2 * MS);
    }
    std::process::exit(BY_ITSELF);
}

fn play(program: PathBuf, part: &str) -> Command {
    let mut command = Command::new(program);
    command.args(["--exact", "game"]).env(PART, part).stdout(Stdio::null()).stderr(Stdio::null());
    command
}

/// The runtime, and a folder with the games.
struct Stage {
    test: TestRuntime,
    folder: PathBuf,
    games: Vec<Child>,
}

impl Stage {
    fn new(close_running: bool) -> Self {
        static NUMBER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("openvrx-closing-{}-{number}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let config = RuntimeConfig { games: GamesConfig { close_running }, ..Default::default() };
        let test = TestRuntime::with(TestOptions { config, ..Default::default() });
        test.manager.set_patience(PATIENCE);
        let stage = Self { test, folder, games: Vec::new() };
        stage.program("started");
        stage.program("runtime");
        stage
    }

    fn program(&self, name: &str) -> PathBuf {
        let program = self.folder.join(name).with_extension("exe");
        if !program.exists() {
            std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        }
        program
    }

    /// Start a game and wait for its session.  Returns its place in `games`.
    fn start(&mut self, name: &str, part: &str) -> usize {
        self.games.push(play(self.program(name), part).spawn().unwrap());
        let pid = self.games.last().unwrap().id();
        wait_until(name, || self.state(pid).is_some());
        self.games.len() - 1
    }

    fn state(&self, pid: u32) -> Option<SessionState> {
        self.test.manager.sessions().iter().find(|s| s.pid == pid).map(|s| s.state)
    }

    fn pid(&self, game: usize) -> u32 {
        self.games[game].id()
    }

    /// Wait for the end of a game.  Returns how it ended.
    fn end_of(&mut self, game: usize) -> i32 {
        let mut code = None;
        wait_until("a game ends", || {
            code = self.games[game].try_wait().unwrap();
            code.is_some()
        });
        code.unwrap().code().unwrap()
    }

    /// Long enough for every step, and then some.
    #[track_caller]
    fn stays(&mut self, game: usize) {
        std::thread::sleep(1500 * MS);
        assert_eq!(self.games[game].try_wait().unwrap(), None, "it stays");
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        for game in &mut self.games {
            let _ = game.kill();
            let _ = game.wait();
        }
        // What a game started itself ends with the runtime or its time.
        for session in self.test.manager.sessions() {
            if ["started", "runtime"].contains(&session.name.as_str()) {
                self.test.manager.close_started(session.pid, "started", "the end of the test");
            }
        }
        for _ in 0..100 {
            if std::fs::remove_dir_all(&self.folder).is_ok() {
                return;
            }
            std::thread::sleep(20 * MS);
        }
    }
}

#[test]
fn a_game_that_quits_when_asked_is_only_asked() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "quits window");
    let new = stage.start("new", "");
    assert_eq!(stage.end_of(old), BY_REQUEST);
    stage.stays(new);
    assert_ne!(stage.state(stage.pid(new)), Some(SessionState::Stopping));
}

#[test]
fn a_game_that_does_not_listen_is_closed_by_its_window() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "window");
    let asked = Instant::now();
    let new = stage.start("new", "");
    assert_eq!(stage.end_of(old), BY_WINDOW);
    assert!(asked.elapsed() >= PATIENCE.before_windows, "it had time to quit by itself");
    stage.stays(new);
}

#[test]
fn a_game_that_hangs_is_ended_and_the_user_is_told() {
    let mut stage = Stage::new(true);
    let mut events = stage.test.runtime.events().subscribe();
    let old = stage.start("old", "");
    let asked = Instant::now();
    let new = stage.start("new", "");
    assert_eq!(stage.end_of(old), 1, "its process was ended");
    assert!(asked.elapsed() >= PATIENCE.before_windows + PATIENCE.before_end);
    stage.stays(new);
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let RuntimeEvent::Notification { text, .. } = event {
            told.push(text);
        }
    }
    assert_eq!(told, ["old didn't close and was ended to make room for new."]);
}

#[test]
fn a_game_that_needs_time_gets_it() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "needs-time window");
    let asked = Instant::now();
    stage.start("new", "");
    assert_eq!(stage.end_of(old), BY_WINDOW);
    assert!(asked.elapsed() >= PATIENCE.quitting, "{:?}", asked.elapsed());
}

#[test]
fn overlays_neither_close_nor_are_closed() {
    let mut stage = Stage::new(true);
    let overlay = stage.start("tool", "overlay window");
    let game = stage.start("game", "quits window");
    let other = stage.start("other tool", "overlay window");
    stage.stays(overlay);
    assert_eq!(stage.games[game].try_wait().unwrap(), None);
    assert_eq!(stage.games[other].try_wait().unwrap(), None);
    assert_ne!(stage.state(stage.pid(game)), Some(SessionState::Stopping));
}

#[test]
fn a_launcher_stays_when_its_game_starts() {
    let mut stage = Stage::new(true);
    let launcher = stage.start("launcher", "quits window starts-another");
    wait_until("its game has come", || stage.test.manager.sessions().iter().any(|s| s.name == "started"));
    stage.stays(launcher);
    assert_ne!(stage.state(stage.pid(launcher)), Some(SessionState::Stopping));
}

#[test]
fn a_program_that_starts_itself_again_is_only_asked() {
    let mut stage = Stage::new(true);
    let old = stage.start("game", "window");
    stage.start("game", "");
    wait_until("it is asked", || stage.state(stage.pid(old)) == Some(SessionState::Stopping));
    stage.stays(old);
}

#[test]
fn with_the_setting_off_a_game_is_only_asked() {
    let mut stage = Stage::new(false);
    let old = stage.start("old", "window");
    assert!(stage.test.manager.make_room("new").is_empty());
    let new = stage.start("new", "");
    wait_until("it is asked", || stage.state(stage.pid(old)) == Some(SessionState::Stopping));
    stage.stays(old);
    assert_eq!(stage.games[new].try_wait().unwrap(), None);
}

#[test]
fn room_is_made_before_the_next_game_starts() {
    let mut stage = Stage::new(true);
    assert!(stage.test.manager.make_room("new").is_empty(), "nothing runs");
    let old = stage.start("old", "window");
    let pid = stage.pid(old);
    let leaving = stage.test.manager.make_room("new");
    assert_eq!(leaving, [pid]);
    assert_eq!(stage.test.manager.still_leaving(&leaving), Some(("old".into(), ClosingStep::Asked)));
    assert_eq!(stage.end_of(old), BY_WINDOW);
    assert_eq!(stage.test.manager.still_leaving(&leaving), None);
}

#[test]
fn a_start_that_is_taken_back_spares_the_old_game() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "window");
    let leaving = stage.test.manager.make_room("new");
    stage.test.manager.leave_alone(&leaving);
    assert_eq!(stage.test.manager.still_leaving(&leaving), None);
    stage.stays(old);
    // But the next game closes it, although it was asked long ago.
    stage.start("new", "");
    assert_eq!(stage.end_of(old), BY_WINDOW);
}

#[test]
fn a_game_the_user_quit_that_goes_on_is_closed_by_the_next_one() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "window");
    let session = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(session).unwrap();
    stage.stays(old);
    stage.start("new", "");
    assert_eq!(stage.end_of(old), BY_WINDOW);
}

/// The processes that the user asked to quit and that are still there, and
/// whether they may be ended.
fn closing(stage: &Stage) -> Vec<(u32, bool)> {
    stage.test.manager.closing_by_user().iter().map(|c| (c.pid, c.can_end)).collect()
}

#[test]
fn a_game_that_ignores_the_user_is_listed_and_ended_only_when_the_user_wants_it() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "hangs");
    let pid = stage.pid(old);
    assert_eq!(closing(&stage), [], "nobody asked it to quit");
    assert!(stage.test.manager.end_by_user(pid).is_err(), "a game that runs isn't ended");
    let session = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(session).unwrap();
    assert_eq!(closing(&stage), [(pid, false)]);
    let problem = stage.test.manager.end_by_user(pid).unwrap_err();
    assert!(problem.contains("only just"), "{problem}");
    // Nothing happens to it by itself, however long it takes.
    stage.stays(old);
    let listed = stage.test.manager.closing_by_user();
    assert_eq!((listed[0].name.as_str(), listed[0].key.as_str(), listed[0].in_vr, listed[0].can_end), ("old", "test.old", true, true));
    assert!(listed[0].seconds >= 1);
    // Asking once more doesn't begin anew.
    stage.test.manager.quit_session(session).unwrap();
    assert_eq!(closing(&stage), [(pid, true)]);
    stage.test.manager.end_by_user(pid).unwrap();
    assert_eq!(stage.end_of(old), 1, "its process was ended");
    wait_until("it is gone from the list", || closing(&stage).is_empty());
    assert!(stage.test.manager.end_by_user(pid).is_err(), "there is nothing to end any more");
}

#[test]
fn only_what_the_user_asked_to_quit_can_be_ended() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "");
    let other = stage.start("tool", "overlay");
    let session = |stage: &Stage, game: usize| stage.test.manager.sessions().iter().find(|s| s.pid == stage.pid(game)).unwrap().session;
    // Neither a tool, nor this process, nor one that OpenVRX never saw.
    stage.test.manager.quit_session(session(&stage, other)).unwrap();
    std::thread::sleep(PATIENCE.before_user_ends + 100 * MS);
    // It waits for a line that never comes.
    let mut stranger = Command::new("cmd").args(["/c", "set /p line="]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    for pid in [stage.pid(other), std::process::id(), stranger.id(), stage.pid(old), 0] {
        assert!(stage.test.manager.end_by_user(pid).is_err(), "{pid}");
    }
    assert_eq!(stranger.try_wait().unwrap(), None);
    stranger.kill().unwrap();
    let _ = stranger.wait();
    // One that makes room for another game has its own steps.
    let (session, pid) = (session(&stage, old), stage.pid(old));
    stage.test.manager.quit_session(session).unwrap();
    assert_eq!(closing(&stage), [(pid, false)]);
    stage.test.manager.set_patience(Patience { before_windows: Duration::from_secs(20), before_user_ends: Duration::ZERO, ..PATIENCE });
    let leaving = stage.test.manager.make_room("new");
    assert_eq!((closing(&stage), stage.test.manager.end_by_user(pid).is_err()), (Vec::new(), true));
    // When that is taken back, the user still wants it gone.
    stage.test.manager.leave_alone(&leaving);
    assert_eq!(closing(&stage), [(pid, true)]);
}

#[test]
fn a_game_that_quits_or_comes_back_is_not_closing() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "quits");
    stage.test.manager.quit_session(stage.test.manager.sessions()[0].session).unwrap();
    assert_eq!(stage.end_of(old), BY_REQUEST);
    assert_eq!(closing(&stage), []);
    drop(stage);

    // One that opens another session goes on, and is asked anew.
    let mut stage = Stage::new(true);
    stage.test.manager.set_patience(Patience { remembered: Duration::from_secs(60), ..PATIENCE });
    let old = stage.start("old", "reopens");
    let pid = stage.pid(old);
    let first = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(first).unwrap();
    assert_eq!(closing(&stage), [(pid, false)]);
    wait_until("another session", || stage.test.manager.sessions().iter().any(|s| s.pid == pid && s.session != first));
    assert_eq!(closing(&stage), [], "the user has it back");
    assert!(stage.test.manager.end_by_user(pid).is_err());
    std::thread::sleep(PATIENCE.before_user_ends);
    stage.test.manager.quit_session(stage.test.manager.sessions()[0].session).unwrap();
    assert_eq!(closing(&stage), [(pid, false)], "it has all its time again");
}

#[test]
fn a_game_the_user_came_back_to_isnt_closing_when_it_leaves_vr_by_itself() {
    let mut stage = Stage::new(true);
    stage.test.manager.set_patience(Patience { remembered: Duration::from_secs(60), before_user_ends: Duration::ZERO, ..PATIENCE });
    let old = stage.start("old", "reopens goes-by-itself");
    let pid = stage.pid(old);
    let first = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(first).unwrap();
    assert_eq!(closing(&stage), [(pid, true)]);
    wait_until("another session", || stage.test.manager.sessions().iter().any(|s| s.pid == pid && s.session != first));
    wait_until("it leaves VR", || stage.test.manager.sessions().is_empty());
    assert_eq!(closing(&stage), [], "nobody asked for that");
    assert!(stage.test.manager.end_by_user(pid).is_err());
    stage.stays(old);
}

#[test]
fn a_program_that_left_vr_is_listed_for_a_while_and_then_belongs_to_the_pc() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "leaves-vr");
    let pid = stage.pid(old);
    stage.test.manager.quit_session(stage.test.manager.sessions()[0].session).unwrap();
    wait_until("it leaves VR", || stage.test.manager.sessions().is_empty());
    let listed = stage.test.manager.closing_by_user();
    assert_eq!((listed[0].pid, listed[0].in_vr), (pid, false));
    wait_until("it is forgotten", || closing(&stage).is_empty());
    assert!(stage.test.manager.end_by_user(pid).is_err(), "OpenVRX has no business with it any more");
    stage.stays(old);
}

/// A program that left VR when the user asked it to, and what the next game
/// does to it.  `later`: how long after that it comes.
fn after_leaving_vr(part: &str, later: Duration) -> (Stage, usize, bool) {
    let mut stage = Stage::new(true);
    let old = stage.start("old", part);
    let session = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(session).unwrap();
    wait_until("it leaves VR", || stage.test.manager.sessions().is_empty());
    std::thread::sleep(later);
    let pid = stage.pid(old);
    let closed = stage.test.manager.make_room("new").contains(&pid);
    (stage, old, closed)
}

#[test]
fn a_program_the_user_quit_and_that_goes_on_without_vr_is_never_ended() {
    // Its window is asked to close if it was in VR just now.
    let (mut stage, old, closed) = after_leaving_vr("leaves-vr", 100 * MS);
    assert!(closed);
    stage.stays(old);
    // There is only one runtime at a time.
    drop(stage);
    let (mut stage, old, closed) = after_leaving_vr("leaves-vr window", 100 * MS);
    assert!(closed);
    assert_eq!(stage.end_of(old), BY_WINDOW);
}

#[test]
fn a_program_that_left_vr_a_while_ago_is_no_game_that_runs() {
    let (mut stage, old, closed) = after_leaving_vr("leaves-vr window", PATIENCE.remembered + 500 * MS);
    assert!(!closed);
    stage.start("new", "");
    stage.stays(old);
}

#[test]
fn a_program_that_asks_the_user_something_gets_time_for_the_answer() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "asks");
    stage.start("new", "");
    std::thread::sleep(PATIENCE.before_windows + PATIENCE.before_end + PATIENCE.asks_user / 2);
    assert_eq!(stage.games[old].try_wait().unwrap(), None, "it waits for the answer");
    std::fs::write(stage.folder.join("answer"), "").unwrap();
    assert_eq!(stage.end_of(old), BY_ANSWER);
    drop(stage);
    // One in VR that nobody answers is ended after all.
    let mut stage = Stage::new(true);
    let old = stage.start("old", "asks");
    stage.start("new", "");
    assert_eq!(stage.end_of(old), 1);
}

#[test]
fn a_program_that_left_vr_and_asks_the_user_something_is_never_ended() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "leaves-vr asks");
    stage.start("new", "");
    std::thread::sleep(PATIENCE.before_windows + PATIENCE.before_end + PATIENCE.asks_user);
    stage.stays(old);
}

#[test]
fn a_program_that_left_vr_is_only_ended_if_it_is_a_game_or_hangs() {
    // It shows no other window: it may ask something in the one it has.
    let mut stage = Stage::new(true);
    let mut events = stage.test.runtime.events().subscribe();
    let old = stage.start("old", "leaves-vr");
    stage.start("new", "");
    stage.stays(old);
    let told = std::iter::from_fn(|| events.try_recv().ok()).filter_map(|event| match event {
        RuntimeEvent::Notification { text, .. } => Some(text),
        _ => None,
    });
    assert_eq!(told.last().as_deref(), Some("old has left VR and is still open on the PC."));
    drop(stage);

    let mut stage = Stage::new(true);
    let old = stage.start("old", "leaves-vr key=game.old");
    stage.start("new", "");
    assert_eq!(stage.end_of(old), 1, "a game");
    drop(stage);

    let mut stage = Stage::new(true);
    // Windows says after five seconds that a window doesn't react.
    stage.test.manager.set_patience(Patience { before_end: Duration::from_secs(7), ..PATIENCE });
    let old = stage.start("old", "leaves-vr hangs");
    stage.start("new", "");
    let mut code = None;
    let started = Instant::now();
    while code.is_none() && started.elapsed() < Duration::from_secs(12) {
        std::thread::sleep(20 * MS);
        code = stage.games[old].try_wait().unwrap();
    }
    assert_eq!(code.and_then(|code| code.code()), Some(1), "one that hangs");
}

#[test]
fn a_question_right_after_the_request_to_quit_gets_time_and_is_not_closed() {
    let all = PATIENCE.before_windows + PATIENCE.asks_user + PATIENCE.before_end;
    let mut stage = Stage::new(true);
    let old = stage.start("old", "asks-at-once");
    stage.start("new", "");
    std::thread::sleep(PATIENCE.before_windows + PATIENCE.asks_user / 2);
    assert_eq!(stage.games[old].try_wait().unwrap(), None, "it waits for the answer");
    std::fs::write(stage.folder.join("answer"), "").unwrap();
    assert_eq!(stage.end_of(old), BY_ANSWER);
    drop(stage);

    // Nobody answers: one in VR is ended after all, one that left VR isn't.
    let mut stage = Stage::new(true);
    let old = stage.start("old", "asks-at-once");
    let asked = Instant::now();
    stage.start("new", "");
    assert_eq!(stage.end_of(old), 1);
    assert!(asked.elapsed() >= all, "{:?}", asked.elapsed());
    drop(stage);

    let mut stage = Stage::new(true);
    // Also a game: something is being asked.
    let old = stage.start("old", "leaves-vr asks-at-once key=game.old");
    stage.start("new", "");
    std::thread::sleep(all);
    stage.stays(old);
}

#[test]
fn a_question_after_the_user_quit_a_program_counts_for_the_next_game_too() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "asks-at-once");
    let session = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(session).unwrap();
    std::thread::sleep(200 * MS);
    let asked = Instant::now();
    stage.start("new", "");
    assert_eq!(stage.end_of(old), 1);
    assert!(asked.elapsed() >= PATIENCE.before_windows + PATIENCE.asks_user + PATIENCE.before_end, "{:?}", asked.elapsed());
}

#[test]
fn a_program_that_says_that_it_asks_gets_its_time_once() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "says-it-asks asks-at-once");
    let asked = Instant::now();
    stage.start("new", "");
    assert_eq!(stage.end_of(old), 1);
    assert!(asked.elapsed() >= PATIENCE.asks_user + PATIENCE.before_end, "{:?}", asked.elapsed());
    assert!(asked.elapsed() < PATIENCE.asks_user * 2 + PATIENCE.before_end, "{:?}", asked.elapsed());
}

#[test]
fn another_main_window_is_no_question() {
    for part in ["leaves-vr replaces window", "late window"] {
        let mut stage = Stage::new(true);
        let old = stage.start("old", part);
        let asked = Instant::now();
        stage.test.manager.make_room("new");
        assert_eq!(stage.end_of(old), BY_WINDOW, "{part}");
        assert!(asked.elapsed() < PATIENCE.asks_user, "{part}: {:?}", asked.elapsed());
    }
}

#[test]
fn a_session_opened_while_closing_is_shown_when_the_start_is_taken_back() {
    let mut stage = Stage::new(true);
    stage.test.manager.set_patience(Patience { before_windows: Duration::from_secs(20), ..PATIENCE });
    let old = stage.start("old", "reopens");
    let pid = stage.pid(old);
    let (first, before) = (stage.test.manager.sessions()[0].session, stage.state(pid));
    let leaving = stage.test.manager.make_room("new");
    wait_until("another session", || stage.test.manager.sessions().iter().any(|s| s.pid == pid && s.session != first));
    assert_eq!(stage.state(pid), Some(SessionState::Stopping), "the next game is on its way");
    stage.test.manager.leave_alone(&leaving);
    assert_eq!(stage.state(pid), before);
}

#[test]
fn a_game_that_started_the_runtime_is_no_relative_of_the_next_one() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "starts-the-runtime window");
    wait_until("the next one has come", || stage.test.manager.sessions().iter().any(|s| s.name == "started"));
    assert_eq!(stage.end_of(old), BY_WINDOW);
}

#[test]
fn a_launcher_stays_when_its_game_opens_another_session() {
    let mut stage = Stage::new(true);
    // It is still remembered then.
    stage.test.manager.set_patience(Patience { remembered: Duration::from_secs(60), ..PATIENCE });
    // They have the same key, but neither started the other.
    let launcher = stage.start("launcher", "key=test.game leaves-vr window");
    let game = stage.start("game", "key=test.game reopens");
    wait_until("the launcher leaves VR", || stage.state(stage.pid(launcher)).is_none());
    wait_until("the game closes its session", || stage.state(stage.pid(game)).is_none());
    wait_until("the game is back", || stage.state(stage.pid(game)).is_some());
    stage.stays(launcher);
    assert_eq!(stage.games[game].try_wait().unwrap(), None);
}

#[test]
fn the_old_game_is_shown_again_when_a_start_is_taken_back() {
    let mut stage = Stage::new(true);
    let old = stage.start("old", "");
    let pid = stage.pid(old);
    let before = stage.state(pid);
    let leaving = stage.test.manager.make_room("new");
    assert_eq!(stage.state(pid), Some(SessionState::Stopping));
    stage.test.manager.leave_alone(&leaving);
    assert_eq!(stage.state(pid), before, "at once");
    stage.stays(old);
    assert_eq!(stage.state(pid), before);
    // Not one that the user made quit before.
    let session = stage.test.manager.sessions()[0].session;
    stage.test.manager.quit_session(session).unwrap();
    let leaving = stage.test.manager.make_room("new");
    stage.test.manager.leave_alone(&leaving);
    assert_eq!(stage.state(pid), Some(SessionState::Stopping));
}
