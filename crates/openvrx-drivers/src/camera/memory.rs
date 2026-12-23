//! What was learned about cameras, kept until the next time.
//!
//! It holds for a kind of headset, so it is kept by driver and model, in a
//! section of OpenVRX's own in the settings for drivers.  Serial numbers are
//! left out.

use std::sync::Arc;

use super::timing::{Keep, Learned};
use crate::settings::Settings;

const SECTION: &str = "openvrx_camera";
/// Nothing longer is believed, in milliseconds.
const LONGEST: f64 = 110.0;

/// The settings with the delay and the readout of a kind of headset.
fn keys(headset: &str) -> [String; 2] {
    ["delay_ms", "readout_ms"].map(|what| format!("{headset} {what}"))
}

/// What was learned about the camera of this kind of headset, if anything.
pub(crate) fn recall(settings: &Settings, headset: &str) -> Option<Learned> {
    let [delay, readout] = keys(headset).map(|key| settings.float(SECTION, &key).map(f64::from));
    let learned = Learned { delay: delay?, readout: readout.unwrap_or(0.0) };
    ((1.0..LONGEST).contains(&learned.delay) && learned.readout.abs() < LONGEST).then_some(learned)
}

/// Keeps what is learned about it.
pub(crate) fn keeper(settings: Arc<Settings>, headset: String) -> Keep {
    Box::new(move |learned| {
        let [delay, readout] = keys(&headset);
        for (key, value) in [(delay, learned.delay), (readout, learned.readout)] {
            if let Err(error) = settings.set(SECTION, &key, &(value as f32).into()) {
                tracing::warn!(%error, key, "what the camera's pictures told can't be kept for the next time");
                return;
            }
        }
        tracing::info!(headset, delay_ms = learned.delay, readout_ms = learned.readout, "what the camera's pictures told is kept for the next time");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::DriverPlaces;

    #[test]
    fn what_was_learned_about_a_kind_of_headset_comes_back() {
        // Nothing is written until somebody saves it.
        let file = std::env::temp_dir().join("openvrx-there-is-no-such-file.vrsettings");
        let settings = Arc::new(Settings::load(&DriverPlaces::default(), &[], &file));
        assert_eq!(recall(&settings, "mine Headset One"), None);
        let keep = keeper(Arc::clone(&settings), "mine Headset One".into());
        keep(Learned { delay: 47.5, readout: 0.0 });
        assert_eq!(recall(&settings, "mine Headset One"), Some(Learned { delay: 47.5, readout: 0.0 }));
        keep(Learned { delay: 48.5, readout: -12.0 });
        assert_eq!(recall(&settings, "mine Headset One"), Some(Learned { delay: 48.5, readout: -12.0 }));
        assert_eq!(recall(&settings, "mine Headset Two"), None, "another kind has another camera");
        keep(Learned { delay: 0.0, readout: 0.0 });
        assert_eq!(recall(&settings, "mine Headset One"), None, "nobody believes that");
    }
}
