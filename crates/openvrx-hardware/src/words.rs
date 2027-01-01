//! What OpenVRX tells the user about hardware. All of it is here and, where the
//! systems differ, in [`system`].

use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind};

use crate::products;

#[cfg_attr(windows, path = "words/windows.rs")]
#[cfg_attr(not(windows), path = "words/linux.rs")]
mod system;

pub(crate) use system::{blocked, get, repair, SYSTEM};
use system::{headset, incomplete};

/// What to tell the user about a piece of hardware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    /// Nothing is missing, as far as the plugs show. Whether the driver then
    /// works is for the driver to say.
    pub ready: bool,
    /// How things stand, in a sentence or two.
    pub text: String,
    /// What the user can do or should know. Always there when the user can
    /// change that it isn't ready.
    pub advice: Option<String>,
}

/// Explain a piece of hardware to the user.
pub fn explain(item: &HardwareItem) -> Explanation {
    let name = &item.name;
    let product = products::by_key(&item.key);
    if let Some(part) = product.and_then(|product| product.needs).filter(|part| !item.usb.contains(part)) {
        return incomplete(name, part);
    }
    let driver = match &item.driver {
        DriverMatch::Installed { name, .. } => name,
        DriverMatch::Missing { get, .. } => return wrong(format!("The {name} is connected, but the driver it needs is missing."), get),
        DriverMatch::Unknown => {
            let advice = "If its maker offers software for SteamVR, install that. OpenVRX uses the same drivers.";
            return wrong(format!("The {name} is connected, but OpenVRX knows no driver for it."), advice);
        }
    };
    if let Some(blocked) = &item.blocked {
        return wrong(format!("The {name} is connected, but it can't be used."), blocked);
    }
    if item.kind == HardwareKind::Headset {
        return headset(name, driver, product, &item.panel);
    }
    let text = match item.kind {
        HardwareKind::Receiver => format!("The {name} is connected. Controllers and trackers can use it."),
        _ => format!("The {name} is connected and its driver is installed."),
    };
    Explanation { ready: true, text, advice: None }
}

fn wrong(text: String, advice: &str) -> Explanation {
    Explanation { ready: false, text, advice: Some(advice.to_owned()) }
}

#[cfg(test)]
pub(crate) mod tests {
    use openvrx_core::hardware::{PanelState, UsbId};

    use super::*;

    pub fn item(slug: &str) -> HardwareItem {
        let product = products::by_key(slug).unwrap();
        HardwareItem {
            key: format!("{slug}/0"),
            name: product.name.into(),
            vendor: product.vendor.into(),
            kind: product.kind,
            serial: None,
            usb: product.needs.into_iter().collect(),
            panel: PanelState::NotNeeded,
            display: None,
            driver: DriverMatch::Installed { name: product.driver.unwrap().into(), path: String::new() },
            blocked: None,
        }
    }

    pub fn nvidia() -> PanelState {
        PanelState::DirectMode { vendor: "NVIDIA".into() }
    }

    #[test]
    fn a_missing_driver_comes_before_a_missing_display() {
        let driver = DriverMatch::Missing { name: "oasis".into(), get: get("oasis").into() };
        let told = explain(&HardwareItem { panel: PanelState::Missing, driver, ..item("wmr") });
        assert_eq!(told.advice.as_deref(), Some(get("oasis")));
    }

    #[test]
    fn a_mixed_reality_headset_without_cameras_needs_another_port() {
        let told = explain(&HardwareItem { usb: vec![UsbId { vid: 0x413c, pid: 0xb0d5 }], ..item("wmr") });
        assert!(!told.ready && told.advice.unwrap().contains("USB 3"));
    }

    #[test]
    fn there_are_words_for_every_driver_in_the_table() {
        for driver in products::all().filter_map(|product| product.driver) {
            assert_ne!(get(driver), get("a driver nobody knows"), "{driver}");
            assert_ne!(repair(driver), repair("a driver nobody knows"), "{driver}");
        }
    }

    #[test]
    fn only_radios_for_controllers_are_described_as_such() {
        assert!(explain(&item("steamvr_radio")).text.contains("Controllers and trackers"));
        let frame = explain(&item("steam_frame_radio"));
        assert!(frame.ready && !frame.text.contains("trackers"), "{}", frame.text);
    }

    #[test]
    fn whatever_is_wrong_can_be_explained() {
        let panels = [PanelState::NotNeeded, PanelState::Missing, PanelState::Reserved { target: 1 }, nvidia()];
        for product in products::all() {
            for panel in &panels {
                for driver in [item(product.slug).driver, DriverMatch::Unknown] {
                    let told = explain(&HardwareItem { panel: panel.clone(), driver, ..item(product.slug) });
                    assert!(told.text.starts_with("The ") && told.text.ends_with('.'), "{}", told.text);
                    let reserved = matches!(panel, PanelState::Reserved { .. });
                    assert!(told.ready || told.advice.is_some() || reserved, "{}", told.text);
                }
            }
        }
    }

    #[test]
    fn a_headset_nobody_knows_is_explained_too() {
        let mut unknown = item("htc_vive");
        unknown.key = "usb-1234-5678/0".into();
        unknown.name = "Wonder Goggles".into();
        unknown.driver = DriverMatch::Unknown;
        let told = explain(&unknown);
        assert!(!told.ready && told.text.contains("Wonder Goggles") && told.advice.is_some());
    }
}
