//! What OpenVRX tells the user about hardware. All of it is in this file.

use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, PanelState, UsbId};

use crate::products::{self, Picture, Product};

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
    if item.kind == HardwareKind::Headset {
        return headset(name, driver, product, &item.panel);
    }
    let text = match item.kind {
        HardwareKind::Receiver => format!("The {name} is connected. Controllers and trackers can use it."),
        _ => format!("The {name} is connected and its driver is installed."),
    };
    Explanation { ready: true, text, advice: None }
}

/// `product` is `None` for a headset that isn't in the table.
fn headset(name: &str, driver: &str, product: Option<&Product>, panel: &PanelState) -> Explanation {
    let picture = product.map_or(Picture::OpenVrx, |product| product.picture);
    let marked = product.and_then(|product| product.marked);
    let fine = |text: String| Explanation { ready: true, text, advice: note(driver) };
    match panel {
        PanelState::NotNeeded => fine(format!("The {name} is connected by USB. Its driver sends the pictures to it.")),
        PanelState::Desktop { monitor, refresh_hz, .. } => {
            fine(format!("The {name} is connected. Windows uses its display as an ordinary monitor, {monitor} at {refresh_hz:.0} Hz."))
        }
        PanelState::DirectMode { vendor } if picture == Picture::Driver => {
            fine(format!("The {name} is connected. Its driver shows the pictures itself, through {vendor}'s direct mode."))
        }
        // Tried with a Dell Visor and an HTC Vive.
        PanelState::DirectMode { vendor } if vendor == "NVIDIA" => {
            let tried = product.is_some_and(|product| matches!(product.slug, "wmr" | "htc_vive"));
            let otherwise = || {
                format!("So far this has only been tried with an HTC Vive and a Dell Visor. If the {name} stays dark: {}", leave_direct_mode(marked))
            };
            Explanation {
                ready: true,
                text: format!("The {name} is connected. OpenVRX draws on its display through NVIDIA's direct mode."),
                advice: if tried { note(driver) } else { Some(otherwise()) },
            }
        }
        PanelState::DirectMode { vendor } => wrong(
            format!(
                "The {name} is connected, but {vendor}'s graphics driver keeps its display for SteamVR (\"direct mode\"). \
                 OpenVRX can't show anything on it."
            ),
            &leave_direct_mode(marked),
        ),
        PanelState::Reserved { .. } if picture == Picture::Driver => {
            fine(format!("The {name} is connected. Windows keeps the desktop off its display, and its driver shows the pictures itself."))
        }
        PanelState::Reserved { .. } => Explanation {
            ready: true,
            text: format!(
                "The {name} is connected. Windows recognizes its display as a headset's and keeps the desktop off it. \
                 OpenVRX draws on it through Windows' own interface for headsets, on any maker's graphics card."
            ),
            advice: Some(format!(
                "This hasn't been tried with a headset yet. If the {name} stays dark, close SteamVR and every other program for headsets."
            )),
        },
        PanelState::Missing => wrong(format!("The {name} is connected by USB, but OpenVRX can't find its display."), &find_display(picture, marked)),
    }
}

/// What to do about SteamVR's direct mode. `marked` is [`Product::marked`].
///
/// The way to the button is that of SteamVR 2.19, read in the files of its
/// settings page. That a headset is a monitor afterwards is what SteamVR says
/// next to the button. Windows has a say in it too, though.
fn leave_direct_mode(marked: Option<bool>) -> String {
    let then = match marked {
        Some(true) => {
            "This headset doesn't become an ordinary monitor: Windows recognizes its display as a headset's and keeps the desktop off it. \
             OpenVRX draws on such a display through Windows' own interface for headsets, which hasn't been tried with a headset yet."
        }
        Some(false) => "The headset should then be an ordinary monitor, which OpenVRX can use.",
        None => "If Windows shows the headset as an ordinary monitor after that, OpenVRX can use it.",
    };
    format!(
        "Quit OpenVRX first, because SteamVR can't start while it is open. In SteamVR open Settings, turn on \"Advanced Settings\", choose \"Developer\" and press \"Disable Direct Mode\" under \
         \"Legacy Settings\". Then restart SteamVR once, close it and open OpenVRX again. {then} \"Enable Direct Mode\" in the same place undoes this."
    )
}

