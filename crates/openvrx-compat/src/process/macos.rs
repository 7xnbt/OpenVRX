//! Processes on macOS: see `openvrx_core::processes`.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use openvrx_core::processes::{self, program_of};
use serde::{Deserialize, Serialize};

/// How long macOS gets to end a process.
const END_WITHIN: Duration = Duration::from_secs(2);

/// A process in the list of all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its number.
    pub pid: u32,
    /// Its program's file name.
    pub name: String,
}

/// All processes whose program is known.  The list may be out of date by the
/// time it is read.
pub fn list() -> io::Result<Vec<Listed>> {
    let ids = processes::ids().ok_or_else(|| io::Error::other("macOS listed no process at all"))?;
    let named = |pid| Some(Listed { pid, name: program_of(pid)?.file_name()?.to_string_lossy().into_owned() });
    Ok(ids.into_iter().filter_map(named).collect())
}

/// A process told apart from later ones with the same number: macOS gives
/// numbers out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// Its number.
    pub pid: u32,
    /// When it started, in microseconds since 1970.
    pub started: u64,
}

impl Identity {
    /// This process.
    pub fn current() -> Self {
        let pid = std::process::id();
        Self { pid, started: Process::open(pid, false).and_then(|process| process.started()).unwrap_or(0) }
    }

    /// Whether it still runs.  A process that can't be opened counts as
    /// ended: the processes of OpenVRX belong to the user and can be.
    pub fn is_alive(&self) -> bool {
        Process::open(self.pid, false).is_some_and(|process| process.started() == Some(self.started))
    }
}

/// An open process.
pub struct Process(processes::Process);

impl Process {
    /// Open it.  macOS doesn't ask here what it is opened for.
    pub fn open(pid: u32, _terminate: bool) -> Option<Self> {
        processes::Process::open(pid).map(Self)
    }

    /// Its number.
    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    /// When it started; see [`Identity::started`].  `None` when it has ended.
    pub fn started(&self) -> Option<u64> {
        self.is_running().then(|| self.0.started())
    }

    /// Whether it hasn't ended.
    pub fn is_running(&self) -> bool {
        !self.0.has_ended()
    }

    /// Its program file.  `None` for one that has ended.
    pub fn program(&self) -> Option<PathBuf> {
        self.0.program()
    }

    /// End it at once.  This waits a moment for the end: whoever lists the
    /// processes next would take a dying one for one that runs.
    pub fn terminate(&self) -> io::Result<()> {
        self.0.signal(libc::SIGKILL)?;
        if !self.0.ends_within(END_WITHIN) {
            tracing::warn!(pid = self.pid(), "a process was told to end and is still ending");
        }
        Ok(())
    }

    /// Ask it to end, so that it can tidy up first.  Returns how many were
    /// asked: one, or none if that wasn't possible.
    pub fn close_windows(&self) -> usize {
        usize::from(self.0.signal(libc::SIGTERM).is_ok())
    }
}
