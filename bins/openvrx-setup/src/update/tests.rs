//! Updates in a temporary folder.  The versions of OpenVRX are copies of
//! Windows' command interpreter with a few bytes at the end that tell them
//! apart, and what they do when they start comes with the request.

use std::cell::RefCell;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::*;
use crate::setup::tests::{FakeSystem, Temp};

/// The new version deletes the note when it works.
const WORKS: &str = "del result.json";
/// The old version, which finds a problem in the note, leaves a sign that it
/// was started.
const OLD: &str = "findstr problem result.json >NUL && (echo it runs>old.txt)";

const FAST: Limits =
    Limits { close: Duration::from_millis(400), runtime: Duration::from_millis(400), file: Duration::from_millis(400), start: Duration::from_secs(20) };

struct Update {
    temp: Temp,
    system: FakeSystem,
    limits: Limits,
    request: Request,
    /// The installer of the new version.
    me: PathBuf,
}

impl Drop for Update {
    fn drop(&mut self) {
        // The program that was started last may take a moment to end.
        let _ = patiently(Duration::from_secs(5), || fs::remove_dir_all(&self.temp.0));
    }
}

/// A program that Windows can run, with `version` at its end.
fn program(version: &str) -> Vec<u8> {
    let shell = std::env::var_os("ComSpec").map_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"), PathBuf::from);
    [&fs::read(shell).unwrap()[..], version.as_bytes()].concat()
}

impl Update {
    /// An OpenVRX at `place`, below the folder of the test.  A new version
    /// `does` something when it starts.
    fn new(name: &str, place: &str, does: &str) -> Update {
        let temp = Temp::new(&format!("update-{name}"));
        let write = |path: &str, version: &str| {
            let file = temp.file(path, "");
            fs::write(&file, program(version)).unwrap();
            file
        };
        let (old, me) = (write(place, "old"), write("updates/openvrx-9.9.9-setup.exe", "new"));
        let folder = old.parent().unwrap().to_owned();
        let request = Request {
            program: old,
            wait_for: 0,
            log: temp.0.join("update.log"),
            result: folder.join("result.json"),
            start_with: vec!["/c".into(), format!("{OLD} || {does}")],
        };
        let system = FakeSystem { root: temp.0.join("shell"), ..Default::default() };
        Update { temp, system, limits: FAST, request, me }
    }

    fn run(&self) -> Result<Vec<&'static str>, String> {
        let steps = RefCell::new(Vec::new());
        update(&self.request, &self.me, &self.system, &self.limits, &mut |step| steps.borrow_mut().push(step)).map(|()| steps.into_inner())
    }

    fn folder(&self) -> &Path {
        self.request.program.parent().unwrap()
    }

    /// What is in the program's folder, by name.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.folder()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    fn is(&self, version: &str) -> bool {
        fs::read(&self.request.program).unwrap() == program(version)
    }

    /// The update failed for this reason, the old version is there as before,
    /// and was started to say so.
    #[track_caller]
    fn assert_kept(&self, problem: &str) {
        assert!(self.is("old"), "the old version is where it was");
        assert!(wait(Duration::from_secs(10), || self.folder().join("old.txt").exists()), "it was started again");
        let note = Outcome::read(&self.request.result).unwrap();
        assert_eq!((note.version.as_str(), note.problem.as_deref()), (VERSION, Some(problem)));
        let name = self.request.program.file_name().unwrap().to_str().unwrap();
        assert_eq!(self.files(), ["old.txt", name, "result.json"], "nothing else is left");
        assert_eq!(*self.system.registered.borrow(), None);
    }
}

#[test]
fn a_new_version_takes_the_place_of_the_old_one() {
    // One that was never installed, and has the name its owner gave it.
    let update = Update::new("portable", "Tools/My VR (1).exe", WORKS);
    // It takes a moment until the old one has closed.
    update.system.closes_after.set(2);
    assert_eq!(update.run().unwrap(), ["Waiting for OpenVRX to close", "Copying the program", "Starting OpenVRX"]);
    assert!(update.is("new"));
    assert_eq!(update.files(), ["My VR (1).exe"], "the old one and the note are gone");
    assert!(update.me.exists() && !same(&update.me, &update.request.program));
    assert_eq!((update.system.closes_after.get(), update.system.asked_to_stop.get()), (0, 0));
    // Nothing is registered, and there are no shortcuts.
    assert_eq!(*update.system.registered.borrow(), None);
    assert!(!update.system.root.exists());
}