/// What to try when a headset's display isn't there, isn't in use, or can't be
/// told from another headset's. The state doesn't say which of these it is.
fn find_display(picture: Picture, marked: Option<bool>) -> String {
    let hidden = match (picture, marked) {
        (Picture::Driver, _) => {
            "On a graphics card that isn't NVIDIA's, OpenVRX can't see a display in direct mode. The headset's driver can use it all the same."
        }
        (_, Some(true)) => "On a graphics card that isn't NVIDIA's, OpenVRX can't see a display that SteamVR's direct mode hides.",
        _ => {
            "On a graphics card that isn't NVIDIA's, SteamVR's direct mode can hide it too. To free it, quit OpenVRX, because SteamVR can't start \
             while it is open. In SteamVR's Settings turn on \"Advanced Settings\", choose \"Developer\" and press \"Disable Direct Mode\". Then \
             close SteamVR and open OpenVRX again."
        }
    };
    format!(
        "Check that the headset has power and that its video cable is in the graphics card. If Windows' display settings show it as disconnected \
         or as a duplicate of a monitor, choose \"Extend these displays\". If two headsets are connected, unplug one. {hidden}"
    )
}

/// A headset of which Windows sees only a part.
fn incomplete(name: &str, part: UsbId) -> Explanation {
    // The cameras of Windows Mixed Reality headsets are the one part that
    // doesn't work on an old USB port at all.
    if products::by_key("wmr").is_some_and(|wmr| wmr.needs == Some(part)) {
        return wrong(
            format!("The {name} is connected, but Windows doesn't see its cameras."),
            "Plug its USB cable into a USB 3 port of the PC itself, without a hub in between.",
        );
    }
    wrong(
        format!("The {name} is connected, but Windows sees only a part of it."),
        "Unplug its cables, the power supply too, wait ten seconds and plug everything in again. If that doesn't help, try another USB port.",
    )
}

fn wrong(text: String, advice: &str) -> Explanation {
    Explanation { ready: false, text, advice: Some(advice.to_owned()) }
}

/// What has to be there besides the driver, and can't be seen from here.
fn note(driver: &str) -> Option<String> {
    let link = "The driver works with Meta Horizon Link, Meta's program for the PC, which has to be installed and running.";
    driver.starts_with("oculus").then(|| link.to_owned())
}

/// What to do about a driver that is registered, but whose library is gone.
pub(crate) fn repair(driver: &str) -> String {
    let program = match driver {
        "lighthouse" | "vrlink" | "oculus" => "SteamVR",
        "oasis" => "\"Oasis Driver for Windows Mixed Reality\"",
        "playstation_vr2" => "\"PlayStation VR2 App\"",
        "pico" => "PICO Connect",
        _ => "the program that it belongs to",
    };
    format!("The driver is registered with SteamVR, but the file with its code isn't there. Install {program} again.")
}

