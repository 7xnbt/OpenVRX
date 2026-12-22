//! What OpenVRX knows about VR products. The products themselves are in
//! [`table`].

use openvrx_core::display::EdidId;
use openvrx_core::hardware::{HardwareKind, UsbId};

mod table;

use table::{usb, BIGSCREEN, HTC, OCULUS, PICO, VALVE};
pub(crate) use table::{HEADSETS, OTHERS};

/// A product.
#[derive(Debug)]
pub(crate) struct Product {
    /// The first half of its key. Products that differ only in their name
    /// share one.
    pub slug: &'static str,
    /// Name for the user.
    pub name: &'static str,
    /// Who makes it. Empty when it could be anybody.
    pub vendor: &'static str,
    /// What it is.
    pub kind: HardwareKind,
    /// What proves that it's there, the device whose serial number counts first.
    pub marks: &'static [Mark],
    /// Other devices in the same housing. They may exist elsewhere too.
    pub parts: &'static [UsbId],
    /// Makers of the hubs in the housing, if they can be told by that.
    pub hubs: &'static [u16],
    /// Whether devices with its container id are in the same housing. Not so
    /// when another unit may have the same id.
    pub container: bool,
    /// The device its driver can't do without.
    pub needs: Option<UsbId>,
    /// Who shows the pictures.
    pub picture: Picture,
    /// What its display calls itself. Empty when that isn't known.
    pub panels: &'static [Panel],
    /// Whether its display has Microsoft's sign for headsets (see
    /// [`crate::edid`]). Windows keeps the desktop off a display that does.
    /// `None` when nobody has looked.
    pub marked: Option<bool>,
    /// The SteamVR driver that runs it.
    pub driver: Option<&'static str>,
    /// When the device's own name has this word in it, that name is better.
    pub own_name: Option<&'static str>,
}

/// What proves that a product is there.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Mark {
    /// This device.
    Is(UsbId),
    /// This device, plugged into a hub of this maker.
    BehindHubOf(UsbId, u16),
    /// The first device, when the second is in the same housing. The second is
    /// in no other product.
    With(UsbId, UsbId),
    /// Any device of this maker with this word in its name.
    Named(u16, &'static str),
}

/// Who puts the pictures on the headset's display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Picture {
    /// OpenVRX, so it has to reach the display.
    OpenVrx,
    /// The headset's driver, on a display that is connected to this PC.
    Driver,
    /// The headset's driver, through USB or the network. Also everything
    /// that shows no pictures.
    NoDisplay,
}

/// What a display calls itself: a maker, and one product number or a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Panel {
    maker: u16,
    first: u16,
    last: u16,
}

impl Panel {
    /// Whether the display is this one.
    pub fn is(&self, display: EdidId) -> bool {
        display.vendor == self.maker && (self.first..=self.last).contains(&display.product)
    }

    /// One number, not a range.
    fn is_exact(&self) -> bool {
        self.first == self.last
    }
}

impl Product {
    /// The name of one that calls itself `own`.
    pub fn title(&self, own: Option<&str>) -> String {
        let Some(own) = own else { return self.name.to_owned() };
        if let Some(word) = self.own_name.filter(|word| contains(own, word)) {
            // "Quest 3" lacks the maker, "Oculus Quest 2" and "PICO 4" don't.
            return if own.starts_with(word) && word != self.vendor { format!("{} {own}", self.vendor) } else { own.to_owned() };
        }
        // Windows Mixed Reality controllers say "Motion controller - Left" over Bluetooth.
        if self.slug == "wmr_controller" {
            if let Some(hand) = ["left", "right"].into_iter().find(|hand| contains(own, hand)) {
                return format!("{} ({hand})", self.name);
            }
        }
        self.name.to_owned()
    }

    /// Whether it's made of more than one device.
    pub fn has_parts(&self) -> bool {
        !self.parts.is_empty()
    }

    /// Whether a device can be in its housing.
    pub fn has(&self, id: UsbId) -> bool {
        let proves = |mark: &Mark| matches!(*mark, Mark::Is(own) | Mark::With(own, _) | Mark::BehindHubOf(own, _) if own == id);
        self.parts.contains(&id) || self.marks.iter().any(proves)
    }

    /// Whether a display can be this product's.
    pub fn has_panel(&self, display: EdidId) -> bool {
        self.panels.iter().any(|panel| {
            // A whole range of numbers gives way to a product that has the exact one.
            panel.is(display) && (panel.is_exact() || !is_exactly_known(display))
        })
    }
}

