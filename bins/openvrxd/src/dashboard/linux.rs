//! How Linux ends a program together with the one that started it.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

/// Settle what has to be settled before the program starts: it ends when the
/// thread that starts it ends, and that one stays as long as the program does.
pub(super) fn prepare(command: &mut Command) {
    let runtime = std::process::id();
    // SAFETY: the new process only makes system calls between its beginning and
    // the program's.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
                return Err(io::Error::last_os_error());
            }
            // The runtime may have ended before that counted.
            if libc::getppid() as u32 != runtime {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/// Windows needs something that holds the processes together.  Here the new
/// process has settled it by itself.
pub(super) struct Job;

impl Job {
    pub(super) fn new() -> Option<Self> {
        None
    }

    pub(super) fn add(&self, _child: &Child) {}
}

#[cfg(test)]
pub(super) mod testing {
    use crate::dashboard::Program;

    /// What the shell does with a line.
    pub fn program(line: &str) -> Program {
        Program { file: "/bin/sh".into(), arguments: vec!["-c".into(), line.into()] }
    }

    /// A line that takes this long.
    pub fn waits(seconds: u32) -> String {
        format!("sleep {seconds}")
    }
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use super::*;

    /// The runtime may crash, and then nobody is there to end the dashboard.
    #[test]
    fn it_ends_with_the_one_that_started_it() {
        let (sender, pid) = std::sync::mpsc::channel();
        let (leave, left) = std::sync::mpsc::channel::<()>();
        let starter = std::thread::spawn(move || {
            let mut command = Command::new("sleep");
            command.arg("60").stdin(Stdio::null());
            prepare(&mut command);
            sender.send(command.spawn().unwrap()).unwrap();
            let _ = left.recv();
        });
        let mut child = pid.recv().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(child.try_wait().unwrap().is_none(), "it stays as long as that one does");
        drop(leave);
        starter.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "it is still there");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
