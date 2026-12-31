//! The desktop tells logind that it has locked the screen, and `loginctl`
//! tells everybody who asks.  Not every desktop does that; GNOME and KDE do.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often it is asked.
const INTERVAL: Duration = Duration::from_secs(3);
/// The same after it couldn't tell.
const INTERVAL_REFUSED: Duration = Duration::from_secs(60);

/// The screen is locked, as far as is known.  Doesn't wait: what it says can
/// be some seconds old.
pub fn is_locked() -> bool {
    static WATCH: Mutex<Watch> = Mutex::new(Watch { asking: None, asked: None, locked: false, refused: false });
    // Nothing in there can be half done.
    WATCH.lock().unwrap_or_else(|broken| broken.into_inner()).look(Instant::now(), ask)
}

/// `auto` is the session of this process, or else the one that the user sees.
fn ask() -> Command {
    let mut command = Command::new("loginctl");
    command.args(["show-session", "auto", "--property=LockedHint", "--value"]);
    command
}

struct Watch {
    /// It is being asked.
    asking: Option<Child>,
    /// When it was asked last.
    asked: Option<Instant>,
    locked: bool,
    /// It couldn't tell.
    refused: bool,
}

impl Watch {
    fn look(&mut self, now: Instant, ask: impl FnOnce() -> Command) -> bool {
        if let Some(child) = &mut self.asking {
            match child.try_wait() {
                Ok(None) => return self.locked,
                Ok(Some(status)) => {
                    let mut said = String::new();
                    let read = child.stdout.take().map(|output| output.take(100).read_to_string(&mut said));
                    match said.trim() {
                        "yes" if status.success() => self.answer(true),
                        "no" if status.success() => self.answer(false),
                        said => self.refuse(&format!("loginctl said {said:?} and ended with {status} ({read:?})")),
                    }
                }
                Err(error) => self.refuse(&error.to_string()),
            }
            self.asking = None;
        }
        let interval = if self.refused { INTERVAL_REFUSED } else { INTERVAL };
        if self.asked.is_none_or(|asked| now.saturating_duration_since(asked) >= interval) {
            self.asked = Some(now);
            match ask().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
                Ok(child) => self.asking = Some(child),
                Err(error) => self.refuse(&format!("loginctl can't be started: {error}")),
            }
        }
        self.locked
    }

    fn answer(&mut self, locked: bool) {
        (self.locked, self.refused) = (locked, false);
    }

    fn refuse(&mut self, reason: &str) {
        self.locked = false;
        if !std::mem::replace(&mut self.refused, true) {
            tracing::warn!(reason, "it can't be told whether the screen is locked, so VR doesn't pause for that");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(what: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", what]);
        command
    }

    /// Wait for the answer to what was asked.
    fn answered(watch: &mut Watch, now: Instant) -> bool {
        let end = Instant::now() + Duration::from_secs(10);
        while watch.asking.is_some() {
            assert!(Instant::now() < end, "no answer");
            watch.look(now, || unreachable!("it was asked just now"));
            std::thread::sleep(Duration::from_millis(5));
        }
        watch.locked
    }

    #[test]
    fn the_answer_counts_until_the_next_one() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = Watch { asking: None, asked: None, locked: false, refused: false };
        assert!(!watch.look(at(0), || say("echo yes")), "not known yet");
        assert!(answered(&mut watch, at(1)));
        assert!(watch.look(at(4), || say("echo no")), "the last answer");
        assert!(!answered(&mut watch, at(5)));
        watch.look(at(8), || say("echo yes"));
        assert!(answered(&mut watch, at(9)));
        // A PC without logind.
        watch.look(at(12), || say("exit 1"));
        assert!(!answered(&mut watch, at(13)) && watch.refused);
        watch.look(at(20), || unreachable!("not so soon"));
        watch.look(at(80), || say("echo yes"));
        assert!(answered(&mut watch, at(81)) && !watch.refused);
        watch.look(at(90), || Command::new("/there/is/no/such/program"));
        assert!(watch.refused && !watch.locked);
    }
}
