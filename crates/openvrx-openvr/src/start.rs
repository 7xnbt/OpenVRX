//! Starting the runtime for a program, as SteamVR's library starts SteamVR.
//!
//! Valve's `vrclient_x64.dll` starts `vrserver.exe` when a program calls
//! `VR_Init` and SteamVR isn't running (SteamVR's logs say "Starting vrserver
//! process" in the log of the program).  This library does the same with the
//! command the runtime noted the last time it ran
//! ([`openvrx_ipc::launch::RuntimeProgram`]); `openvrx-client` does the
//! starting.  Programs that only look on (`VRApplication_Background`) never
//! start it, which is what SteamVR's library does too ("Not starting vrserver
//! for VRApplication_Background application").
//!
//! The user can turn this off (`compat.start_runtime_for_programs`); the
//! runtime and the app leave a file then, which is all this looks at.

use openvrx_client::ClientError;
use openvrx_ipc::launch::RuntimeProgram;

use crate::program::{ApplicationType, InitError};

/// Whether a program of this type starts the runtime when it isn't running.
pub(crate) fn may_start(application_type: ApplicationType) -> bool {
    application_type != ApplicationType::Background && RuntimeProgram::programs_may_start()
}

/// The answer for a program that couldn't reach the runtime, with the reason
/// in its log.
pub(crate) fn refusal(application_type: ApplicationType, error: &ClientError) -> InitError {
    let code = InitError::from(error);
    if matches!(error, ClientError::NotRunning) && application_type != ApplicationType::Background {
        tracing::error!(
            path = %RuntimeProgram::refusal_path().display(),
            "OpenVRX isn't running, and its setting \"start the runtime for programs\" is off"
        );
        return InitError::CONNECT_FAILED;
    }
    code
}
