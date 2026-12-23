//! What the VR View remembers from one start to the next.

use serde::{Deserialize, Serialize};

/// Whose picture the VR View shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EyeMode {
    /// What the left eye sees.
    Left,
    /// What the right eye sees.
    Right,
    /// Both of them, next to each other.
    #[default]
    Both,
    /// The room and its devices, from a camera of its own.
    Spectator,
}

/// The VR View as it was last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VrViewPrefs {
    /// What was chosen in it.
    pub eyes: EyeMode,
    /// Its window was open when OpenVRX closed, so it opens again with it.
    pub open: bool,
}
