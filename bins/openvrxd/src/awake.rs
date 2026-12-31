//! Keeps the PC and its monitor on while the headset is used.
//!
//! In VR nobody touches the mouse or keyboard, so the system would think
//! that nobody is there and put the PC to sleep in the middle of a game.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::time::Duration;

#[cfg(target_os = "linux")]
pub use linux::Awake;
#[cfg(target_os = "macos")]
pub use macos::Awake;
#[cfg(windows)]
pub use windows::Awake;

/// A headset that has been still for this long isn't used any more.  From
/// then on the system's own times count.
const UNUSED_AFTER: Duration = Duration::from_secs(5 * 60);

/// Whether the PC has to stay on.  `headset_still`: for how long the headset
/// hasn't moved, if one is connected.  A running game alone doesn't count, or
/// one that was forgotten would keep the PC on all night.
pub fn wanted(real: bool, headset_still: Option<Duration>, paused: bool) -> bool {
    real && !paused && headset_still.is_some_and(|still| still < UNUSED_AFTER)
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
}