#[test]
fn an_installed_copy_stays_installed() {
    let update = Update::new("installed", "Programs/OpenVRX/openvrx.exe", WORKS);
    let dir = update.folder().to_owned();
    *update.system.registered.borrow_mut() = Some((dir.clone(), 1));
    let shortcut = update.temp.file("shell/StartMenu/OpenVRX.lnk", "the old one");
    update.temp.file("Programs/OpenVRX/openvrxd.exe", "a file of an earlier version");
    update.temp.file("Programs/OpenVRX/notes.txt", "mine");
    update.run().unwrap();
    assert!(update.is("new"));
    assert_eq!(update.files(), ["notes.txt", "openvrx.exe"]);
    assert_eq!(*update.system.registered.borrow(), Some((dir, program("new").len() as u64)));
    assert_eq!(fs::read_to_string(&shortcut).unwrap(), "the old one", "the user may have changed something in it");
    assert!(!update.system.root.join("Desktop").exists(), "the user has none there");
}

#[test]
fn an_installed_copy_is_registered_whatever_else_goes_wrong() {
    let update = Update::new("registered", "OpenVRX/openvrx.exe", WORKS);
    *update.system.registered.borrow_mut() = Some((update.folder().to_owned(), 1));
    let held = hold(&update.temp.file("OpenVRX/openvrxd.exe", "a file of an earlier version"));
    update.run().unwrap();
    drop(held);
    assert_eq!(update.files(), ["openvrx.exe", "openvrxd.exe"]);
    assert_eq!(update.system.registered.borrow().as_ref().map(|(_, bytes)| *bytes), Some(program("new").len() as u64));
}

#[test]
fn a_copy_beside_an_installed_one_isnt_registered() {
    let update = Update::new("beside", "Tools/openvrx.exe", WORKS);
    let elsewhere = update.temp.file("Programs/OpenVRX/openvrx.exe", "installed");
    let registered = Some((elsewhere.parent().unwrap().to_owned(), 9));
    *update.system.registered.borrow_mut() = registered.clone();
    update.run().unwrap();
    assert!(update.is("new"));
    assert_eq!(*update.system.registered.borrow(), registered);
    assert_eq!(fs::read_to_string(elsewhere).unwrap(), "installed");
}

#[test]
fn a_version_that_ends_at_once_gives_way_to_the_old_one() {
    let update = Update::new("ends", "openvrx/openvrx.exe", "exit 3");
    let steps = update.run().unwrap();
    assert_eq!(steps[2..], ["Starting OpenVRX", "Putting the version from before back", "Starting OpenVRX again"]);
    update.assert_kept("The new version ended right after it was started. The version from before was put back.");
}

#[test]
fn a_version_that_never_opens_gives_way_to_the_old_one() {
    let mut update = Update::new("hangs", "openvrx/openvrx.exe", "for /l %i in (1,0,2) do @rem");
    update.limits.start = Duration::from_secs(1);
    // It started a runtime, which has to end, too.
    update.run().unwrap();
    update.assert_kept("The new version didn't open. The version from before was put back.");
}

#[test]
fn a_file_that_is_no_program_gives_way_to_the_old_one() {
    let update = Update::new("no-program", "openvrx/openvrx.exe", WORKS);
    fs::write(&update.me, "this isn't a program").unwrap();
    update.run().unwrap();
    let problem = Outcome::read(&update.request.result).unwrap().problem.unwrap();
    assert!(problem.starts_with("The new version can't be started: ") && problem.ends_with(". The version from before was put back."), "{problem}");
    update.assert_kept(&problem);
}

/// Open a file as a virus scanner does, so that nobody can rename it.
fn hold(file: &Path) -> fs::File {
    const FILE_SHARE_READ: u32 = 1;
    fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(file).unwrap()
}

#[test]
fn a_program_that_is_in_use_for_a_moment_is_replaced_after_it() {
    let mut update = Update::new("scanned", "openvrx/openvrx.exe", WORKS);
    update.limits.file = Duration::from_secs(20);
    let held = hold(&update.request.program);
    let scanner = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        drop(held);
    });
    update.run().unwrap();
    scanner.join().unwrap();
    assert!(update.is("new"));
    assert_eq!(update.files(), ["openvrx.exe"]);
}

#[test]
fn a_program_that_stays_in_use_is_left_alone() {
    let update = Update::new("held", "openvrx/openvrx.exe", WORKS);
    let held = hold(&update.request.program);
    update.run().unwrap();
    drop(held);
    let problem = Outcome::read(&update.request.result).unwrap().problem.unwrap();
    assert!(problem.contains("openvrx.exe can't be replaced: ") && problem.ends_with(". Nothing was changed."), "{problem}");
    update.assert_kept(&problem);
}

