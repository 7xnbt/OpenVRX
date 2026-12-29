//! What was learned about cameras, kept until the next time.
//!
//! It holds for a kind of headset, so it is kept by driver and model, in a
//! section of OpenVRX's own in the settings for drivers.  Serial numbers are
//! left out.
//!
//! The names of the values end with a number that goes up when what was kept
//! before can't be used on: the first ones were learned with lenses whose
//! correction was ignored, and from too few pictures.

use std::sync::Arc;

use super::timing::{Keep, Learned};
use crate::settings::Settings;

const SECTION: &str = "openvrx_camera";
/// Nothing longer is believed, in milliseconds.
const LONGEST: f64 = 110.0;

/// By how much a delay from the last time may be off now, in milliseconds:
/// another USB port or rate changes it a little.
const REMEMBERED_OFF: f64 = 2.0;

/// The settings with the delay and the readout of a kind of headset.
fn keys(headset: &str) -> [String; 2] {
    ["delay_ms 2", "readout_ms 2"].map(|what| format!("{headset} {what}"))
}

/// What was learned about the camera of this kind of headset, if anything.
pub(crate) fn recall(settings: &Settings, headset: &str) -> Option<Learned> {
    let [delay, readout] = keys(headset).map(|key| settings.float(SECTION, &key).map(f64::from));
    let learned = Learned { delay: delay?, readout: readout.unwrap_or(0.0), off: REMEMBERED_OFF };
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
        let learned = |delay, readout| Learned { delay, readout, off: REMEMBERED_OFF };
        assert_eq!(recall(&settings, "mine Headset One"), None);
        let keep = keeper(Arc::clone(&settings), "mine Headset One".into());
        keep(learned(47.5, 0.0));
        assert_eq!(recall(&settings, "mine Headset One"), Some(learned(47.5, 0.0)));
        keep(learned(48.5, -12.0));
        assert_eq!(recall(&settings, "mine Headset One"), Some(learned(48.5, -12.0)));
        assert_eq!(recall(&settings, "mine Headset Two"), None, "another kind has another camera");
        keep(learned(0.0, 0.0));
        assert_eq!(recall(&settings, "mine Headset One"), None, "nobody believes that");
    }

    #[test]
    fn what_was_learned_with_a_wrong_lens_is_not_used_on() {
        let file = std::env::temp_dir().join("openvrx-there-is-no-such-file.vrsettings");
        let settings = Settings::load(&DriverPlaces::default(), &[], &file);
        settings.set(SECTION, "mine Headset One delay_ms", &13.6f32.into()).unwrap();
        assert_eq!(recall(&settings, "mine Headset One"), None);
    }
}
