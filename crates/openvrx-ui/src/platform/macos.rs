//! Operating-system integration on macOS, as far as the preview needs it.  The
//! system is asked through the programs that come with it.

mod dialogs;
#[path = "linux/instance.rs"]
mod instance;
#[path = "linux/told.rs"]
mod told;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::{Pos2, Rect};
use openvrx_brand::color::Mode;

pub use openvrx_compat::process::Process as OtherProcess;

pub use dialogs::{pick_file, take_problems};
pub use instance::SingleInstance;
pub use told::when_told_to_end;

use super::Monitor;
use crate::prefs::TimeOfDay;

/// Opens a folder or file with the program that is set for it.
pub fn open(path: &Path) -> Result<(), String> {
    run_open(Command::new("/usr/bin/open").arg(path)).map_err(|why| format!("could not open {}: {why}", path.display()))
}

/// Shows a file selected in the Finder.
pub fn reveal(path: &Path) -> Result<(), String> {
    run_open(Command::new("/usr/bin/open").arg("-R").arg(path)).map_err(|why| format!("could not show {}: {why}", path.display()))
}

/// `open` ends as soon as it has told the other program.
fn run_open(command: &mut Command) -> Result<(), String> {
    match command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("open failed ({status})")),
        Err(error) => Err(format!("open can't be started: {error}")),
    }
}

/// Always false: launch at login can't be set here.
pub fn autostart_enabled() -> bool {
    false
}

/// Always an error.
pub fn set_autostart(_enabled: bool, _exe: &Path) -> Result<(), String> {
    Err("OpenVRX can't be opened at login on macOS".into())
}

/// Always empty: nothing shows a picture on a monitor of its own here.
pub fn monitors() -> Vec<Monitor> {
    Vec::new()
}

/// Nobody knows here where the menu bar and the Dock are.
pub fn work_area(_point: Pos2) -> Option<Rect> {
    None
}

/// Whether apps are to be light or dark in the system's settings.  The first
/// call waits for the answer; later ones ask again on a thread of their own
/// every now and then, and give the last answer.
pub fn system_mode() -> Option<Mode> {
    const EVERY: Duration = Duration::from_secs(5);
    static KNOWN: Mutex<Option<(Instant, Mode)>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    match &mut *known {
        Some((asked, mode)) => {
            if asked.elapsed() >= EVERY {
                *asked = Instant::now();
                let ask = || {
                    if let Some(mode) = ask_mode() {
                        *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), mode));
                    }
                };
                if let Err(error) = std::thread::Builder::new().name("openvrx-look".into()).spawn(ask) {
                    tracing::debug!(%error, "couldn't start a thread that asks for the system's look");
                }
            }
            Some(*mode)
        }
        None => {
            let mode = ask_mode()?;
            *known = Some((Instant::now(), mode));
            Some(mode)
        }
    }
}

/// The setting only exists while it is dark; else `defaults` fails.
fn ask_mode() -> Option<Mode> {
    let answer = Command::new("/usr/bin/defaults").args(["read", "-g", "AppleInterfaceStyle"]).stdin(Stdio::null()).output();
    let answer = answer.inspect_err(|error| tracing::debug!(%error, "macOS can't be asked for its look")).ok()?;
    let dark = answer.status.success() && answer.stdout.starts_with(b"Dark");
    Some(if dark { Mode::Dark } else { Mode::Light })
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

/// Always `None`: Steam for macOS has neither SteamVR nor its device pictures.
pub fn steam_dir() -> Option<PathBuf> {
    None
}