/// The folder of a test with versions of OpenVRX by the names of their files.
fn versions<const N: usize>(name: &str, versions: [(&str, &str); N]) -> (Temp, [PathBuf; N]) {
    let temp = Temp::new(&format!("update-{name}"));
    let files = versions.map(|(file, version)| {
        let file = temp.0.join(file);
        fs::write(&file, program(version)).unwrap();
        file
    });
    (temp, files)
}

fn is(file: &Path, version: &str) -> bool {
    fs::read(file).unwrap() == program(version)
}

/// Do something, and say how many times the `program` wasn't there in the
/// meantime, with a look every millisecond.
fn times_missing<T>(program: &Path, goes_on: impl FnOnce() -> T) -> (usize, T) {
    let is_over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let looks = scope.spawn(|| {
            let mut missing = 0;
            while !is_over.load(Ordering::Relaxed) {
                missing += usize::from(fs::metadata(program).is_err_and(|error| error.kind() == io::ErrorKind::NotFound));
                std::thread::sleep(Duration::from_millis(1));
            }
            missing
        });
        let done = goes_on();
        is_over.store(true, Ordering::Relaxed);
        (looks.join().unwrap(), done)
    })
}

/// The PC may go out at any time, and nobody could repair a folder without a
/// program.
#[test]
fn there_is_a_program_at_its_place_all_the_time() {
    let limits = Limits { file: Duration::from_secs(20), ..FAST };
    let (_temp, [program, me]) = versions("gap", [("openvrx.exe", "old"), ("setup.exe", "new")]);
    let [new, old] = [0, 1].map(|number| program.with_file_name(format!("openvrx.exe.replaced-{number}")));

    // A virus scanner opens the new file as soon as it is there, and is still
    // busy with it when it is needed.
    let (seen, needed) = (new.clone(), old.clone());
    let scanner = std::thread::spawn(move || {
        let since = Instant::now();
        let mut held = None;
        while since.elapsed() < Duration::from_secs(20) && (held.is_none() || !needed.exists()) {
            const FILE_SHARE_READ_AND_WRITE: u32 = 3;
            held = held.or_else(|| fs::File::options().read(true).share_mode(FILE_SHARE_READ_AND_WRITE).open(&seen).ok());
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(700));
        held.is_some()
    });
    let (missing, done) = times_missing(&program, || exchange(&program, hold(&me), &limits));
    assert!(scanner.join().unwrap(), "the new file was held");
    assert_eq!((missing, done), (0, Ok(old.clone())));
    assert!(is(&program, "new") && is(&old, "old") && !new.exists());

    // The same when the old one takes its place back.
    let held = hold(&old);
    let scanner = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        drop(held);
    });
    let (missing, done) = times_missing(&program, || put_back(&program, &old, &limits));
    scanner.join().unwrap();
    assert_eq!((missing, done), (0, Ok(())));
    assert!(is(&program, "old") && !old.exists());
}

/// Run a version of OpenVRX for a few seconds.
fn run(program: &Path) -> Child {
    Command::new(program).args(["/c", "for /l %i in (1,1,6000000) do @rem "]).stdin(Stdio::null()).spawn().unwrap()
}

fn end(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_program_that_still_runs_is_replaced_in_one_step() {
    let limits = Limits { file: Duration::from_secs(20), ..FAST };
    let (_temp, [program, me]) = versions("runs", [("openvrx.exe", "old"), ("setup.exe", "new")]);
    let mut child = run(&program);
    let (missing, done) = times_missing(&program, || exchange(&program, hold(&me), &limits));
    let still_runs = child.try_wait().unwrap().is_none();
    end(child);
    let old = done.unwrap();
    assert!(still_runs && missing == 0, "{still_runs}, {missing}");
    assert!(is(&program, "new") && is(&old, "old"));
}

/// A USB stick may be such a drive.  There, and with a write-protected
/// program, it takes two steps.
#[test]
fn a_program_that_cant_be_replaced_in_one_step_is_replaced_all_the_same() {
    for case in ["ended", "runs", "protected"] {
        let (_temp, [program, new]) = versions(&format!("steps-{case}"), [("openvrx.exe", "old"), ("openvrx.exe.replaced-0", "new")]);
        let old = program.with_file_name("openvrx.exe.replaced-1");
        let child = (case == "runs").then(|| run(&program));
        if case == "protected" {
            let mut permissions = fs::metadata(&program).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&program, permissions).unwrap();
            keep(&program, &old, &FAST, |from, to| fs::hard_link(from, to)).unwrap();
        } else {
            keep(&program, &old, &FAST, |_, _| Err(io::ErrorKind::Unsupported.into())).unwrap();
        }
        assert!(is(&old, "old"), "{case}");
        assert_eq!(take_place(&program, &new, &old, &FAST), Ok(()), "{case}");
        assert!(is(&program, "new") && is(&old, "old") && !new.exists(), "{case}");
        if let Some(child) = child {
            end(child);
        }
    }
}

