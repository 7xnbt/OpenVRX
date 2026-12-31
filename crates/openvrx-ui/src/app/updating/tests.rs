//! Tests with an app that has no windows, notes in a temporary folder and, for
//! the whole way, a server on this PC in place of GitHub.

use egui::{Context, RawInput, ViewportId};
use openvrx_update::{Problem, Version};

use super::*;
use crate::app::Args;
use crate::prefs::{Loaded, NoticeLevel, Prefs};
use crate::{Program, Programs, WindowKind};

/// An app with a folder for its note, which is deleted at the end.
struct Test {
    app: App,
    ctx: Context,
    folder: PathBuf,
    now: f64,
}

impl Test {
    fn new(name: &str) -> Test {
        let folder = std::env::temp_dir().join(format!("openvrx-ui-test-updating-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let nobody = format!("openvrx-ui-test-updating-{name}-{}", std::process::id());
        let endpoint = if cfg!(windows) {
            openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\{nobody}"))
        } else {
            openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(nobody))
        };
        let args = Args { background: true, no_runtime: true, ..Args::default() };
        let programs = Programs { runtime: Some(Program { file: "no/such/runtime".into(), arguments: Vec::new() }), ..Programs::default() };
        let mut prefs = Prefs::default();
        prefs.notices.level = NoticeLevel::Errors;
        let ctx = Context::default();
        let mut app = App::talking_to(endpoint, ctx.clone(), args, programs, Loaded { prefs, notice: None, save: false }, None, false);
        app.updating.note = folder.join("result.json");
        app.updating.log = folder.join("update.log");
        Test { app, ctx, folder, now: 1.0 }
    }

    /// The installer left this note before it started the app.
    fn starts_after(name: &str, version: &str, problem: Option<&str>) -> Test {
        let mut test = Test::new(name);
        test.write_note(version, problem);
        test.app.updating.found = Outcome::read(&test.app.updating.note);
        assert!(test.app.updating.found.is_some());
        test
    }

    fn write_note(&self, version: &str, problem: Option<&str>) {
        Outcome { version: version.into(), problem: problem.map(Into::into) }.write(&self.app.updating.note).unwrap();
    }

    fn has_note(&self) -> bool {
        self.app.updating.note.exists()
    }

    /// A frame of the app, this much later.  Returns what the window is told.
    fn frame(&mut self, later: f64) -> Vec<ViewportCommand> {
        self.now += later;
        let mut output = self.ctx.run(RawInput::default(), |ctx| self.app.step_updates(ctx, self.now));
        output.viewport_output.remove(&ViewportId::ROOT).map(|root| root.commands).unwrap_or_default()
    }

    fn shown(&self) -> Vec<String> {
        self.app.toasts.titles().into_iter().map(String::from).collect()
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        // It lets go of the installer's file, and an installer that was
        // started may take a moment to end.
        self.app.state.updates.failed(String::new());
        self.app.state.updates = Default::default();
        let _ = openvrx_update::patiently(Duration::from_secs(20), || std::fs::remove_dir_all(&self.folder));
    }
}

#[test]
fn a_new_version_says_that_it_works_once_its_window_is_there() {
    let mut test = Test::starts_after("works", OWN, None);
    for _ in 0..FRAMES {
        test.frame(0.1);
    }
    test.frame(0.1);
    assert!(test.has_note(), "the window was only there for a moment");
    test.frame(SECONDS);
    assert!(!test.has_note());
    // Also when the user only wants to hear of problems.
    assert_eq!(test.shown(), [format!("Updated to {OWN}")]);
    assert!(!test.app.is_open(WindowKind::Settings));
    test.frame(10.0);
    assert_eq!(test.shown().len(), 1, "it is said once");
}

#[test]
fn vr_goes_on_with_the_next_version() {
    use crate::backend::{Conn, Update};

    let mut test = Test::new("goes-on");
    test.app.updating.with = vec!["--no-runtime".into()];
    for starts_by_itself in [true, false] {
        test.app.prefs.start_runtime_on_launch = starts_by_itself;
        test.app.model.apply(Update::Conn(Conn::Down(String::new())));
        assert_eq!(test.app.next_starts_with(), ["--no-runtime"], "nobody has started the runtime");
        test.app.model.apply(Update::Conn(Conn::Connected));
        let expected: &[&str] = if starts_by_itself { &[] } else { &["--start-runtime"] };
        assert_eq!(test.app.next_starts_with(), expected);
    }
    // Every version has to know both, or it doesn't open after an update.
    for argument in ["--no-runtime", "--start-runtime"] {
        assert!(crate::parse_args(&[argument.to_owned()]).is_ok(), "{argument}");
    }
}

#[test]
fn a_window_that_isnt_painted_doesnt_count() {
    let mut test = Test::starts_after("frozen", OWN, None);
    test.frame(0.0);
    test.frame(60.0);
    assert!(test.has_note(), "two frames in a minute");
}

#[test]
fn a_failed_update_opens_about_with_the_reason() {
    let mut test = Test::starts_after("failed", "9.9.9", Some("The new version didn't open."));
    for _ in 0..=FRAMES {
        test.frame(0.5);
    }
    assert!(!test.has_note());
    assert!(test.app.is_open(WindowKind::Settings));
    assert_eq!((test.app.settings.page, test.app.settings.scroll_to), (Page::About, Some(0.0)), "the reason is at its top");
    let updates = &test.app.state.updates;
    assert_eq!(updates.view.activity, Activity::UpdateFailed(Problem::Other("The new version didn't open.".into())));
    assert!(updates.needs_card());
}

#[test]
fn a_note_about_something_else_goes_without_a_word() {
    for (name, text) in [("other", r#"{"version":"0.0.1"}"#), ("broken", "{")] {
        let mut test = Test::new(name);
        std::fs::write(&test.app.updating.note, text).unwrap();
        test.app.updating.found = Outcome::read(&test.app.updating.note);
        for _ in 0..=FRAMES {
            test.frame(0.5);
        }
        assert!(!test.has_note() && test.shown().is_empty() && !test.app.is_open(WindowKind::Settings), "{name}");
    }
}

#[test]
fn closing_a_new_version_right_away_says_that_it_works_too() {
    let mut test = Test::starts_after("closed", OWN, None);
    test.app.close_after_an_update();
    assert!(test.has_note(), "its window was never there");
    test.frame(0.1);
    test.app.close_after_an_update();
    assert!(!test.has_note());
}

#[test]
fn openvrx_goes_on_when_the_installer_gave_up_waiting() {
    let mut test = Test::new("gave-up");
    test.app.state.updates.view.activity = Activity::Started;
    assert!(!test.app.makes_way());
    let closes = |commands: Vec<ViewportCommand>| commands.contains(&ViewportCommand::Close);
    assert!(closes(test.frame(0.1)), "it closes for the installer");
    assert!(test.app.makes_way());
    assert!(!closes(test.frame(LOOK)), "once is enough");
    test.write_note("9.9.9", Some("OpenVRX didn't close in time."));
    test.frame(LOOK * 0.5);
    assert!(test.app.makes_way(), "the file is only looked for now and then");
    test.frame(LOOK * 0.5);
    assert!(!test.app.makes_way() && !test.has_note());
    assert_eq!(test.app.state.updates.view.activity, Activity::UpdateFailed(Problem::Other("OpenVRX didn't close in time.".into())));
}

#[test]
fn the_status_says_outdated_only_while_updates_are_looked_for() {
    let mut test = Test::new("status");
    test.frame(0.1);
    assert_eq!(test.app.status.newer(), None);
    let newer = openvrx_update::Newer { version: Version::parse("9.9.9").unwrap(), size: 5 };
    test.app.state.updates.view.newer = Some(newer);
    test.frame(0.1);
    assert_eq!(test.app.status.newer(), Some(newer.version));
    test.app.prefs.check_for_updates = false;
    test.frame(0.1);
    assert_eq!(test.app.status.newer(), None);
}

/// Answer requests for these pages on a port of this PC until the test ends.
#[cfg(windows)]
fn serve(pages: impl FnOnce(u16) -> Vec<(&'static str, Vec<u8>)>) -> u16 {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let pages = pages(port);
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                if client.read(&mut byte).unwrap_or(0) == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let asked = request.split(' ').nth(1).unwrap_or_default();
            if let Some((_, bytes)) = pages.iter().find(|(path, _)| *path == asked) {
                let _ = client.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).as_bytes());
                let _ = client.write_all(bytes);
            }
        }
    });
    port
}

