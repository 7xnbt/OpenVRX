//! Hardware profiles for the simulator.
//!
//! A profile makes the simulated devices present themselves like a real
//! product: model names, panel modes, and the SteamVR render model and icon
//! set (`DeviceAppearance`) that front-ends load from the user's SteamVR
//! install.  Motion, input and tracking stay simulated, and every device
//! name says so.
//!
//! Profiles were checked against the assets of a real SteamVR install with
//! the Vive/Index (built-in), Oasis (WMR), PlayStation VR2, PICO Connect and
//! Steam Link drivers.  The Pimax and Varjo drivers were not available, so
//! those profiles name the artwork their drivers are expected to provide
//! and front-ends fall back to generic artwork when it is missing.

use openvrx_core::device::{DeviceAppearance, DisplayMode};
use openvrx_lighthouse::solver::Generation;

impl serde::Serialize for HardwareProfile {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

impl<'de> serde::Deserialize<'de> for HardwareProfile {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let key = String::deserialize(deserializer)?;
        HardwareProfile::from_key(&key).ok_or_else(|| serde::de::Error::custom(format!("unknown hardware profile `{key}`")))
    }
}

/// Which product the simulator imitates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HardwareProfile {
    /// OpenVRX's own generic devices.
    #[default]
    Generic,
    /// HTC Vive (first-generation base stations).
    Vive,
    /// Valve Index with Index controllers.
    Index,
    /// Windows Mixed Reality through the Oasis driver.
    WindowsMixedReality,
    /// PlayStation VR2 with Sense controllers.
    PlayStationVr2,
    /// Meta Quest 2 streamed through Steam Link.
    Quest,
    /// PICO 4 through PICO Connect.
    Pico,
    /// Pimax Crystal with Index controllers.
    Pimax,
    /// Varjo Aero with Index controllers.
    Varjo,
}

/// What a profile looks like.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileSpec {
    /// Product name for menus.
    pub label: &'static str,
    /// Headset model name.
    pub hmd_model: &'static str,
    /// Controller model names (left, right).
    pub controller_models: [&'static str; 2],
    /// Headset artwork.
    pub hmd: DeviceAppearance,
    /// Controller artwork (left, right).
    pub controllers: [DeviceAppearance; 2],
    /// Base station generation for lighthouse-tracked products (`None` for
    /// inside-out tracking, which has no base stations).
    pub lighthouse: Option<Generation>,
    /// Per-eye panel resolution.
    pub panel: (u32, u32),
    /// Refresh rates in Hz.
    pub refresh_hz: &'static [u32],
    /// Whether the profile's artwork was verified against an installed
    /// driver (see the module docs).
    pub assets_verified: bool,
}

fn look(model: Option<&str>, driver: Option<&str>, key: Option<&str>) -> DeviceAppearance {
    DeviceAppearance::new(model, driver, key)
}

impl HardwareProfile {
    /// Every profile.
    pub const ALL: [HardwareProfile; 9] = [
        HardwareProfile::Generic,
        HardwareProfile::Vive,
        HardwareProfile::Index,
        HardwareProfile::WindowsMixedReality,
        HardwareProfile::PlayStationVr2,
        HardwareProfile::Quest,
        HardwareProfile::Pico,
        HardwareProfile::Pimax,
        HardwareProfile::Varjo,
    ];

