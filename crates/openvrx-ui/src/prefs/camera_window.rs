//! What the window with the headset's camera remembers from one start to the
//! next.  Not whether it was open: the camera never goes on by itself.

use openvrx_config::CameraEyes;
use serde::{Deserialize, Serialize};

/// The window with the headset's camera as it was last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraWindowPrefs {
    /// Which cameras it shows, for headsets with two.
    pub eyes: CameraEyes,
}
