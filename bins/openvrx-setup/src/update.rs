//! Puts this version in the place of an OpenVRX that asked for it, and starts
//! it there.  What the two agreed on stands in [`openvrx_update::handover`].
//!
//! The old version lies beside the new one until that has shown that it
//! works.  If it doesn't, the old one is put back and started again, and tells
//! the user why.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use openvrx_assets::ArtPack;
use openvrx_update::handover::{Outcome, Request};
use openvrx_update::{hold, open_to_delete, patiently, reason};

use crate::log;
use crate::setup::{clear, parked_name, same, System, FORMER, PROGRAM, VERSION};

#[cfg(windows)]
mod window;

/// How often to look whether something has happened.
const LOOK: Duration = Duration::from_millis(100);

/// How long to wait for others.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// For OpenVRX to close.  It ends itself 70 seconds after its windows, at
    /// last.
    close: Duration,
    /// For a runtime that is still there to end.
    runtime: Duration,
    /// For a file that another program has open.
    file: Duration,
    /// For the new version to show that it works.
    start: Duration,
}

const LIMITS: Limits =
    Limits { close: Duration::from_secs(90), runtime: Duration::from_secs(20), file: openvrx_update::PATIENCE, start: Duration::from_secs(120) };

/// Why the new version isn't there.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// The old one is where it was.
    Kept(String),
    /// It couldn't be put back, which only the user can do now.
    Lost(String),
}

/// Look again and again whether something has happened.  `false` when it
/// doesn't in time.  The hours in which the PC sleeps don't count.
fn wait(longest: Duration, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..longest.as_millis() / LOOK.as_millis() {
        if done() {
            return true;
        }
        std::thread::sleep(LOOK);
    }
    done()
}

