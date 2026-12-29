//! Windows doesn't hold a program back once that has drawn the world, also not
//! after it has left VR: many come back, and load meanwhile.  The test is alone in
//! its process, because it is about the whole process.

#![cfg(windows)]

use std::sync::Arc;

use openvrx_client::identity::AppIdentity;
use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::session::Session;
use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_sessions::testing::TestRuntime;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessInformation, ProcessPowerThrottling, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_STATE,
};

/// What Windows was told about this process: what it may not decide itself,
/// and what of that is turned on.
fn choices() -> (u32, u32) {
    let mut state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: 0, StateMask: 0 };
    let size = std::mem::size_of_val(&state) as u32;
    // SAFETY: this process, and a structure of the size that is passed.
    assert_ne!(unsafe { GetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw mut state).cast(), size) }, 0);
    (state.ControlMask, state.StateMask)
}

#[test]
fn windows_does_not_hold_back_a_program_from_its_first_world_on() {
    let _test = TestRuntime::start();
    let link = RuntimeLink::connect(&ConnectOptions::application(AppIdentity::current(), false)).expect("a connection");
    let open = |kind| -> Arc<Session> { link.open_session(AppApi::OpenVr, kind, None).expect("a session") };
    let before = choices();
    assert_eq!(before, (0, 0));
    let overlay = open(AppKind::Overlay);
    assert_eq!(choices(), before, "only the world counts");
    drop(overlay);
    for _ in 0..2 {
        let game = open(AppKind::Scene);
        // The speed (1) and the timer (4).
        assert_eq!(choices(), (5, 0));
        drop(game);
        assert_eq!(choices(), (5, 0), "it has left VR and may come back");
    }
}
