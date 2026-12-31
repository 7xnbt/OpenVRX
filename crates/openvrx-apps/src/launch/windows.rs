//! How an application is started on Windows: directly, also a game from Steam.

use std::io;
use std::path::{Path, PathBuf};

use openvrx_ipc::session::AppApi;
use windows_sys::Win32::Foundation::ERROR_ELEVATION_REQUIRED;

use super::ahead::open_ahead;
use super::{prepare, process, uses, Order, RuntimeFiles};
use crate::application::{is_inside, same_path};
use crate::inspect::shown;
use crate::steam;
use crate::win::{is_elevated, processes, short_path, Process};

/// OpenVRX starts them itself, with the arguments that Steam would give them.
pub(crate) const STEAM_STARTS_ITS_GAMES: bool = false;

/// An application that was started.  Dropping this doesn't end it.
#[derive(Debug)]
pub struct Launched {
    /// Its process.  It may only be one that starts the actual game.
    pub pid: u32,
    /// The key it was told.
    pub key: String,
    /// What may keep it from running on OpenVRX, in words for the user.
    pub notes: Vec<String>,
    process: Process,
    program: PathBuf,
    /// The Steam app's folder.
    install: Option<PathBuf>,
    started: u64,
}

impl Launched {
    /// What it ended with; `None` while it runs.
    pub fn exit_code(&self) -> Option<u32> {
        self.process.exit_code()
    }

    /// End the process that was started, for somebody who changed their mind
    /// before it showed anything.  Only that one: a game that a launcher has
    /// started itself goes on.
    pub fn end(&self) -> std::io::Result<()> {
        if self.exit_code().is_some() {
            return Ok(());
        }
        self.process.end()
    }

    /// The process with which Steam has started the same application again, if
    /// it has.  That one runs without OpenVRX, since Steam doesn't know about
    /// it.  Worth asking when the application has ended within its first
    /// minute and nothing has connected to OpenVRX.  The first process ends
    /// before Steam starts the second one, so once isn't enough: ask again
    /// every second or so for a while after the end.
    pub fn restarted_by_steam(&self) -> Option<u32> {
        let install = self.install.as_deref()?;
        let all = processes().inspect_err(|error| tracing::warn!(%error, "the running processes can't be listed")).ok()?;
        all.into_iter().filter(|(id, _)| *id != self.pid).find_map(|(id, parent)| {
            let process = Process::open(id)?;
            // Cheap questions first.
            let started = process.started().filter(|started| *started >= self.started)?;
            let program = process.program()?;
            if !same_path(&program, &self.program) && !is_inside(&program, install) {
                return None;
            }
            // Another process may have the parent's number by now, but then
            // it is younger than its supposed child.
            let parent = Process::open(parent)?;
            let by_steam = parent.started()? <= started && shown(&parent.program()?).eq_ignore_ascii_case("steam.exe");
            by_steam.then_some(id)
        })
    }
}

/// Whether something can be started, as far as that shows before.  The error
/// is a reason for the user.
pub(crate) fn check(order: &Order, runtime: &RuntimeFiles) -> Result<(), String> {
    prepare(order, runtime, &mut Vec::new()).map(|_| ())
}

/// Start something.  The error is a reason for the user.
pub(crate) fn start(order: Order, runtime: &RuntimeFiles) -> Result<Launched, String> {
    let mut notes = Vec::new();
    let changes = prepare(&order, runtime, &mut notes)?;
    if order.steam.is_some() && !steam::is_running() {
        notes.push("Steam isn't running, and some games don't start without it.".into());
    }
    if is_elevated() && uses(order.apis, AppApi::OpenXr) {
        notes.push("OpenVRX runs with administrator rights, and OpenXR programs with such rights use the PC's default runtime.".into());
    }
    let environment = process::environment(std::env::vars_os(), &changes).map_err(|error| format!("Its environment can't be made: {error}"))?;
    let (process, pid) = process::create(order.program, &order.arguments, order.folder, &environment).map_err(|error| refusal(&error))?;
    tracing::info!(key = order.key, program = %order.program.display(), arguments = order.arguments, pid, "started an application");
    // The game doesn't wait for this.
    if let Some(folder) = order.steam.map(|(_, folder)| folder).or_else(|| order.program.parent()) {
        open_ahead(folder);
    }
    Ok(Launched {
        pid,
        key: order.key.to_owned(),
        notes,
        started: process.started().unwrap_or(0),
        process,
        program: order.program.to_owned(),
        install: order.steam.map(|(_, folder)| folder.to_owned()),
    })
}

/// Why Windows didn't start a program.
pub(super) fn refusal(error: &io::Error) -> String {
    if error.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED as i32) {
        "It only runs with administrator rights, which OpenVRX doesn't have.".into()
    } else {
        format!("Windows can't start it: {error}")
    }
}

/// The path with nothing but ASCII in it, by its short name if need be.
/// `None` when there is no such name.
pub(super) fn ascii(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_ascii() {
        return Some(path.to_owned());
    }
    // A file keeps its own name if it can: somebody may look at its ending.
    let (folder, name) = (path.parent()?, path.file_name()?);
    let short = if name.is_ascii() && path.is_file() { short_path(folder).map(|folder| folder.join(name)) } else { short_path(path) };
    match short {
        Ok(short) if short.as_os_str().is_ascii() => Some(short),
        Ok(_) => None,
        Err(error) => {
            tracing::debug!(%error, path = %path.display(), "there is no short name");
            None
        }
    }
}
