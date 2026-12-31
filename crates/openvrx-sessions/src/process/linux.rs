//! Other programs' processes on Linux, from `/proc` and through the kernel's
//! file descriptors for processes, which never mean another process that gets
//! the number later.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::time::Duration;

use openvrx_ipc::session::RemoteHandle;

/// What the user calls the system.
pub const SYSTEM: &str = "Linux";
/// Steam's program.
pub const STEAM: &str = "steam";
/// Nobody knows which windows a program has, so it can't be asked to close them
/// and may still ask the user something.  Wayland tells no program about the
/// windows of others.
pub const WINDOWS_ARE_UNKNOWN: bool = true;

/// Full path of the program a process runs; `None` when it has ended, or
/// belongs to another user.  For a Windows program in Wine or Proton it is that
/// one, and not the part of Wine that all of them run in.
pub fn program_of(pid: u32) -> Option<PathBuf> {
    let file = openvrx_core::processes::program_of(pid)?;
    let is_wine = file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("wine"));
    is_wine.then(|| windows_program(&std::fs::read(format!("/proc/{pid}/cmdline")).ok()?)).flatten().or(Some(file))
}

/// The Windows program in the command line of a process of Wine, which is a
/// path as Windows writes it.  Wine shows the whole PC as the drive `Z:`.
fn windows_program(command_line: &[u8]) -> Option<PathBuf> {
    let mut arguments = command_line.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    let program = arguments.find(|argument| argument.to_lowercase().ends_with(".exe"))?.replace('\\', "/");
    Some(program.strip_prefix("Z:").or(program.strip_prefix("z:")).unwrap_or(&program).into())
}

/// Tells one window from another.  There is none that anybody knows of on
/// Linux.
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

/// Another program's process.  Whatever is done to it can't hit a stranger:
/// this stays that process, also when another one gets its number.
#[derive(Debug)]
pub struct RunningProcess {
    pid: u32,
    file: OwnedFd,
}

impl RunningProcess {
    /// The process with this number; `None` when there is none.
    pub fn open(pid: u32) -> Option<Self> {
        let number = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: plain call; the new descriptor gets one owner.
        unsafe {
            let file = libc::syscall(libc::SYS_pidfd_open, number, 0);
            (file >= 0).then(|| Self { pid, file: OwnedFd::from_raw_fd(file as RawFd) })
        }
    }

    /// Its number.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether it has ended.  It has as soon as nothing of it runs any more,
    /// even if the one who started it hasn't noticed yet.
    pub fn has_ended(&self) -> bool {
        let mut poll = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one structure that outlives the call, which doesn't wait.
        unsafe { libc::poll(&mut poll, 1, 0) == 1 }
    }

    /// The program it runs.
    pub fn program(&self) -> Option<PathBuf> {
        // While it runs, the number is its own.
        program_of(self.pid).filter(|_| !self.has_ended())
    }

    /// When it was started, in clock ticks since the PC was.
    fn started(&self) -> Option<u64> {
        // The fields are counted from the one behind the name.
        let ticks = stat(self.pid)?.get(19)?.parse().ok()?;
        (!self.has_ended()).then_some(ticks)
    }

    /// How long ago it was started.
    pub fn age(&self) -> Option<Duration> {
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: plain calls with a structure that outlives them.
        let per_second = unsafe {
            if libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) != 0 {
                return None;
            }
            u64::try_from(libc::sysconf(libc::_SC_CLK_TCK)).ok().filter(|ticks| *ticks != 0)?
        };
        let started = self.started()?;
        let started = Duration::from_secs(started / per_second) + Duration::from_secs(started % per_second) / per_second as u32;
        // A tick is long, so it may have begun after now.
        Some(Duration::new(now.tv_sec as u64, now.tv_nsec as u32).saturating_sub(started))
    }

    /// Always an error: Linux has no list of the windows of other programs that
    /// works everywhere.
    pub fn windows(&self) -> io::Result<BTreeSet<WindowNumber>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Linux doesn't tell which windows a program has"))
    }

    /// Ask it to end (`SIGTERM`), because single windows can't be asked.  Unlike
    /// a window that is asked to close, most programs end at once then and
    /// don't ask the user anything.  Returns how many were asked: one, or none
    /// when it has ended.  Doesn't wait for it.
    pub fn close_windows(&self, _except: &BTreeSet<WindowNumber>) -> io::Result<usize> {
        self.signal(libc::SIGTERM).map(usize::from)
    }

    /// End it, whatever it is doing.
    pub fn end(&self) -> io::Result<()> {
        self.signal(libc::SIGKILL).map(|_| ())
    }

    /// Returns whether there still was somebody to get it.
    fn signal(&self, signal: libc::c_int) -> io::Result<bool> {
        if self.has_ended() {
            return Ok(false);
        }
        // SAFETY: a valid descriptor; no further information is passed.
        if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.file.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) } == 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(false);
        }
        Err(error)
    }
}

