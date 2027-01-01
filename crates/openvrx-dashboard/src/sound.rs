//! The loudness of the headset's speakers and microphone.

use openvrx_core::properties::PropertyStore;

use crate::state::{Direction, Sound, SoundChange};

#[cfg_attr(windows, path = "sound/windows.rs")]
#[cfg_attr(target_os = "linux", path = "sound/linux.rs")]
mod system;

pub use system::*;

/// OpenVR's properties with the names of the headset's sound devices.
const HEADSET_OUTPUT: u32 = 2300;
const HEADSET_INPUT: u32 = 2301;

/// Which sound devices are the headset's, as the system calls them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The speakers.
    pub output: Option<String>,
    /// The microphone.
    pub input: Option<String>,
}

impl Wanted {
    /// What the headset's driver says about it.
    pub fn of(headset: &PropertyStore) -> Self {
        let name = |id| headset.string(id).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        Self { output: name(HEADSET_OUTPUT), input: name(HEADSET_INPUT) }
    }

    fn name(&self, direction: Direction) -> Option<&str> {
        match direction {
            Direction::Output => self.output.as_deref(),
            Direction::Input => self.input.as_deref(),
        }
    }
}

/// Reads and changes the loudness.
pub trait SoundControl {
    /// How loud it is.
    fn read(&mut self, wanted: &Wanted) -> Sound;
    /// Change it.  Fails with a reason for the user.
    fn change(&mut self, wanted: &Wanted, change: SoundChange) -> Result<(), String>;
}