    /// Stable key (`--sim-profile` value).
    pub fn key(self) -> &'static str {
        match self {
            HardwareProfile::Generic => "generic",
            HardwareProfile::Vive => "vive",
            HardwareProfile::Index => "index",
            HardwareProfile::WindowsMixedReality => "wmr",
            HardwareProfile::PlayStationVr2 => "psvr2",
            HardwareProfile::Quest => "quest",
            HardwareProfile::Pico => "pico",
            HardwareProfile::Pimax => "pimax",
            HardwareProfile::Varjo => "varjo",
        }
    }

    /// Parse a key.
    pub fn from_key(key: &str) -> Option<HardwareProfile> {
        HardwareProfile::ALL.into_iter().find(|p| p.key().eq_ignore_ascii_case(key.trim()))
    }

    /// The profile's description.
    pub fn spec(self) -> ProfileSpec {
        match self {
            HardwareProfile::Generic => ProfileSpec {
                label: "OpenVRX generic",
                hmd_model: "Simulated HMD",
                controller_models: ["Simulated Controller (left)", "Simulated Controller (right)"],
                hmd: look(Some("openvrx_headset"), None, None),
                controllers: [look(Some("openvrx_controller_left"), None, None), look(Some("openvrx_controller_right"), None, None)],
                lighthouse: Some(Generation::Lighthouse2),
                panel: (1440, 1600),
                refresh_hz: &[80, 90, 120, 144],
                assets_verified: true,
            },
            HardwareProfile::Vive => ProfileSpec {
                label: "HTC Vive",
                hmd_model: "Vive (simulated)",
                controller_models: ["Vive Controller (simulated)", "Vive Controller (simulated)"],
                hmd: look(Some("generic_hmd"), Some("htc"), Some("HMD")),
                controllers: [
                    look(Some("vr_controller_vive_1_5"), Some("htc"), Some("Controller")),
                    look(Some("vr_controller_vive_1_5"), Some("htc"), Some("Controller")),
                ],
                lighthouse: Some(Generation::Lighthouse1),
                panel: (1080, 1200),
                refresh_hz: &[90],
                assets_verified: true,
            },
            HardwareProfile::Index => ProfileSpec {
                label: "Valve Index",
                hmd_model: "Index (simulated)",
                controller_models: ["Index Controller Left (simulated)", "Index Controller Right (simulated)"],
                hmd: look(Some("generic_hmd"), Some("indexhmd"), Some("HMD")),
                controllers: [
                    look(Some("{indexcontroller}valve_controller_knu_1_0_left"), Some("indexcontroller"), Some("LeftController")),
                    look(Some("{indexcontroller}valve_controller_knu_1_0_right"), Some("indexcontroller"), Some("RightController")),
                ],
                lighthouse: Some(Generation::Lighthouse2),
                panel: (1440, 1600),
                refresh_hz: &[80, 90, 120, 144],
                assets_verified: true,
            },
            HardwareProfile::WindowsMixedReality => ProfileSpec {
                label: "Windows Mixed Reality (Oasis)",
                hmd_model: "Mixed Reality headset (simulated)",
                controller_models: ["Motion Controller Left (simulated)", "Motion Controller Right (simulated)"],
                hmd: look(Some("generic_hmd"), Some("oasis"), Some("HMD")),
                controllers: [
                    look(Some("{oasis}controller_1627_1118_1"), Some("oasis"), Some("LeftController")),
                    look(Some("{oasis}controller_1627_1118_2"), Some("oasis"), Some("RightController")),
                ],
                lighthouse: None,
                panel: (1440, 1440),
                refresh_hz: &[60, 90],
                assets_verified: true,
            },
            HardwareProfile::PlayStationVr2 => ProfileSpec {
                label: "PlayStation VR2",
                hmd_model: "PlayStation VR2 (simulated)",
                controller_models: ["Sense Controller (L) (simulated)", "Sense Controller (R) (simulated)"],
                hmd: look(Some("generic_hmd"), Some("playstation_vr2"), None),
                controllers: [
                    look(Some("{playstation_vr2}playstation_vr2_sense_left"), Some("playstation_vr2"), None),
                    look(Some("{playstation_vr2}playstation_vr2_sense_right"), Some("playstation_vr2"), None),
                ],
                lighthouse: None,
                panel: (2000, 2040),
                refresh_hz: &[90, 120],
                assets_verified: true,
            },
            HardwareProfile::Quest => ProfileSpec {
                label: "Meta Quest 2 (Steam Link)",
                hmd_model: "Quest 2 (simulated)",
                controller_models: ["Quest 2 Controller Left (simulated)", "Quest 2 Controller Right (simulated)"],
                hmd: look(Some("generic_hmd"), Some("vrlink"), Some("oculus_quest2_hmd")),
                controllers: [
                    look(Some("oculus_quest2_controller_left"), Some("vrlink"), Some("oculus_quest2_controller_left")),
                    look(Some("oculus_quest2_controller_right"), Some("vrlink"), Some("oculus_quest2_controller_right")),
                ],
                lighthouse: None,
                panel: (1832, 1920),
                refresh_hz: &[72, 80, 90, 120],
                assets_verified: true,
            },
            HardwareProfile::Pico => ProfileSpec {
                label: "PICO 4 (PICO Connect)",
                hmd_model: "PICO 4 (simulated)",
                controller_models: ["PICO 4 Controller Left (simulated)", "PICO 4 Controller Right (simulated)"],
                hmd: look(Some("generic_hmd"), Some("pico"), None),
                controllers: [
                    look(Some("{vrlink}pico_4_controller_left"), Some("pico"), None),
                    look(Some("{vrlink}pico_4_controller_right"), Some("pico"), None),
                ],
                lighthouse: None,
                panel: (2160, 2160),
                refresh_hz: &[72, 90],
                assets_verified: true,
            },
            HardwareProfile::Pimax => ProfileSpec {
                label: "Pimax Crystal",
                hmd_model: "Pimax Crystal (simulated)",
                controller_models: ["Index Controller Left (simulated)", "Index Controller Right (simulated)"],
                hmd: look(Some("generic_hmd"), Some("aapvr"), Some("HMD")),
                controllers: [
                    look(Some("{indexcontroller}valve_controller_knu_1_0_left"), Some("indexcontroller"), Some("LeftController")),
                    look(Some("{indexcontroller}valve_controller_knu_1_0_right"), Some("indexcontroller"), Some("RightController")),
                ],
                lighthouse: Some(Generation::Lighthouse2),
                panel: (2880, 2880),
                refresh_hz: &[72, 90, 120],
                assets_verified: false,
            },
            HardwareProfile::Varjo => ProfileSpec {
                label: "Varjo Aero",
                hmd_model: "Varjo Aero (simulated)",
                controller_models: ["Index Controller Left (simulated)", "Index Controller Right (simulated)"],
                hmd: look(Some("generic_hmd"), Some("varjo"), Some("HMD")),
                controllers: [
                    look(Some("{indexcontroller}valve_controller_knu_1_0_left"), Some("indexcontroller"), Some("LeftController")),
                    look(Some("{indexcontroller}valve_controller_knu_1_0_right"), Some("indexcontroller"), Some("RightController")),
                ],
                lighthouse: Some(Generation::Lighthouse2),
                panel: (2880, 2720),
                refresh_hz: &[90],
                assets_verified: false,
            },
        }
    }

    /// The headset's display modes.
    pub fn display_modes(self) -> Vec<DisplayMode> {
        let spec = self.spec();
        spec.refresh_hz.iter().map(|hz| DisplayMode::new(spec.panel.0, spec.panel.1, *hz)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_specs_are_complete() {
        for p in HardwareProfile::ALL {
            assert_eq!(HardwareProfile::from_key(p.key()), Some(p));
            let spec = p.spec();
            assert!(spec.hmd.render_model.is_some());
            assert!(spec.controllers.iter().all(|c| c.render_model.is_some()));
            assert!(!p.display_modes().is_empty());
            assert!(spec.hmd_model.contains("simulated") || p == HardwareProfile::Generic, "{p:?}");
        }
        assert_eq!(HardwareProfile::from_key("PSVR2"), Some(HardwareProfile::PlayStationVr2));
        assert_eq!(HardwareProfile::from_key("nope"), None);
    }
}
