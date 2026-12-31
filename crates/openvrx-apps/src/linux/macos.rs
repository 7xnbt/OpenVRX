//! Processes on macOS: see `openvrx_core::processes`.

use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use openvrx_core::processes;

/// The time in the units of [`Process::started`].
pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_micros() as u64)
}

/// A process, whether it still runs or not.
#[derive(Debug)]
pub(crate) struct Process(processes::Process);

impl Process {
    /// Open it.  `None` when it has ended, or belongs to another user.
    pub fn open(id: u32) -> Option<Self> {
        processes::Process::open(id).map(Self)
    }

    /// Whether it has ended.
    #[cfg(test)]
    pub fn has_ended(&self) -> bool {
        self.0.has_ended()
    }

    /// Its program.
    pub fn program(&self) -> Option<PathBuf> {
        self.0.program()
    }

    /// Always `None`: nobody needs it here, as Steam starts no VR games.
    pub fn arguments(&self) -> Option<Vec<String>> {
        None
    }

    /// When it was started, in microseconds since 1970.
    pub fn started(&self) -> Option<u64> {
        (!self.0.has_ended()).then(|| self.0.started())
    }

    /// End it at once.
    pub fn end(&self) -> io::Result<()> {
        match self.0.signal(libc::SIGKILL) {
            // It has ended by itself, which is just as well.
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(()),
            result => result,
        }
    }
}

/// The ids of all processes, each with that of the process that started it.
pub(crate) fn processes() -> io::Result<Vec<(u32, u32)>> {
    let ids = processes::ids().ok_or_else(|| io::Error::other("macOS listed no process at all"))?;
    Ok(ids.into_iter().filter_map(|id| Some((id, processes::parent_of(id)?))).collect())
}