/// Do what `request` asks for, with `me` as the new version.  `step` is told
/// what is happening.  Whatever went wrong is told by the OpenVRX that is
/// started then; an error is what that can't tell.
fn update(request: &Request, me: &Path, system: &dyn System, limits: &Limits, step: &mut dyn FnMut(&'static str)) -> Result<(), String> {
    // OpenVRX has checked this file.  Nobody can change it until it is copied.
    let own = patiently(limits.file, || hold(me));
    step("Waiting for OpenVRX to close");
    if !wait(limits.close, || !system.still_runs(request.wait_for)) {
        log("OpenVRX is still open");
        // It finds the note itself.
        return write_note(request, Some("OpenVRX didn't close in time. Nothing was changed.".into()));
    }
    let problem = match replace(request, me, own, system, limits, step) {
        Ok(()) => return Ok(()),
        Err(Failure::Kept(problem)) => problem,
        Err(Failure::Lost(problem)) => return Err(problem),
    };
    log(&problem);
    step("Starting OpenVRX again");
    let noted = write_note(request, Some(problem.clone()));
    start(request, limits).map_err(|error| format!("{problem}\n\nOpenVRX can't be started again: {}.", reason(&error)))?;
    noted.map_err(|error| format!("{problem}\n\n{error}"))
}

/// `own` is the file of this program, `me`.
fn replace(
    request: &Request,
    me: &Path,
    own: io::Result<fs::File>,
    system: &dyn System,
    limits: &Limits,
    step: &mut dyn FnMut(&'static str),
) -> Result<(), Failure> {
    let program = &request.program;
    if same(me, program) {
        return Err(Failure::Kept("The installer can't replace itself.".into()));
    }
    let own = own.map_err(|error| Failure::Kept(format!("The installer can't read its own file: {}. Nothing was changed.", reason(&error))))?;
    // OpenVRX ends its runtime, but there may be another one, or a stuck one.
    if system.runtime_running() {
        step("Stopping the runtime");
        if !stop_runtime(program, system, limits) {
            return Err(Failure::Kept("The runtime doesn't end. Close the VR programs that are running, then try again. Nothing was changed.".into()));
        }
    }
    step("Copying the program");
    // The new version deletes it, so it must be there before that starts.
    write_note(request, None).map_err(|error| Failure::Kept(format!("{error} Nothing was changed.")))?;
    let old = exchange(program, own, limits)?;
    log(&format!("the version from before is {}", old.display()));

    step("Starting OpenVRX");
    if let Err(problem) = try_out(request, system, limits) {
        log(&problem);
        step("Putting the version from before back");
        if system.runtime_running() && !stop_runtime(program, system, limits) {
            log("the runtime of the new version doesn't end");
        }
        put_back(program, &old, limits).map_err(|error| Failure::Lost(format!("{problem}\n\n{error}")))?;
        return Err(Failure::Kept(format!("{problem} The version from before was put back.")));
    }
    log(&format!("OpenVRX {VERSION} works"));
    settle(program, &old, system);
    Ok(())
}

fn write_note(request: &Request, problem: Option<String>) -> Result<(), String> {
    let note = Outcome { version: VERSION.into(), problem };
    note.write(&request.result).map_err(|error| format!("{} can't be written: {}.", request.result.display(), reason(&error)))
}

fn stop_runtime(program: &Path, system: &dyn System, limits: &Limits) -> bool {
    system.stop_runtime(program);
    wait(limits.runtime, || !system.runtime_running())
}

/// Put a copy of this program, whose file is `own`, where the old one is.
/// Returns where that is now.  Whenever the PC may go out, there is one of
/// them at its place.
fn exchange(program: &Path, own: fs::File, limits: &Limits) -> Result<PathBuf, Failure> {
    // Such names are cleaned up later, should this program end halfway.
    let new = parked_name(program);
    let copied = copy(program, own, &new, limits);
    let old = parked_name(program);
    let done = copied.and_then(|()| keep(program, &old, limits, |from, to| fs::hard_link(from, to)));
    let done = done.map_err(|error| not_replaced(program, &error)).and_then(|()| take_place(program, &new, &old, limits));
    if let Err(failure) = &done {
        // If the old one is lost there, it has only this name.
        let keeps = matches!(failure, Failure::Lost(_)).then_some(&old);
        for file in [&new, &old].into_iter().filter(|file| Some(*file) != keeps) {
            if let Err(error) = clear(file) {
                log(&format!("{} can't be deleted: {error}", file.display()));
            }
        }
    }
    done.map(|()| old)
}

fn not_replaced(program: &Path, error: &io::Error) -> Failure {
    Failure::Kept(format!("{} can't be replaced: {}. Nothing was changed.", program.display(), reason(error)))
}

/// Make the program known as `old`, too.  That stays when another one takes
/// its place.  On a drive where a file can't have two names (`link` fails),
/// it is a copy.
fn keep(program: &Path, old: &Path, limits: &Limits, link: impl Fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    // Whoever keeps it from being replaced would do so with the second name.
    patiently(limits.file, || open_to_delete(program))?;
    link(program, old).or_else(|error| {
        log(&format!("the version from before is copied, as it can't have a second name: {error}"));
        patiently(limits.file, || fs::copy(program, old)).map(drop)
    })
}

/// Put `new` where the program is, which is `old`, too: in one step.
fn take_place(program: &Path, new: &Path, old: &Path, limits: &Limits) -> Result<(), Failure> {
    let Err(error) = patiently(limits.file, || fs::rename(new, program)) else { return Ok(()) };
    // Windows refuses that when the program is write-protected, or still runs
    // and has no second name.  But it can be renamed, if only the new one is
    // free to follow.
    log(&format!("the program can't be replaced in one step: {error}"));
    let away = open_to_delete(new).and_then(|()| clear(old)).and_then(|_| fs::rename(program, old));
    away.map_err(|error| not_replaced(program, &error))?;
    patiently(limits.file, || fs::rename(new, program)).map_err(|error| match put_back(program, old, limits) {
        Ok(()) => not_replaced(program, &error),
        Err(worse) => Failure::Lost(worse),
    })
}

/// Copy this program from its file, `own`, to `new`, with the device pictures
/// that somebody added to their own `program`, and until it is really on the
/// drive.
fn copy(program: &Path, mut own: fs::File, new: &Path, limits: &Limits) -> io::Result<()> {
    let mut file = patiently(limits.file, || fs::File::create(new))?;
    io::copy(&mut own, &mut file)?;
    drop(file);
    if ArtPack::carry_over(program, new)? {
        log("the device pictures at the end of the old version were taken over");
    }
    patiently(limits.file, || fs::File::options().write(true).open(new))?.sync_all()
}

/// Give the old version its place back, whatever is there now: in one step,
/// unless the new one still runs.
fn put_back(program: &Path, old: &Path, limits: &Limits) -> Result<(), String> {
    let back = || patiently(limits.file, || fs::rename(old, program));
    let done = back().or_else(|_| patiently(limits.file, || clear(program)).and_then(|_| back()));
    done.map_err(|error| {
        let [program, old] = [program, old].map(|file| file.display().to_string());
        format!("The version from before can't be put back: {}. It is {old} now; to use it, rename it to {program}.", reason(&error))
    })
}

fn start(request: &Request, limits: &Limits) -> io::Result<Child> {
    let mut command = Command::new(&request.program);
    command.args(&request.start_with).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(folder) = request.program.parent() {
        command.current_dir(folder);
    }
    let child = patiently(limits.file, || command.spawn())?;
    #[cfg(windows)]
    crate::win::let_to_the_front(child.id());
    Ok(child)
}

/// Start the new version, and see whether it deletes the note.
fn try_out(request: &Request, system: &dyn System, limits: &Limits) -> Result<(), String> {
    let mut child = start(request, limits).map_err(|error| format!("The new version can't be started: {}.", reason(&error)))?;
    let mut ended = None;
    wait(limits.start, || {
        ended = child.try_wait().ok().flatten();
        ended.is_some() || !request.result.exists()
    });
    if !request.result.exists() {
        return Ok(());
    }
    match ended {
        // Somebody opened the old version in the meantime, and this one only
        // brought that to the front.  The next start finds the note.
        Some(status) if status.success() && system.app_running() => {
            log("another OpenVRX is open, so the new version shows only at the next start");
            Ok(())
        }
        Some(status) => {
            log(&format!("the new version ended: {status}"));
            Err("The new version ended right after it was started.".into())
        }
        None => {
            if let Err(error) = child.kill().and_then(|()| child.wait()) {
                log(&format!("the new version can't be ended: {error}"));
            }
            Err("The new version didn't open.".into())
        }
    }
}

/// The new version works: do for an installed one what the installer does, and
/// delete the old one.  What goes wrong now does no harm.
fn settle(program: &Path, old: &Path, system: &dyn System) {
    let installed = system.installed().filter(|installed| same(&installed.dir.join(PROGRAM), program));
    if let Some(dir) = installed.map(|installed| installed.dir) {
        if let Err(error) = settle_installed(&dir, program, system) {
            log(&error);
        }
    }
    // The runtime or a virus scanner may still have it open.
    if let Err(error) = patiently(Duration::from_secs(5), || fs::remove_file(old)) {
        log(&format!("{} is deleted later: {error}", old.display()));
    }
}

/// The shortcuts stay as the user has them: they lead to the same file.
fn settle_installed(dir: &Path, program: &Path, system: &dyn System) -> Result<(), String> {
    for path in FORMER.iter().map(|name| dir.join(name)) {
        if let Err(error) = clear(&path) {
            log(&format!("couldn't remove {}, a file of an earlier version: {error}", path.display()));
        }
    }
    let bytes = fs::metadata(program).map_err(|e| format!("couldn't look at {}: {e}", program.display()))?.len();
    system.register(dir, bytes)
}

/// Run as `--update`.  Returns the exit code: 0 when the user knows how it
/// went, 1 when this had to say it, 2 for wrong arguments.
#[cfg(windows)]
pub fn main(arguments: &[String]) -> i32 {
    use std::sync::Arc;

    // Mostly it is done before a window would be of any use.
    const WITHOUT_WINDOW: Duration = Duration::from_secs(3);

    let read = Request::read(arguments);
    crate::open_log(&read.as_ref().map_or_else(|_| crate::log_path(), |(request, _)| request.log.clone()));
    crate::win::only_windows_libraries();
    let tell = |text: &str| {
        log(text);
        crate::win::message_box(&format!("OpenVRX wasn't updated.\n\n{text}"), true);
    };
    let (request, unknown) = match read {
        Ok(read) => read,
        Err(error) => {
            tell(&format!("The installer was started in a wrong way: {error}."));
            return 2;
        }
    };
    // OpenVRX waits for this line, so nothing slow may come before it.
    log(&format!("updating {} to {VERSION}", request.program.display()));
    if !unknown.is_empty() {
        log(&format!("arguments that this version doesn't know: {unknown:?}"));
    }
    let me = match crate::this_program() {
        Ok(me) => me,
        Err(error) => {
            tell(&error);
            return 1;
        }
    };
    let progress = Arc::new(window::Progress::default());
    let shown = Arc::clone(&progress);
    let work = std::thread::spawn(move || {
        let done = update(&request, &me, &crate::win::Windows, &LIMITS, &mut |step| {
            log(step);
            shown.now(step);
        });
        shown.finish();
        done
    });
    if !wait(WITHOUT_WINDOW, || work.is_finished()) {
        // Without it the update goes on just the same.
        if let Err(error) = window::show(progress) {
            log(&format!("the window can't be opened: {error}"));
        }
    }
    match work.join() {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => {
            tell(&error);
            1
        }
        Err(_) => {
            tell("The installer crashed. Install the new version from its page on GitHub.");
            1
        }
    }
}

// The stand-ins for OpenVRX are Windows programs.
#[cfg(all(test, windows))]
mod tests;