/// An app that can be updated by an installer which `does` something.  It is
/// Windows' command interpreter here, and takes that from what looks like an
/// argument for the next OpenVRX.
#[cfg(windows)]
fn with_an_update(name: &str, does: &str) -> Test {
    let installer = std::fs::read(std::env::var_os("ComSpec").unwrap()).unwrap();
    let (sum, size) = openvrx_update::Sha256::of(&installer[..]).unwrap();
    let digest: String = sum.iter().map(|byte| format!("{byte:02x}")).collect();
    let port = serve(|port| {
        let release = format!(
            r#"{{"tag_name":"v9.9.9","assets":[{{"name":"openvrx-9.9.9-setup.exe","size":{size},"digest":"sha256:{digest}",
            "browser_download_url":"http://127.0.0.1:{port}/setup.exe"}}]}}"#
        );
        vec![("/latest", release.into_bytes()), ("/setup.exe", installer)]
    });
    let mut test = Test::new(name);
    let program = test.folder.join("openvrx.exe");
    std::fs::write(&program, "the old version").unwrap();
    let updates = test.folder.join("updates");
    // It runs in the folder of the downloads.
    test.app.updating.log = updates.join("update.log");
    test.app.updating.with = vec![format!("/c {does}")];
    let options = Options { program: program.clone(), folder: updates, address: Some(format!("http://127.0.0.1:{port}/latest")), automatic: false };
    test.app.prefs.check_for_updates = false;
    test.app.prefs.stop_runtime_on_exit = false;
    test.app.updating.program = Some(program);
    test.app.state.updates.start(Updater::start(options, || {}));
    test.app.state.updates.take(crate::pages::updates::Offer::Update);
    test
}

