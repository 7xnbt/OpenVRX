//! An application that was started, and the process that it is.

use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use openvrx_apps::Launched;

/// How long an application is watched after it was started.
const WATCHED: Duration = Duration::from_secs(60);
/// How long Steam may take to start a game that it was asked for: it may have
/// to start itself first, or the game may need an update.
const STEAM: Duration = Duration::from_secs(5 * 60);

/// Started by OpenVRX, or by Steam because OpenVRX asked it to.  Which process
/// a game of the second kind is shows only later; on Windows there are none.
pub(super) struct Started {
    launched: Launched,
    of_steam: Shown,
}

impl Started {
    pub fn new(launched: Launched) -> Self {
        Self { launched, of_steam: Shown::default() }
    }

    /// Steam was asked to start it.  Only Steam can end it before it uses VR.
    pub fn by_steam(&self) -> bool {
        self.launched.pid == 0
    }

    /// Its process, once that is known.
    pub fn process(&self) -> Option<u32> {
        if self.by_steam() { self.of_steam.process() } else { Some(self.launched.pid) }
    }

    /// Whether it is known to have ended.
    pub fn has_ended(&self) -> bool {
        self.launched.exit_code().is_some() || self.of_steam.gone.load(Ordering::Acquire)
    }

    /// Look for the process that Steam runs it in.  Returns that when it has
    /// just come up.
    pub fn look(&self) -> Option<u32> {
        if self.by_steam() && !self.has_ended() { self.of_steam.note(steam_game(&self.launched)) } else { None }
    }

    /// How long to watch for what becomes of it, from its start or from when
    /// its process came up.
    pub fn watched(&self) -> Duration {
        if self.process().is_some() { WATCHED } else { STEAM }
    }
}

impl Deref for Started {
    type Target = Launched;
    fn deref(&self) -> &Launched {
        &self.launched
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn steam_game(launched: &Launched) -> Option<u32> {
    launched.steam_game()
}

/// OpenVRX starts Steam's games itself.
#[cfg(windows)]
fn steam_game(_launched: &Launched) -> Option<u32> {
    None
}

/// The process of a game that somebody else starts.
#[derive(Default)]
struct Shown {
    /// Zero until it is there.
    process: AtomicU32,
    gone: AtomicBool,
}

impl Shown {
    fn process(&self) -> Option<u32> {
        Some(self.process.load(Ordering::Acquire)).filter(|process| *process != 0)
    }

    /// Note which process there is now, and return it when it is new.
    fn note(&self, there: Option<u32>) -> Option<u32> {
        match (self.process(), there) {
            (None, Some(process)) => {
                self.process.store(process, Ordering::Release);
                Some(process)
            }
            (Some(_), None) => {
                self.gone.store(true, Ordering::Release);
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_of_steam_comes_up_once_and_ends_once() {
        let shown = Shown::default();
        let state = || (shown.process(), shown.gone.load(Ordering::Acquire));
        assert_eq!((shown.note(None), state()), (None, (None, false)), "not there yet, which isn't its end");
        assert_eq!((shown.note(Some(7)), state()), (Some(7), (Some(7), false)));
        assert_eq!((shown.note(Some(7)), state()), (None, (Some(7), false)));
        assert_eq!((shown.note(None), state()), (None, (Some(7), true)));
    }
}
