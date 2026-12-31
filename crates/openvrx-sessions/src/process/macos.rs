//! Other programs' processes on macOS: see `openvrx_core::processes`.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openvrx_core::processes::{ids, parent_of, Process};
use openvrx_ipc::session::RemoteHandle;

pub use openvrx_core::processes::program_of;

/// What the user calls the system.
pub const SYSTEM: &str = "macOS";
/// Steam's program.
pub const STEAM: &str = "steam_osx";
/// Nobody knows which windows a program has: asking macOS for them isn't part
/// of OpenVRX.
pub const WINDOWS_ARE_UNKNOWN: bool = true;

/// Tells one window from another.  There is none that anybody knows of here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WindowNumber {}

impl WindowNumber {
    /// Whether it belongs to another window.
    pub fn belongs_to_another(&self) -> bool {
        match *self {}
    }

    /// Whether its program still looks at what happens to it.
    pub fn reacts(&self) -> bool {
        match *self {}
    }
}

/// Another program's process.
#[derive(Debug)]
pub struct RunningProcess(Process);

impl RunningProcess {
    /// The process with this number; `None` when there is none, or it belongs
    /// to another user.
    pub fn open(pid: u32) -> Option<Self> {
        Process::open(pid).map(Self)
    }

    /// Its number.
    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    /// Whether it has ended.
    pub fn has_ended(&self) -> bool {
        self.0.has_ended()
    }

    /// The program it runs.
    pub fn program(&self) -> Option<PathBuf> {
        self.0.program()
    }

    /// How long ago it was started.
    pub fn age(&self) -> Option<Duration> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        // The clock may have been changed since.
        (!self.has_ended()).then(|| now.saturating_sub(Duration::from_micros(self.0.started())))
    }

    /// Always an error: nobody asks macOS for them.
    pub fn windows(&self) -> io::Result<BTreeSet<WindowNumber>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "which windows a program has isn't known on macOS"))
    }

    /// Ask it to end (`SIGTERM`), because single windows can't be asked.
    /// Returns how many were asked: one, or none when it has ended.  Doesn't
    /// wait for it.
    pub fn close_windows(&self, _except: &BTreeSet<WindowNumber>) -> io::Result<usize> {
        self.signal(libc::SIGTERM).map(usize::from)
    }

    /// End it, whatever it is doing.
    pub fn end(&self) -> io::Result<()> {
        self.signal(libc::SIGKILL).map(|_| ())
    }

    /// Returns whether there still was somebody to get it.
    fn signal(&self, signal: libc::c_int) -> io::Result<bool> {
        match self.0.signal(signal) {
            Ok(()) => Ok(true),
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// The parent of every process of this user.
pub(super) fn parents() -> io::Result<BTreeMap<u32, u32>> {
    let ids = ids().ok_or_else(|| io::Error::other("macOS listed no process at all"))?;
    // One may have ended since it was listed.
    Ok(ids.into_iter().filter_map(|id| Some((id, parent_of(id)?))).collect())
}

/// When a process was started, to compare it with others.
pub(super) fn started(pid: u32) -> Option<u64> {
    Process::open(pid).map(|process| process.started())
}

/// A program that gets textures and fences.  Nothing can be passed on here.
pub struct ClientProcess {
    pid: u32,
}

impl ClientProcess {
    /// The program with this process id.
    pub fn open(pid: u32) -> Self {
        Self { pid }
    }

    /// Always refused.
    pub fn pass(&self, _handle: u64) -> io::Result<RemoteHandle> {
        let problem = format!("OpenVRX can't share textures and fences with programs (here process {}) on macOS", self.pid);
        Err(io::Error::new(io::ErrorKind::Unsupported, problem))
    }
}
