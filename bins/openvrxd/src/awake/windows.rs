//! Windows is asked by the thread that wants it.

use std::marker::PhantomData;

use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};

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
