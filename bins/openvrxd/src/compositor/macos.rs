//! Nothing draws on macOS.

use openvrx_sessions::SessionManager;

/// Nothing draws, so no graphics card does.
pub fn draws_on_a_card(_sessions: &SessionManager) -> bool {
    false
}

/// Always an error, which the user is told.
pub fn start(_sessions: &SessionManager) -> Result<Option<String>, String> {
    Err("This is a preview: OpenVRX can't show a picture in a headset or the VR View on macOS, which has neither headset drivers nor VR \
         games. Only simulated devices work here."
        .into())
}