/// What the kernel says about a process, from its state on.  The name before
/// that may have spaces and brackets of its own.
fn stat(pid: u32) -> Option<Vec<String>> {
    let text = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let text = String::from_utf8_lossy(&text);
    Some(text.rsplit_once(')')?.1.split_whitespace().map(str::to_owned).collect())
}

/// The parent of every process there is.  Those whose parent has ended have
/// another one, usually the first process of the user or of the PC.
pub(super) fn parents() -> io::Result<BTreeMap<u32, u32>> {
    let mut parents = BTreeMap::new();
    for entry in std::fs::read_dir("/proc")? {
        let Some(pid) = entry?.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        // It may have ended since the folder was read.
        if let Some(parent) = stat(pid).and_then(|stat| stat.get(1)?.parse().ok()) {
            parents.insert(pid, parent);
        }
    }
    if parents.is_empty() {
        return Err(io::Error::other("Linux listed no process at all"));
    }
    Ok(parents)
}

/// When a process was started, to compare it with others.
pub(super) fn started(pid: u32) -> Option<u64> {
    RunningProcess::open(pid)?.started()
}

/// A program that gets textures and fences.  Nothing can be passed on yet.
pub struct ClientProcess {
    pid: u32,
}

impl ClientProcess {
    /// The program with this process id.
    pub fn open(pid: u32) -> Self {
        Self { pid }
    }

    /// Always refused so far.
    pub fn pass(&self, _handle: u64) -> io::Result<RemoteHandle> {
        let problem = format!("OpenVRX can't share textures and fences with programs (here process {}) on Linux yet", self.pid);
        Err(io::Error::new(io::ErrorKind::Unsupported, problem))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::process::Families;

    /// A shell that goes on until it is ended, once it runs its script.
    fn shell(script: &str) -> Child {
        let script = format!("{script} echo x; while :; do sleep 0.01; done");
        let mut child = Command::new("sh").args(["-c", &script]).stdout(Stdio::piped()).spawn().unwrap();
        child.stdout.as_mut().unwrap().read_exact(&mut [0; 2]).unwrap();
        child
    }

    #[test]
    fn a_process_has_a_program() {
        assert_eq!(program_of(std::process::id()), std::env::current_exe().ok());
        assert_eq!(program_of(0), None);
        assert_eq!(program_of(u32::MAX), None);
    }

    #[test]
    fn a_windows_program_is_found_behind_wine() {
        let find = |line: &str| windows_program(line.as_bytes()).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(find("Z:\\home\\me\\Cube World\\Cube.exe\0-vr\0").as_deref(), Some("/home/me/Cube World/Cube.exe"));
        assert_eq!(find("/opt/wine64-preloader\0C:\\Games\\CUBE.EXE\0").as_deref(), Some("C:/Games/CUBE.EXE"));
        assert_eq!(find("wine64\0explorer\0"), None);
        // A process that looks like one of Wine's.
        let folder = std::env::temp_dir().join(format!("openvrx-wine-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let wine = folder.join("wine64-preloader");
        std::fs::copy("/usr/bin/sleep", &wine).unwrap();
        // Another test may start a program while the file is being written, which
        // then can't be run for a moment.
        let mut child = loop {
            match Command::new(&wine).arg0("Z:\\games\\cube.exe").arg("20").spawn() {
                Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => std::thread::sleep(Duration::from_millis(5)),
                other => break other.unwrap(),
            }
        };
        // The kernel tells the command line a moment after the file.
        let began = std::time::Instant::now();
        while std::fs::read(format!("/proc/{}/cmdline", child.id())).unwrap().is_empty() && began.elapsed() < Duration::from_secs(5) {}
        assert_eq!(program_of(child.id()), Some("/games/cube.exe".into()));
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_process_is_known_until_and_after_its_end() {
        let mut child = shell("trap '' TERM;");
        let process = RunningProcess::open(child.id()).unwrap();
        assert!(!process.has_ended());
        assert_eq!(process.program(), std::fs::canonicalize("/bin/sh").ok());
        assert!(process.age().unwrap() < Duration::from_secs(5), "{:?}", process.age());
        let me = RunningProcess::open(std::process::id()).unwrap();
        assert!(me.started().unwrap() <= process.started().unwrap());
        let families = Families::look().unwrap();
        assert!(families.are_related(std::process::id(), child.id(), &[]) && families.are_related(child.id(), std::process::id(), &[]));
        // It doesn't listen.
        assert_eq!(process.close_windows(&BTreeSet::new()).unwrap(), 1);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!process.has_ended());
        process.end().unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(process.has_ended() && process.program().is_none() && process.age().is_none());
        // Nothing happens to anybody any more.
        process.end().unwrap();
        assert_eq!(process.close_windows(&BTreeSet::new()).unwrap(), 0);
        assert!(RunningProcess::open(0).is_none());
    }

    #[test]
    fn a_program_that_is_asked_to_end_can_tidy_up_first() {
        let mut child = shell("trap 'exit 5' TERM;");
        assert_eq!(RunningProcess::open(child.id()).unwrap().close_windows(&BTreeSet::new()).unwrap(), 1);
        assert_eq!(child.wait().unwrap().code(), Some(5));
    }
}
