//! Operating-system integration on Linux.  What a desktop has to be asked for
//! goes through its portal ([`portal`]); windows and monitors go through X11
//! ([`x11`]), which every common desktop offers, also those that use Wayland.

mod autostart;
mod dialogs;
mod instance;
mod opengl;
mod portal;
mod told;
mod x11;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub use openvrx_compat::process::Process as OtherProcess;

pub use autostart::{autostart_enabled, set_autostart};
pub use dialogs::{pick_file, take_problems};
pub use instance::SingleInstance;
pub use opengl::best_kind;
pub use portal::system_mode;
pub use told::when_told_to_end;
pub use x11::{is_usable as can_use_x11, monitors, refresh_rate, work_area};

use crate::prefs::TimeOfDay;

/// How long opening a folder may keep the window waiting for an answer.  What
/// comes later only gets into the log.
const OPENING: Duration = Duration::from_millis(500);

/// Do something about a folder or file on a thread of its own, and wait a
/// moment for how it went.
fn briefly(what: String, job: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let failed = what.clone();
    std::thread::Builder::new()
        .name("openvrx-open".into())
        .spawn(move || {
            let done = job();
            if let Err(why) = &done {
                tracing::warn!("{what}: {why}");
            }
            // Nobody waits any more when it took long.
            let _ = tx.send(done);
        })
        .map_err(|e| format!("{failed}: {e}"))?;
    match rx.recv_timeout(OPENING) {
        Ok(done) => done.map_err(|why| format!("{failed}: {why}")),
        Err(_) => Ok(()),
    }
}

/// Opens a folder or file with the desktop's own program for it.
pub fn open(path: &Path) -> Result<(), String> {
    let (what, path) = (format!("could not open {}", path.display()), path.to_owned());
    briefly(what, move || xdg_open(&path))
}

/// Shows a file selected in its folder, or just the folder where the file
/// manager can't be asked for that.
pub fn reveal(path: &Path) -> Result<(), String> {
    let (what, path) = (format!("could not show {}", path.display()), path.to_owned());
    briefly(what, move || {
        portal::show_in_folder(&path).or_else(|why| {
            tracing::debug!(why, "no file manager shows a single file; opening its folder");
            xdg_open(path.parent().unwrap_or(&path))
        })
    })
}

/// Waits until `xdg-open` has ended, which on some desktops is only when the
/// opened program has.
fn xdg_open(path: &Path) -> Result<(), String> {
    let run = Command::new("xdg-open").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    match run {
        Ok(status) if status.success() => Ok(()),
        // The numbers are in its manual.
        Ok(status) if status.code() == Some(3) => Err("no program is set for it on this desktop".into()),
        Ok(status) => Err(format!("xdg-open failed ({status})")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err("the program xdg-open isn't installed (package xdg-utils)".into()),
        Err(e) => Err(format!("xdg-open can't be started: {e}")),
    }
}

/// Nothing to do: the windows go with the event loop.
pub fn hide_windows() {}

/// Nothing to do: the windows go with the event loop.
pub fn finish_windows() {}

/// Nobody knows here, so the window counts as seen.
pub fn own_window_is_covered(_title: &str) -> bool {
    false
}

/// End this process at once, whatever its threads and libraries do.
pub fn end_process(code: i32) -> ! {
    // SAFETY: no preconditions; unlike `exit` it runs no more code of this
    // process.
    unsafe { libc::_exit(code) }
}

/// Ask the window system to show this viewport's window in front.
pub fn bring_to_front(ctx: &egui::Context, _title: &str) -> bool {
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    true
}

/// Nothing to do: the window system shows pop-ups as they were built.
pub fn show_popup(_title: &str, _activate: bool) {}

/// The local time.
pub fn time_of_day() -> Option<TimeOfDay> {
    // SAFETY: both calls get pointers to values that outlive them; `tm` is
    // plain data, and its zone name isn't used.
    let now = unsafe {
        let seconds = libc::time(std::ptr::null_mut());
        let mut now: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&seconds, &mut now).is_null()).then_some(now)
    }?;
    Some(TimeOfDay::at(now.tm_hour.try_into().ok()?, now.tm_min.try_into().ok()?))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute())
}

/// The Steam installation folder: the distribution's package, or the one from
/// Flathub.
pub fn steam_dir() -> Option<PathBuf> {
    let home = home()?;
    let places = [".steam/steam", ".local/share/Steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"];
    places.map(|place| home.join(place)).into_iter().find(|p| p.is_dir())
}

/// Whether a program with this name can be started.
fn is_installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|folder| folder.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_is_the_one_on_the_clock() {
        let date = Command::new("date").arg("+%H:%M").output().unwrap();
        let shown = String::from_utf8(date.stdout).unwrap();
        let (now, shown) = (time_of_day().unwrap(), TimeOfDay::parse(&shown).unwrap());
        // A minute may have ended in between.
        assert!([shown, shown.moved(1)].contains(&now) || shown == now.moved(1), "{now} and {shown}");
    }

    #[test]
    fn what_cannot_be_opened_is_said() {
        let error = briefly("could not open the folder".into(), || Err("nothing opens it".into())).unwrap_err();
        assert_eq!(error, "could not open the folder: nothing opens it");
        if is_installed("xdg-open") {
            return eprintln!("skipped: xdg-open is here, and what it does with a missing folder depends on the desktop");
        }
        // Without the time that `open` waits for it: looking for a program can
        // take long.
        let error = xdg_open(Path::new("/openvrx-no-such-folder")).unwrap_err();
        assert!(error.contains("xdg-open isn't installed"), "{error}");
    }

    #[test]
    fn programs_are_looked_for_where_a_shell_does() {
        assert!(is_installed("sh") && !is_installed("openvrx-no-such-program"));
    }
}
