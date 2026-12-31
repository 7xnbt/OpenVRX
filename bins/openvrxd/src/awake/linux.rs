//! logind is asked through systemd's own program, `systemd-inhibit`.  It
//! keeps what it asked for as long as the program it runs, here a `cat` that
//! ends as soon as nobody can write to it any more: when it isn't needed, and
//! also when the runtime crashes.
//!
//! That keeps the PC from sleeping.  Whether the monitor stays on as well is
//! up to the desktop.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// What logind was asked for.
#[derive(Default)]
pub struct Awake {
    on: bool,
    helper: Option<Helper>,
    /// A refusal is only worth one line in the log.
    refused: bool,
}

impl Awake {
    /// Ask for the PC to stay awake, or let it sleep again.  Called again and
    /// again: the answer comes later.
    pub fn set(&mut self, on: bool) {
        self.set_through(on, inhibit);
    }

    fn set_through(&mut self, on: bool, program: impl FnOnce() -> Command) {
        if on != self.on {
            self.on = on;
            if on {
                match Helper::start(program()) {
                    Ok(helper) => self.helper = Some(helper),
                    Err(error) => self.refuse(&error.to_string()),
                }
            } else if self.helper.take().is_some_and(|helper| helper.holds) {
                tracing::info!("the headset isn't used: the PC may sleep");
            }
        }
        match self.helper.as_mut().and_then(Helper::news) {
            Some(News::Holds) => tracing::info!("the headset is used: the PC stays awake"),
            Some(News::Ended(reason)) => {
                self.helper = None;
                self.refuse(&reason);
            }
            None => {}
        }
    }

    fn refuse(&mut self, reason: &str) {
        if !std::mem::replace(&mut self.refused, true) {
            tracing::warn!(reason, "systemd-inhibit can't keep the PC awake, so it may go to sleep while the headset is used");
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.set(false);
    }
}

fn inhibit() -> Command {
    let mut command = Command::new("systemd-inhibit");
    command.args(["--what=idle", "--mode=block", "--who=OpenVRX", "--why=A VR headset is used", "cat"]);
    command
}

enum News {
    /// The PC stays awake from now on.
    Holds,
    /// It doesn't, or not any more, for this reason.
    Ended(String),
}

/// The running program.
struct Helper {
    child: Child,
    holds: bool,
}

impl Helper {
    fn start(mut command: Command) -> io::Result<Self> {
        // A group of its own: Ctrl+C in the terminal isn't for it.
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn()?;
        // This comes back once logind has agreed.  When the program has ended
        // already, that is noticed by its output.
        let _ = child.stdin.as_mut().map(|input| input.write_all(b"\n"));
        Ok(Self { child, holds: false })
    }

    /// What has changed since the last call.  Doesn't wait.
    fn news(&mut self) -> Option<News> {
        let output = self.child.stdout.as_mut()?;
        let mut about = libc::pollfd { fd: output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one structure, for an open descriptor.
        if unsafe { libc::poll(&mut about, 1, 0) } != 1 {
            return None;
        }
        match output.read(&mut [0; 16]) {
            Ok(read) if read > 0 => (!std::mem::replace(&mut self.holds, true)).then_some(News::Holds),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => None,
            _ => Some(News::Ended(self.reason())),
        }
    }

    /// Why it has ended.
    fn reason(&mut self) -> String {
        let status = match self.child.wait() {
            Ok(status) => status.to_string(),
            Err(error) => error.to_string(),
        };
        let mut said = String::new();
        let _ = self.child.stderr.take().map(|errors| errors.take(1000).read_to_string(&mut said));
        if said.trim().is_empty() { format!("it ended with {status}") } else { said.trim().to_owned() }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // Nobody can write to `cat` any more, so it ends, and the program
        // around it with it.
        drop(self.child.stdin.take());
        let child = &mut self.child;
        for _ in 0..100 {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        tracing::warn!("systemd-inhibit doesn't end by itself");
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::*;

    fn wait(what: &str, mut happened: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !happened() {
            assert!(Instant::now() < end, "{what} didn't happen");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn holds(awake: &Awake) -> bool {
        awake.helper.as_ref().is_some_and(|helper| helper.holds)
    }

    #[test]
    fn it_holds_once_the_program_answers_and_ends_with_the_wish() {
        let mut awake = Awake::default();
        wait("the answer", || {
            awake.set_through(true, || Command::new("cat"));
            holds(&awake)
        });
        let pid = awake.helper.as_ref().unwrap().child.id();
        awake.set_through(false, || unreachable!());
        assert!(awake.helper.is_none() && !awake.refused);
        assert!(!Path::new(&format!("/proc/{pid}")).exists(), "it has ended");
    }

    #[test]
    fn a_refusal_is_noticed_and_its_reason_kept() {
        let mut refusing = Command::new("sh");
        let mut helper = Helper::start({
            refusing.args(["-c", "echo 'Access denied' >&2; exit 1"]);
            refusing
        })
        .unwrap();
        wait("the end", || match helper.news() {
            Some(News::Ended(reason)) => {
                assert_eq!(reason, "Access denied");
                true
            }
            Some(News::Holds) => panic!("it refused"),
            None => false,
        });
        let mut awake = Awake::default();
        awake.set_through(true, || Command::new("/there/is/no/such/program"));
        assert!(awake.refused && awake.helper.is_none());
        awake.set_through(true, || unreachable!("it isn't tried again and again"));
    }

    #[test]
    fn logind_knows_of_it_as_long_as_it_is_wanted() {
        if !Path::new("/run/systemd/seats").exists() {
            eprintln!("logind doesn't run here, so it can't be asked");
            return;
        }
        let mut awake = Awake::default();
        wait("logind's agreement", || {
            awake.set(true);
            assert!(!awake.refused);
            holds(&awake)
        });
        // The program that asked is the child.
        let pid = awake.helper.as_ref().unwrap().child.id().to_string();
        let listed = || {
            let list = Command::new("systemd-inhibit").args(["--list", "--no-legend", "--no-pager"]).output().unwrap();
            String::from_utf8_lossy(&list.stdout).lines().any(|line| line.contains("OpenVRX") && line.split_whitespace().any(|word| word == pid))
        };
        assert!(listed());
        drop(awake);
        wait("its end", || !listed());
    }
}