/// How to get a driver.
pub(crate) fn get(driver: &str) -> &'static str {
    match driver {
        "lighthouse" | "vrlink" => "Install SteamVR. It's free on Steam, and OpenVRX uses the driver in it.",
        "oculus" => "Install SteamVR, which is free on Steam and has the driver in it, and Meta Horizon Link, Meta's program for the PC.",
        "oasis" => "Install \"Oasis Driver for Windows Mixed Reality\" from Steam.",
        "playstation_vr2" => "Install \"PlayStation VR2 App\" from Steam.",
        "pico" => "Install PICO Connect, PICO's program for the PC.",
        _ => "Install the software its maker offers for SteamVR.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::display::PixelRect;

    fn item(slug: &str) -> HardwareItem {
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
        }
    }

    fn nvidia() -> PanelState {
        PanelState::DirectMode { vendor: "NVIDIA".into() }
    }

    #[test]
    fn a_vive_in_direct_mode_works_or_comes_with_the_way_out() {
        let told = explain(&HardwareItem { panel: nvidia(), ..item("htc_vive") });
        assert!(told.ready && told.advice.is_none(), "{told:?}");
        assert!(told.text.contains("HTC Vive") && told.text.contains("NVIDIA"), "{}", told.text);
        let told = explain(&HardwareItem { panel: PanelState::DirectMode { vendor: "Somebody".into() }, ..item("htc_vive") });
        let advice = told.advice.unwrap();
        assert!(!told.ready && advice.contains("Disable Direct Mode"), "{advice}");
        // SteamVR can't start as long as OpenVRX runs.
        assert!(advice.starts_with("Quit OpenVRX first") && advice.contains("open OpenVRX again"), "{advice}");
        assert!(advice.contains("should then be an ordinary monitor"), "{advice}");
    }

    #[test]
    fn nobody_is_promised_a_monitor_that_windows_would_not_make_one() {
        for slug in ["wmr", "playstation_vr2"] {
            // Out of another maker's direct mode, Windows keeps the display
            // for headsets.
            let told = explain(&HardwareItem { panel: PanelState::DirectMode { vendor: "Somebody".into() }, ..item(slug) });
            let advice = told.advice.unwrap();
            assert!(!told.ready && advice.contains("doesn't become an ordinary monitor") && advice.contains("Windows' own interface"), "{advice}");
            let lost = explain(&HardwareItem { panel: PanelState::Missing, ..item(slug) }).advice.unwrap();
            assert!(lost.contains("power") && !lost.contains("Disable Direct Mode"), "{lost}");
        }
        // Nobody has looked at the display of an Index.
        let advice = explain(&HardwareItem { panel: nvidia(), ..item("valve_index") }).advice.unwrap();
        assert!(advice.contains("Disable Direct Mode") && advice.contains("If Windows shows"), "{advice}");
    }

    #[test]
    fn direct_mode_is_fine_when_the_driver_shows_the_pictures() {
        for slug in ["oculus_rift", "oculus_rift_s"] {
            let told = explain(&HardwareItem { panel: nvidia(), ..item(slug) });
            assert!(told.ready, "{told:?}");
            // Its driver needs direct mode, so nobody should switch that off for it.
            let lost = explain(&HardwareItem { panel: PanelState::Missing, ..item(slug) }).advice.unwrap();
            assert!(lost.contains("power") && !lost.contains("Disable Direct Mode"), "{lost}");
        }
        let lost = explain(&HardwareItem { panel: PanelState::Missing, ..item("htc_vive") }).advice.unwrap();
        // The whole way: the page "Developer" is hidden without the first step.
        let steps = ["quit OpenVRX", "Advanced Settings", "Developer", "Disable Direct Mode", "open OpenVRX again"].map(|step| lost.find(step));
        assert!(steps.iter().all(Option::is_some) && steps.is_sorted(), "{lost}");
    }

    #[test]
    fn a_display_windows_keeps_for_headsets_is_used() {
        let told = explain(&HardwareItem { panel: PanelState::Reserved { target: 1 }, ..item("htc_vive") });
        assert!(told.ready && told.text.contains("any maker's graphics card"), "{}", told.text);
        assert!(told.advice.is_some_and(|advice| advice.contains("hasn't been tried")));
    }

    #[test]
    fn a_monitor_is_named_with_its_refresh_rate() {
        let panel = PanelState::Desktop { monitor: r"\\.\DISPLAY3".into(), bounds: PixelRect::default(), refresh_hz: 89.9 };
        let told = explain(&HardwareItem { panel, ..item("htc_vive") });
        assert!(told.ready && told.text.contains(r"\\.\DISPLAY3 at 90 Hz"), "{}", told.text);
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
