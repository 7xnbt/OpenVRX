//! Nothing draws on Linux yet.

use openvrx_sessions::SessionManager;

/// Nothing draws, so no graphics card does.
pub fn draws_on_a_card(_sessions: &SessionManager) -> bool {
    false
}

/// Always an error, which the user is told.
pub fn start(_sessions: &SessionManager) -> Result<Option<String>, String> {
    Err("OpenVRX can't show a picture in the headset on Linux yet. Everything else runs without it.".into())
}