#[test]
fn nobody_can_change_the_installer_before_it_is_copied() {
    let update = Update::new("swapped", "openvrx/openvrx.exe", WORKS);
    update.system.closes_after.set(2);
    let mut tries = Vec::new();
    super::update(&update.request, &update.me, &update.system, &update.limits, &mut |step| {
        if ["Waiting for OpenVRX to close", "Copying the program"].contains(&step) {
            let renamed = fs::rename(&update.me, update.me.with_extension("aside"));
            tries.push((renamed.is_ok(), fs::write(&update.me, program("somebody else's")).is_ok()));
        }
    })
    .unwrap();
    assert_eq!(tries, [(false, false); 2]);
    assert!(update.is("new"));
}

#[test]
fn an_openvrx_that_stays_open_is_left_alone() {
    let update = Update::new("open", "openvrx/openvrx.exe", WORKS);
    update.system.closes_after.set(u32::MAX);
    assert_eq!(update.run().unwrap(), ["Waiting for OpenVRX to close"]);
    assert!(update.is("old"));
    let note = Outcome::read(&update.request.result).unwrap();
    assert_eq!(note.problem.as_deref(), Some("OpenVRX didn't close in time. Nothing was changed."));
    assert_eq!(update.files(), ["openvrx.exe", "result.json"], "it isn't started a second time, and finds the note itself");
}

#[test]
fn a_runtime_that_is_left_is_ended_first() {
    let mut update = Update::new("runtime", "openvrx/openvrx.exe", WORKS);
    update.system.runtime.set(true);
    assert_eq!(update.run().unwrap()[1..3], ["Stopping the runtime", "Copying the program"]);
    assert_eq!(update.system.asked_to_stop.get(), 1);
    assert!(update.is("new"));

    // The one that was just started may still be on its way out.
    let start = Instant::now();
    while let Err(error) = fs::write(&update.request.program, program("old")) {
        assert!(start.elapsed() < Duration::from_secs(20), "{error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    update.system.runtime.set(true);
    update.system.stubborn = true;
    update.run().unwrap();
    update.assert_kept("The runtime doesn't end. Close the VR programs that are running, then try again. Nothing was changed.");
}

#[test]
fn an_openvrx_that_was_opened_in_the_meantime_doesnt_undo_the_update() {
    // The new one brings the open window to the front and ends.
    let mut update = Update::new("meantime", "openvrx/openvrx.exe", "exit 0");
    update.system.window = true;
    update.run().unwrap();
    assert!(update.is("new"));
    assert_eq!(Outcome::read(&update.request.result), Some(Outcome { version: VERSION.into(), problem: None }), "for the next start");
    assert_eq!(update.files(), ["openvrx.exe", "result.json"]);
}

#[test]
fn device_pictures_of_somebodys_own_stay() {
    let update = Update::new("pictures", "openvrx/openvrx.exe", WORKS);
    // As small as a pack can be: nothing but its frame.
    let pack = [&b"OVXPACK1"[..], &8u64.to_le_bytes(), &0u64.to_le_bytes(), b"OVXPEND1"].concat();
    fs::write(&update.request.program, [program("old"), pack.clone()].concat()).unwrap();
    update.run().unwrap();
    assert!(fs::read(&update.request.program).unwrap() == [program("new"), pack].concat());
    assert_eq!(fs::read(&update.me).unwrap(), program("new"), "the installer stays as it was published");
}

#[test]
fn what_nobody_else_can_tell_is_told_by_the_installer() {
    let update = Update::new("both", "openvrx/openvrx.exe", WORKS);
    for file in [&update.me, &update.request.program] {
        fs::write(file, "this isn't a program").unwrap();
    }
    let error = update.run().unwrap_err();
    assert!(error.starts_with("The new version can't be started: ") && error.contains("OpenVRX can't be started again: "), "{error}");
    assert_eq!(update.files(), ["openvrx.exe", "result.json"]);

    // Without a note nobody knows how it went, so nothing is replaced.
    let mut update = Update::new("no-note", "openvrx/openvrx.exe", WORKS);
    update.request.result = update.me.join("result.json");
    let error = update.run().unwrap_err();
    assert!(error.contains("result.json can't be written: ") && error.contains("Nothing was changed."), "{error}");
    assert!(update.is("old"));
}

#[test]
fn the_installer_doesnt_replace_itself() {
    let mut update = Update::new("itself", "openvrx/openvrx.exe", WORKS);
    update.me = update.request.program.clone();
    update.run().unwrap();
    update.assert_kept("The installer can't replace itself.");
}
