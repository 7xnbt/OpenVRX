//! Keeps the PC and its monitor on while the headset is used.
//!
//! In VR nobody touches the mouse or keyboard, so Windows would think that
//! nobody is there and put the PC to sleep in the middle of a game.

use std::marker::PhantomData;
use std::time::Duration;

use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};

/// A headset that has been still for this long isn't used any more.  From
/// then on Windows' own times count.
const UNUSED_AFTER: Duration = Duration::from_secs(5 * 60);

/// Whether the PC has to stay on.  `headset_still`: for how long the headset
/// hasn't moved, if one is connected.  A running game alone doesn't count, or
/// one that was forgotten would keep the PC on all night.
pub fn wanted(real: bool, headset_still: Option<Duration>, paused: bool) -> bool {
    real && !paused && headset_still.is_some_and(|still| still < UNUSED_AFTER)
}

/// What Windows was asked for.  That belongs to the thread, so this can't
/// leave it.  Windows forgets it when the thread or the process ends.
#[derive(Default)]
pub struct Awake {
    on: bool,
    /// A refusal is only worth one line in the log.
    refused: bool,
    _thread: PhantomData<*const ()>,
}

impl Awake {
    /// Ask Windows to stay awake, or let it sleep again.
    pub fn set(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        let state = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
        // SAFETY: a plain call with constants.
        if unsafe { SetThreadExecutionState(state) } == 0 {
            if !std::mem::replace(&mut self.refused, true) {
                tracing::warn!(on, "Windows can't be told whether the PC has to stay awake");
            }
            return;
        }
        self.on = on;
        tracing::info!("{}", if on { "the headset is used: the PC stays awake" } else { "the headset isn't used: the PC may sleep" });
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_headset_that_is_used_keeps_the_pc_awake() {
        let still = |seconds| Some(Duration::from_secs(seconds));
        assert!(wanted(true, still(0), false));
        assert!(wanted(true, still(4 * 60 + 59), false));
        assert!(!wanted(true, still(5 * 60), false), "it lies on the table");
        assert!(!wanted(true, None, false), "there is none");
        assert!(!wanted(false, still(0), false), "it is made up");
        assert!(!wanted(true, still(0), true), "VR pauses while Windows is locked");
    }

    #[test]
    fn windows_is_asked_and_released_again() {
        // The call returns what this thread had asked for before.
        // SAFETY: a plain call with a constant.
        let asked = || unsafe { SetThreadExecutionState(ES_CONTINUOUS) } & (ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        let mut awake = Awake::default();
        awake.set(true);
        assert_eq!(asked(), ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        awake.set(false);
        awake.set(true);
        awake.set(false);
        assert_eq!(asked(), 0);
        awake.set(true);
        drop(awake);
        assert_eq!(asked(), 0);
    }
}
