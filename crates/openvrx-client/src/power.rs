//! Keeps Windows from holding a game back while it uses VR.
//!
//! The headset shows the game, but on the desktop its window is often behind
//! others or minimised.  Windows takes such a program for one that nobody
//! looks at: a minimised one gets a coarse timer, so that a pause of 1 ms
//! takes 15 ms, and it may run at a lower speed.  A program can say that it
//! doesn't want either (`SetProcessInformation(ProcessPowerThrottling)`), and
//! OpenVRX says so for it from its first session that draws the world.
//!
//! That stays so until the program ends, also when it leaves VR.  Some games open
//! VR, leave it, load for many seconds and come back: a program that is held back
//! in between loads longer, and nobody can know whether it comes back.  When a
//! process ends, Windows forgets all of it.
//!
//! Whatever the program, or the user in the Task Manager, has decided about
//! this stays as it is, and what the program decides later counts.  So there is
//! nothing to put back.

use std::sync::Once;

use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessInformation, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
};

/// What Windows must not do on its own.
const HELD_BACK: u32 = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;

/// From now on this process isn't held back.  Only the first call does anything:
/// afterwards it is up to the program.
pub fn keep_full_speed() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if take() != 0 {
            tracing::debug!("Windows doesn't hold the program back any more, until it ends");
        }
    });
}

/// Take the choices from Windows that nobody has made, and return them.
fn take() -> u32 {
    let Some(state) = read() else { return 0 };
    let free = HELD_BACK & !state.ControlMask;
    // An older Windows may not know the choice about the timer, and then it
    // refuses both.
    for taken in [free, free & PROCESS_POWER_THROTTLING_EXECUTION_SPEED] {
        if taken == 0 {
            tracing::debug!(control = state.ControlMask, state = state.StateMask, "whether the program is held back is decided already");
            return 0;
        }
        if write(&PROCESS_POWER_THROTTLING_STATE { ControlMask: state.ControlMask | taken, StateMask: state.StateMask & !taken, ..state }) {
            return taken;
        }
    }
    tracing::debug!(error = %std::io::Error::last_os_error(), "Windows may hold the program back when its window isn't in front");
    0
}

const SIZE: u32 = size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;

fn read() -> Option<PROCESS_POWER_THROTTLING_STATE> {
    let mut state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: 0, StateMask: 0 };
    // SAFETY: this process, and a structure of the size that is passed.
    let read = unsafe { GetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&mut state as *mut PROCESS_POWER_THROTTLING_STATE).cast(), SIZE) };
    (read != 0).then_some(state)
}

fn write(state: &PROCESS_POWER_THROTTLING_STATE) -> bool {
    // SAFETY: as above.
    unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (state as *const PROCESS_POWER_THROTTLING_STATE).cast(), SIZE) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> (u32, u32) {
        let state = read().expect("Windows tells it");
        (state.ControlMask & HELD_BACK, state.StateMask & HELD_BACK)
    }

    fn set(before: PROCESS_POWER_THROTTLING_STATE, control: u32, state: u32) {
        assert!(write(&PROCESS_POWER_THROTTLING_STATE { ControlMask: control, StateMask: state, ..before }));
    }

    /// One test, because it is about the whole process.
    #[test]
    fn a_program_is_not_held_back_and_keeps_its_own_choices() {
        let before = read().expect("Windows tells it");
        // Made slow on purpose: only the timer is left to ask for.
        let slow = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
        set(before, slow, slow);
        assert_eq!(take(), HELD_BACK & !slow);
        assert_eq!(choices(), (HELD_BACK, slow));

        set(before, 0, 0);
        keep_full_speed();
        assert_eq!(choices(), (HELD_BACK, 0));
        // The program changes its mind, and what it said last counts.
        for (control, state) in [(HELD_BACK, HELD_BACK), (0, 0)] {
            set(before, control, state);
            keep_full_speed();
            assert_eq!(choices(), (control, state));
        }
        assert!(write(&before));
    }
}
