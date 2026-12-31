//! The runtime's process on Linux: watching it, and starting it.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};

use openvrx_ipc::protocol::Endpoint;

/// Variables that do so on Linux only: Steam gives a game other libraries, and
/// one that draws Steam's overlay into it.
pub(super) const OF_THIS_PROGRAM: [&str; 2] = ["LD_PRELOAD", "LD_LIBRARY_PATH"];

/// The runtime's process, to notice when it ends.  This stays that process,
/// also when another one gets its number later.
pub(super) struct Process(OwnedFd);

impl Process {
    pub(super) fn open(pid: u32) -> Option<Self> {
        let number = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: plain call; the new descriptor gets one owner.
        unsafe {
            let file = libc::syscall(libc::SYS_pidfd_open, number, 0);
            (file >= 0).then(|| Self(OwnedFd::from_raw_fd(file as RawFd)))
        }
    }

    pub(super) fn has_ended(&self) -> bool {
        let mut poll = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one structure that outlives the call, which doesn't wait.
        unsafe { libc::poll(&mut poll, 1, 0) == 1 }
    }
}

/// The path to connect to.
pub(super) fn address(endpoint: Endpoint) -> Option<String> {
    let Endpoint::Unix(path) = endpoint else { return None };
    match path.into_os_string().into_string() {
        Ok(path) => Some(path),
        Err(path) => {
            tracing::error!(?path, "OpenVRX can't use a folder whose name isn't UTF-8");
            None
        }
    }
}

/// Start the command that `make` makes, so that it doesn't end with this
/// program.
pub(super) fn start(make: impl Fn() -> Command) -> io::Result<Child> {
    let mut command = make();
    // SAFETY: the function runs in the new process before its program does, and
    // only makes system calls.
    unsafe {
        command.pre_exec(|| {
            // Out of the terminal and the group of this program: closing the
            // terminal, or ending the group, must not end the runtime.
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            // What this program ignores the runtime would ignore as well, and
            // then never learn how its own programs ended.
            for signal in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
                if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    command.spawn()
}

/// Why this program must not start the runtime, if there is a reason.
pub(super) fn may_not_start() -> Option<&'static str> {
    // It would run as this user too, and then the programs of the one it
    // belongs to couldn't talk to it.
    // SAFETY: the call has no arguments and can't fail.
    let user = unsafe { libc::geteuid() };
    belongs_to_another(&openvrx_core::logging::runtime_dir(), user).then_some("this program runs as another user, such as root; start OpenVRX first")
}

fn belongs_to_another(folder: &Path, user: u32) -> bool {
    std::fs::metadata(folder).is_ok_and(|about| about.uid() != user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_process_is_noticed_before_anybody_has_waited_for_it() {
        let mut child = Command::new("sleep").arg("20").spawn().unwrap();
        let process = Process::open(child.id()).unwrap();
        assert!(!process.has_ended());
        child.kill().unwrap();
        for _ in 0..1000 {
            if process.has_ended() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(process.has_ended());
        child.wait().unwrap();
        assert!(process.has_ended());
        assert!(Process::open(0).is_none() && Process::open(u32::MAX).is_none());
    }

    #[test]
    fn what_is_started_is_in_no_group_of_this_program() {
        let mut child = start(|| {
            let mut command = Command::new("sleep");
            command.arg("20");
            command
        })
        .unwrap();
        // SAFETY: plain calls.
        let (session, ours) = unsafe { (libc::getsid(child.id() as i32), libc::getsid(0)) };
        assert_eq!(session, child.id() as i32);
        assert_ne!(session, ours);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn what_is_started_ignores_nothing() {
        // SAFETY: a plain call.  No other test needs this signal.
        unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
        let mut child = start(|| {
            let mut command = Command::new("sh");
            command.args(["-c", "grep SigIgn /proc/self/status"]).stdout(std::process::Stdio::piped());
            command
        })
        .unwrap();
        let mut said = String::new();
        io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut said).unwrap();
        child.wait().unwrap();
        // SAFETY: as above.
        unsafe { libc::signal(libc::SIGHUP, libc::SIG_DFL) };
        let ignored = u64::from_str_radix(said.split_whitespace().nth(1).unwrap(), 16).unwrap();
        for signal in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            assert_eq!(ignored >> (signal - 1) & 1, 0, "signal {signal}");
        }
    }

    #[test]
    fn only_the_owner_of_the_runtimes_folder_starts_it() {
        let folder = std::env::temp_dir().join(format!("openvrx-owner-{}", std::process::id()));
        assert!(!belongs_to_another(&folder, 0), "there is none yet");
        std::fs::create_dir_all(&folder).unwrap();
        // SAFETY: the call has no arguments and can't fail.
        let me = unsafe { libc::geteuid() };
        assert!(!belongs_to_another(&folder, me));
        assert!(belongs_to_another(&folder, me + 1));
        std::fs::remove_dir(folder).unwrap();
    }
}