#[cfg(windows)]
impl Test {
    /// Go on until something is so.
    #[track_caller]
    fn until(&mut self, is_so: impl Fn(&App, &[ViewportCommand]) -> bool) {
        let since = std::time::Instant::now();
        loop {
            let commands = self.frame(0.01);
            if is_so(&self.app, &commands) {
                return;
            }
            assert!(since.elapsed() < Duration::from_secs(30), "{:?}", self.app.state.updates.view);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Nothing closes in the next seconds.
    #[track_caller]
    fn assert_waits(&mut self, what: &str) {
        for _ in 0..3 {
            assert!(self.frame(1.0).is_empty(), "nothing closes during {what}");
        }
        assert_eq!(self.app.state.updates.view.activity, Activity::Ready, "{what}");
        assert!(!self.app.makes_way(), "{what}");
    }
}

/// From the click to the moment in which the installer waits for the app to
/// close, with everything in between that it must not end.
#[cfg(windows)]
#[test]
fn one_click_brings_the_installer_and_makes_way_for_it() {
    use crate::windows::firmware::Firmware;
    use crate::windows::pairing::Pairing;
    use openvrx_room_setup::{RoomSetup, Seen, SetupPlace, Wizard};

    let mut test = with_an_update("click", "echo it runs>>update.log& for /l %i in (1,1,2000000) do @rem ");
    let (firmware, _end) = Firmware::updating();
    test.app.state.tools.firmware = firmware;
    test.until(|app, _| app.state.updates.view.activity == Activity::Ready);
    test.assert_waits("a firmware update");

    let mut wizard = Wizard::new(&RoomSetup::default());
    assert!(wizard.next(&Seen { headset: true, head: Some((glam::Vec3::Y, 0.0)), ..Seen::default() }));
    (test.app.state.tools.firmware, test.app.state.room.wizard) = (Firmware::default(), Some(wizard));
    test.assert_waits("a room setup on this PC");

    // What is left is its first page, which opens by itself.
    test.app.state.room.wizard = Some(Wizard::new(&RoomSetup::default()));
    test.app.model.room_status.set_up_by = Some(SetupPlace::Headset);
    test.assert_waits("a room setup in the headset");

    test.app.model.room_status.set_up_by = None;
    test.app.state.tools.pairing = Pairing::started(test.now);
    test.assert_waits("a pairing");

    test.app.state.tools.pairing = Pairing::default();
    test.until(|_, commands| commands.contains(&ViewportCommand::Close));
    assert_eq!(test.app.state.updates.view.activity, Activity::Started);
    assert!(test.app.makes_way());
    assert_eq!(std::fs::read_to_string(&test.app.updating.log).unwrap(), "it runs\r\n", "it has said that it is there");
    test.app.model.apply(crate::backend::Update::Conn(crate::backend::Conn::Connected));
    assert!(test.app.ending().is_some_and(|ending| ending.stops), "the runtime ends with it, whatever the user wants otherwise");
}

/// Otherwise OpenVRX would be gone, and nobody would start it again.
#[cfg(windows)]
#[test]
fn openvrx_stays_open_when_the_installer_ends_right_away() {
    let mut test = with_an_update("stopped", "exit 3");
    test.until(|app, commands| {
        assert!(commands.is_empty(), "nothing closes");
        matches!(app.state.updates.view.activity, Activity::UpdateFailed(Problem::NotStarted(_)))
    });
    assert!(!test.app.makes_way() && test.app.state.updates.needs_card());
}