/// Whether some product's display is known to call itself that.
pub(crate) fn is_exactly_known(display: EdidId) -> bool {
    all().flat_map(|product| product.panels).any(|panel| panel.is_exact() && panel.is(display))
}

/// Whether the text has the word in it, in capitals or not.
pub(crate) fn contains(text: &str, word: &str) -> bool {
    text.to_ascii_lowercase().contains(&word.to_ascii_lowercase())
}

/// Every product.
pub(crate) fn all() -> impl Iterator<Item = &'static Product> {
    HEADSETS.iter().chain(OTHERS)
}

/// The product with this key. Those that share a slug share everything but
/// the name, the maker and the display.
pub(crate) fn by_key(key: &str) -> Option<&'static Product> {
    let slug = key.split('/').next()?;
    all().find(|product| product.slug == slug)
}

/// Whether the device is only ever a part of something, so that it isn't a
/// product by itself even when a driver claims all devices of its maker.
pub(crate) fn is_only_a_part(id: UsbId) -> bool {
    /// A Meta headset waiting for new firmware (Meta's INF).
    const BOOTLOADER: UsbId = usb(OCULUS, 0x0081);
    id == BOOTLOADER || all().any(|product| product.parts.contains(&id))
}

/// The maker's name for products that aren't in the table.
pub(crate) fn maker_name(vid: u16) -> &'static str {
    match vid {
        HTC => "HTC",
        VALVE => "Valve",
        OCULUS => "Meta",
        PICO => "PICO",
        BIGSCREEN => "Bigscreen",
        0x054c => "Sony",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn no_device_proves_two_products() {
        let mut seen: HashMap<UsbId, &str> = HashMap::new();
        for product in all() {
            for mark in product.marks {
                if let Mark::Is(id) = mark {
                    if let Some(other) = seen.insert(*id, product.name) {
                        panic!("{id} is both {other} and {}", product.name);
                    }
                }
            }
        }
    }

    #[test]
    fn products_that_share_a_key_are_used_the_same_way() {
        for a in all() {
            assert!(!a.slug.is_empty() && !a.name.is_empty() && !a.marks.is_empty(), "{a:?}");
            assert!(!a.slug.contains('/'));
            let used = |product: &Product| (product.kind, product.picture, product.marked, product.driver, product.needs);
            for b in all().filter(|b| b.slug == a.slug) {
                assert_eq!(used(a), used(b), "{} and {}", a.name, b.name);
            }
        }
    }

    #[test]
    fn what_a_headset_needs_is_one_of_its_parts() {
        for product in all() {
            if let Some(id) = product.needs {
                assert!(product.has(id), "{}", product.name);
            }
        }
    }

    #[test]
    fn displays_are_named_the_way_windows_names_them() {
        let names = [
            ("HTC Vive", "HVRAA01"),
            ("Valve Index", "VLV91A8"),
            ("Valve Index", "VLV91B3"),
            ("Dell Visor", "DEL7FCE"),
            ("HP Reverb G2", "HPN36C1"),
        ];
        for (product, display) in names {
            let product = all().find(|p| p.name == product).unwrap();
            assert!(product.has_panel(crate::edid::from_windows_name(display).unwrap()), "{display}");
        }
    }

    #[test]
    fn a_range_of_displays_gives_way_to_an_exact_number() {
        let pro_2 = all().find(|p| p.slug == "htc_vive_pro_2").unwrap();
        assert!(!pro_2.has_panel(crate::edid::from_windows_name("HVRAA01").unwrap()), "that is the first Vive's");
        assert!(pro_2.has_panel(crate::edid::from_windows_name("HVRAA09").unwrap()));
        assert!(!pro_2.has_panel(crate::edid::from_windows_name("SNYC207").unwrap()));
    }

    #[test]
    fn devices_name_themselves_where_the_number_is_not_enough() {
        let by_slug = |slug: &str| by_key(slug).unwrap();
        assert_eq!(by_slug("meta_quest").title(Some("Quest 3")), "Meta Quest 3");
        assert_eq!(by_slug("meta_quest").title(Some("Oculus Quest 2")), "Oculus Quest 2");
        assert_eq!(by_slug("meta_quest").title(Some("XRSP Device")), "Meta Quest");
        assert_eq!(by_slug("meta_quest").title(None), "Meta Quest");
        assert_eq!(by_slug("pico").title(Some("PICO 4")), "PICO 4");
        assert_eq!(by_slug("wmr_controller").title(Some("Motion controller - Left")), "Windows Mixed Reality controller (left)");
        assert_eq!(by_slug("wmr").title(Some("QHMD")), "Dell Visor");
    }
}
