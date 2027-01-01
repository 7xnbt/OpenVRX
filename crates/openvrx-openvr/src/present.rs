//! Whether a headset is there before OpenVRX runs: what `VR_IsHmdPresent`
//! answers then.  Programs ask it to choose between VR and the flat screen,
//! so it has to be right without a runtime, as SteamVR's answer is.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use openvrx_assets::SteamVrInstall;
use openvrx_hardware::KnownDriver;

/// How long an answer counts: programs may ask every frame of a menu.
const FRESH: Duration = Duration::from_secs(2);

/// Whether a headset is plugged in that a driver on this PC is for.
pub fn headset_is_present() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((when, answer)) = *last {
        if when.elapsed() < FRESH {
            return answer;
        }
    }
    let answer = match openvrx_hardware::headset_is_present(installed_drivers()) {
        Ok(answer) => answer,
        Err(error) => {
            tracing::warn!(%error, "the system doesn't list its devices, so no headset is reported");
            false
        }
    };
    tracing::info!(answer, "is a headset there before OpenVRX runs");
    *last = Some((Instant::now(), answer));
    answer
}

/// The drivers SteamVR knows, with the devices their manifests say they're
/// for.
fn installed_drivers() -> Vec<KnownDriver> {
    SteamVrInstall::discover(None).drivers.iter().filter_map(|driver| known(&driver.name, &driver.root)).collect()
}

fn known(name: &str, root: &Path) -> Option<KnownDriver> {
    let file = root.join("driver.vrdrivermanifest");
    let text = std::fs::read_to_string(&file).ok()?;
    let manifest: serde_json::Value = match serde_json::from_str(&text) {
        Ok(manifest) => manifest,
        Err(error) => {
            tracing::warn!(file = %file.display(), %error, "a driver's manifest can't be read");
            return None;
        }
    };
    let list = |key: &str| -> Vec<String> {
        manifest.get(key).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
    };
    Some(KnownDriver { name: name.to_owned(), path: root.to_owned(), hmd_presence: list("hmd_presence"), other_presence: list("other_presence") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_says_which_headsets_its_driver_is_for() {
        let dir = std::env::temp_dir().join(format!("openvrx-present-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("driver.vrdrivermanifest"), r#"{"name": "x", "hmd_presence": ["28DE.2000", "*.*"]}"#).unwrap();
        let driver = known("x", &dir).unwrap();
        assert_eq!(driver.hmd_presence, ["28DE.2000", "*.*"]);
        assert!(driver.other_presence.is_empty());
        std::fs::write(dir.join("driver.vrdrivermanifest"), "not json").unwrap();
        assert!(known("x", &dir).is_none());
        assert!(known("x", &dir.join("nothing")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
