//! Processes on Linux, from `/proc` and through the kernel's file descriptors
//! for processes, which never mean another process that has the number later.

use std::io::{self, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::OnceLock;

use openvrx_core::processes::program_of as program;
use serde::{Deserialize, Serialize};

/// How long Linux gets to end a process, in ms.  It takes a moment on a busy
/// PC, longer when a driver still works for the process.
const END_WITHIN: i32 = 2000;

/// A process in the list of all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its number.
    pub pid: u32,
    /// Its program's file name, such as `vrserver`.  For the programs of
    /// other users it is only the first 15 letters of what the process calls
    /// itself.
    pub name: String,
}

/// All processes that this user can see, or an error when not all of them
/// could be read.  The list
/// may be out of date by the time it is read.
pub fn list() -> io::Result<Vec<Listed>> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Some(pid) = entry?.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        if let Some(name) = name(pid)? {
            all.push(Listed { pid, name });
        }
    }
    if all.is_empty() {
        return Err(io::Error::other("Linux listed no process at all"));
    }
    Ok(all)
}

/// `None` when it has ended since, or can't be seen.
fn name(pid: u32) -> io::Result<Option<String>> {
    if let Some(name) = program(pid).and_then(|program| Some(program.file_name()?.to_string_lossy().into_owned())) {
        return Ok(Some(name));
    }
    match std::fs::read(format!("/proc/{pid}/comm")) {
        Ok(name) => Ok(Some(String::from_utf8_lossy(&name).trim_end_matches('\n').to_owned())),
        Err(error) if error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
        // Some systems keep the processes of other users secret.  Those have
        // nothing to do with this user's SteamVR.
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Ok(None),
        Err(error) => Err(error),
    }
}

/// A process told apart from later ones with the same number: Linux gives
/// numbers out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// Its number.
    pub pid: u32,
    /// When it started: Linux' clock ticks since the PC was started, mixed
    /// with a number that is another one after the next start of the PC.
    pub started: u64,
}

impl Identity {
    /// This process.
    pub fn current() -> Self {
        let pid = std::process::id();
        Self { pid, started: Process::open(pid, false).and_then(|p| p.started()).unwrap_or(0) }
    }

    /// Whether it still runs.  A process that can't be opened counts as
    /// ended: the processes of OpenVRX belong to the user and can be.
    pub fn is_alive(&self) -> bool {
        let Some(process) = Process::open(self.pid, false) else { return false };
        process.started().is_some_and(|started| started == self.started)
    }
}

/// An open process.
pub struct Process {
    file: OwnedFd,
    pid: u32,
}

impl Process {
    /// Open it.  Linux doesn't ask here what it is opened for.
    pub fn open(pid: u32, _terminate: bool) -> Option<Self> {
        let number = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: plain call; the new descriptor gets one owner.
        unsafe {
            let file = libc::syscall(libc::SYS_pidfd_open, number, 0);
            (file >= 0).then(|| Self { file: OwnedFd::from_raw_fd(file as RawFd), pid })
        }
    }

    /// Its number.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// When it started; see [`Identity::started`].  `None` when it has ended.
    pub fn started(&self) -> Option<u64> {
        let text = std::fs::read(format!("/proc/{}/stat", self.pid)).ok()?;
        let text = String::from_utf8_lossy(&text);
        // The name before it may have brackets and spaces of its own.
        let ticks: u64 = text.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
        self.is_running().then_some(ticks ^ this_boot())
    }

    /// Whether it hasn't ended.
    pub fn is_running(&self) -> bool {
        !self.ends_within(0)
    }

    fn ends_within(&self, milliseconds: i32) -> bool {
        let mut poll = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one structure that outlives the call.
        unsafe { libc::poll(&mut poll, 1, milliseconds) == 1 }
    }

    /// Its program file.  `None` for programs of other users, and for one
    /// that has ended.
    pub fn program(&self) -> Option<PathBuf> {
        program(self.pid).filter(|_| self.is_running())
    }

    /// End it at once.  This waits a moment for the end: whoever lists the
    /// processes next would take a dying one for one that runs.
    pub fn terminate(&self) -> io::Result<()> {
        self.signal(libc::SIGKILL)?;
        if !self.ends_within(END_WITHIN) {
            tracing::warn!(pid = self.pid, "a process was told to end and is still ending");
        }
        Ok(())
    }

    /// Ask it to end, so that it can tidy up first.  Linux has no common way
    /// to ask single windows for that, so it is the whole program.  Returns
    /// how many were asked: one, or none if that wasn't possible.
    pub fn close_windows(&self) -> usize {
        usize::from(self.signal(libc::SIGTERM).is_ok())
    }

    fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        // SAFETY: a valid descriptor; no further information is passed.
        if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.file.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) } == 0 {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }
}

/// A number that Linux makes up at every start.
fn this_boot() -> u64 {
    static NUMBER: OnceLock<u64> = OnceLock::new();
    *NUMBER.get_or_init(|| {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        let digits: String = id.chars().filter(char::is_ascii_hexdigit).take(16).collect();
        u64::from_str_radix(&digits, 16).unwrap_or(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn this_process_is_alive_and_listed() {
        let me = Identity::current();
        assert_ne!(me.started, 0);
        assert!(me.is_alive());
        assert!(!Identity { started: me.started ^ 1, ..me }.is_alive(), "another start time is another process");
        let program = Process::open(me.pid, false).unwrap().program().unwrap();
        assert_eq!(program, std::env::current_exe().unwrap());
        let listed = Listed { pid: me.pid, name: program.file_name().unwrap().to_string_lossy().into_owned() };
        assert!(list().unwrap().contains(&listed));
        assert_ne!(this_boot(), 0);
    }

    #[test]
    fn an_ended_process_is_not_alive_even_before_anybody_has_noticed() {
        let mut child = Command::new("sleep").arg("20").spawn().unwrap();
        let process = Process::open(child.id(), false).unwrap();
        let identity = Identity { pid: child.id(), started: process.started().unwrap() };
        assert!(identity.is_alive());
        process.terminate().unwrap();
        assert!(!process.is_running() && !identity.is_alive() && process.program().is_none());
        assert!(child.try_wait().unwrap().is_some(), "it is still ending");
        assert!(process.terminate().is_err() && Process::open(child.id(), false).is_none());
    }

    #[test]
    fn a_process_that_is_asked_to_end_can_tidy_up() {
        let script = "trap 'exit 5' TERM; echo ready; while :; do sleep 0.01; done";
        let mut child = Command::new("sh").args(["-c", script]).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut ready = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut ready).unwrap();
        assert_eq!(Process::open(child.id(), false).unwrap().close_windows(), 1);
        assert_eq!(child.wait().unwrap().code(), Some(5));
    }
}
