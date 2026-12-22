//! The products OpenVRX knows by their numbers.
//!
//! Every entry says where its numbers come from:
//!
//! * *seen*: read from the real device.
//! * *SteamVR*: the numbers `driver_lighthouse.dll` and its neighbours in
//!   SteamVR 2.19 look for, and the manifests of its drivers.
//! * *INF*: the lists of devices in the drivers that Meta, PICO, Sony and
//!   Microsoft install on Windows.
//! * *usb.ids*: the public list of USB numbers.
//! * *Monado*, *libsurvive*, *Linux*: the sources of those projects. Monado's
//!   are in `vive_prober.h` and `wmr_common.h`, libsurvive's in `driver_vive.c`,
//!   Linux keeps a list of headsets' displays in `drm_edid.c`.
//!
//! A product that isn't here isn't lost: when an installed driver claims one
//! of its devices, it's shown under the name it gives itself. For Pimax and
//! Varjo there was no source to be sure of, so that is how they appear.

use openvrx_core::hardware::{HardwareKind, UsbId};

use super::{Mark, Panel, Picture, Product};
use crate::edid::maker;

pub(super) const fn usb(vid: u16, pid: u16) -> UsbId {
    UsbId { vid, pid }
}

const fn panel(letters: &[u8; 3], product: u16) -> Panel {
    Panel { maker: maker(letters), first: product, last: product }
}

const fn panels(letters: &[u8; 3], first: u16, last: u16) -> Panel {
    Panel { maker: maker(letters), first, last }
}

// --- makers -------------------------------------------------------------

pub(super) const HTC: u16 = 0x0bb4;
pub(super) const VALVE: u16 = 0x28de;
pub(super) const OCULUS: u16 = 0x2833;
pub(super) const PICO: u16 = 0x2d40;
pub(super) const BIGSCREEN: u16 = 0x35bd;

// --- devices that more than one product has ------------------------------

/// The part that sees the base stations, in headsets after the first Vive,
/// in trackers and in controllers (SteamVR's firmware lists; seen in trackers,
/// which call themselves "LHR").
const TRACKING: UsbId = usb(VALVE, 0x2300);
/// Valve's radio for controllers and trackers, "Watchman Dongle" (usb.ids, seen).
const RADIO: UsbId = usb(VALVE, 0x2101);
/// Its successor, "Valve VR Radio & HMD Mic" (SteamVR, seen).
const RADIO_2: UsbId = usb(VALVE, 0x2102);
/// "HoloLens Sensors": the cameras and the motion sensor of every Windows
/// Mixed Reality headset (Microsoft's INF, Monado, seen).
const WMR_SENSORS: UsbId = usb(0x045e, 0x0659);
/// The two halves of the USB hub in a Windows Mixed Reality headset (seen in a Dell Visor).
const WMR_HUBS: [UsbId; 2] = [usb(0x04b4, 0x6504), usb(0x04b4, 0x6506)];
const WMR_PARTS: &[UsbId] = &[WMR_SENSORS, WMR_HUBS[0], WMR_HUBS[1]];

/// Starting point for the entries below.
const HEADSET: Product = Product {
    slug: "",
    name: "",
    vendor: "",
    kind: HardwareKind::Headset,
    marks: &[],
    parts: &[],
    hubs: &[],
    container: true,
    needs: None,
    picture: Picture::OpenVrx,
    panels: &[],
    marked: None,
    driver: None,
    own_name: None,
};

const WMR: Product = Product {
    slug: "wmr",
    parts: WMR_PARTS,
    needs: Some(WMR_SENSORS),
    // Seen in a Dell Visor. The sign is Microsoft's own, so the others are taken to
    // have it too, though nobody has looked.
    marked: Some(true),
    // The manifest of the Oasis driver on Steam claims 045E.0659.
    driver: Some("oasis"),
    ..HEADSET
};

const ACCESSORY: Product = Product { picture: Picture::NoDisplay, ..HEADSET };
const RECEIVER: Product = Product { kind: HardwareKind::Receiver, vendor: "Valve", driver: Some("lighthouse"), ..ACCESSORY };
const CONTROLLER: Product = Product { kind: HardwareKind::Controller, ..ACCESSORY };

/// Headsets of which the maker is known. They are looked for first, so that
/// they can take the parts that would otherwise look like something else.
pub(crate) const HEADSETS: &[Product] = &[
    Product {
        slug: "htc_vive",
        name: "HTC Vive",
        vendor: "HTC",
        // "Lighthouse FPGA RX" and the main board (SteamVR, usb.ids, seen).
        marks: &[Mark::Is(usb(VALVE, 0x2000)), Mark::Is(usb(HTC, 0x2c87))],
        // Two radios, and the Bluetooth chip of the link box (seen; usb.ids has 0306).
        parts: &[RADIO, usb(HTC, 0x0306)],
        // The hubs of the headset, 2134, and of the link box, 2210 (seen) or 2744 (usb.ids).
        hubs: &[HTC],
        // The headset's hub only has the name of its chip there, and what is behind
        // it repeats that (seen).
        container: false,
        needs: Some(usb(VALVE, 0x2000)),
        // SteamVR's table of displays, Linux.
        panels: &[panel(b"HVR", 0xaa01)],
        // Seen. Without direct mode Windows has used it as an ordinary monitor (seen too).
        marked: Some(false),
        driver: Some("lighthouse"),
        ..HEADSET
    },
    Product {
        slug: "htc_vive_pro",
        name: "HTC Vive Pro",
        vendor: "HTC",
        // The main board (SteamVR, Monado). 030B is the sound (SteamVR).
        marks: &[Mark::With(TRACKING, usb(HTC, 0x0309)), Mark::Is(usb(HTC, 0x0309))],
        parts: &[TRACKING, RADIO, RADIO_2, usb(HTC, 0x030b), usb(HTC, 0x0306)],
        hubs: &[HTC],
        // Nobody has looked, and the first Vive's is of no use.
        container: false,
        needs: Some(TRACKING),
        // SteamVR's table of displays, Linux.
        panels: &[panel(b"HVR", 0xaa02)],
        driver: Some("lighthouse"),
        ..HEADSET
    },
    Product {
        slug: "htc_vive_pro_2",
        name: "HTC Vive Pro 2",
        vendor: "HTC",
        // The main board (Monado).
        marks: &[Mark::With(TRACKING, usb(HTC, 0x0342)), Mark::Is(usb(HTC, 0x0342))],
        parts: &[TRACKING, RADIO, RADIO_2, usb(HTC, 0x030b), usb(HTC, 0x0306)],
        hubs: &[HTC],
        container: false,
        needs: Some(TRACKING),
        // Its number isn't known, only the maker.
        panels: &[panels(b"HVR", 0x0000, 0xffff)],
        driver: Some("lighthouse"),
        ..HEADSET
    },
    Product {
        slug: "valve_index",
        name: "Valve Index",
        vendor: "Valve",
        // TRACKING alone could be a tracker on the desk. Inside an Index it's next to the
        // camera, 2400 (SteamVR's `aitcamlib.dll`), or behind a hub with Valve's number. The
        // hub is the one thing in this table without a source at hand: it's remembered from
        // lists of an Index's devices. Valve sells no hub by itself that could be mistaken for it.
        marks: &[
            Mark::BehindHubOf(TRACKING, VALVE),
            Mark::With(TRACKING, usb(VALVE, 0x2400)),
            Mark::Is(usb(VALVE, 0x2400)),
        ],
        parts: &[TRACKING, RADIO, RADIO_2],
        hubs: &[VALVE],
        needs: Some(TRACKING),
        // SteamVR's table of displays; Linux has the others.
        panels: &[panel(b"VLV", 0x91a8), panels(b"VLV", 0x91b0, 0x91bf)],
        driver: Some("lighthouse"),
        ..HEADSET
    },
    Product {
        slug: "bigscreen_beyond",
        name: "Bigscreen Beyond",
        vendor: "Bigscreen",
        // SteamVR's table of headsets. What its display is called isn't known.
        marks: &[Mark::With(TRACKING, usb(BIGSCREEN, 0x0101)), Mark::Is(usb(BIGSCREEN, 0x0101))],
        parts: &[TRACKING],
        hubs: &[BIGSCREEN],
        needs: Some(TRACKING),
        driver: Some("lighthouse"),
        ..HEADSET
    },
    Product {
        slug: "oculus_rift_s",
        name: "Oculus Rift S",
        vendor: "Oculus",
        // The headset, its cameras, its hubs (Oculus' INFs).
        marks: &[Mark::Is(usb(OCULUS, 0x0051))],
        parts: &[usb(OCULUS, 0x4051), usb(OCULUS, 0x2051), usb(OCULUS, 0x2052)],
        hubs: &[OCULUS],
        picture: Picture::Driver,
        // Linux.
        panels: &[panel(b"OVR", 0x0012)],
        driver: Some("oculus"),
        ..HEADSET
    },
    Product {
        slug: "oculus_rift",
        name: "Oculus Rift",
        vendor: "Oculus",
        // All five are "Rift CV1" in usb.ids; 0330 is the sound.
        marks: &[Mark::Is(usb(OCULUS, 0x0031))],
        parts: &[usb(OCULUS, 0x1031), usb(OCULUS, 0x2031), usb(OCULUS, 0x3031), usb(OCULUS, 0x0330)],
        hubs: &[OCULUS],
        picture: Picture::Driver,
        // Linux.
        panels: &[panel(b"OVR", 0x0004)],
        driver: Some("oculus"),
        ..HEADSET
    },
    Product {
        slug: "meta_quest",
        name: "Meta Quest",
        vendor: "Meta",
        // The devices for which Meta's INF installs the interface that Link uses. The
        // name tells the model; 5013 says "Quest 3" (seen), usb.ids has 0137, 0182 and 0183.
        marks: &[
            Mark::Is(usb(OCULUS, 0x0137)),
            Mark::Is(usb(OCULUS, 0x0182)),
            Mark::Is(usb(OCULUS, 0x0183)),
            Mark::Is(usb(OCULUS, 0x0186)),
            Mark::Is(usb(OCULUS, 0x5007)),
            Mark::Is(usb(OCULUS, 0x5008)),
            Mark::Is(usb(OCULUS, 0x500b)),
            Mark::Is(usb(OCULUS, 0x500c)),
            Mark::Is(usb(OCULUS, 0x500d)),
            Mark::Is(usb(OCULUS, 0x500e)),
            Mark::Is(usb(OCULUS, 0x5010)),
            Mark::Is(usb(OCULUS, 0x5011)),
            Mark::Is(usb(OCULUS, 0x5012)),
            Mark::Is(usb(OCULUS, 0x5013)),
            Mark::Is(usb(OCULUS, 0x5017)),
            Mark::Is(usb(OCULUS, 0x5018)),
            Mark::Is(usb(OCULUS, 0x5019)),
            Mark::Is(usb(OCULUS, 0x501a)),
            Mark::Named(OCULUS, "Quest"),
        ],
        picture: Picture::NoDisplay,
        driver: Some("oculus"),
        own_name: Some("Quest"),
        ..HEADSET
    },
    Product {
        slug: "pico",
        name: "PICO headset",
        vendor: "PICO",
        // PICO's INF. 00B7 says "PICO 4" (seen).
        marks: &[
            Mark::Is(usb(PICO, 0x00b4)),
            Mark::Is(usb(PICO, 0x00b5)),
            Mark::Is(usb(PICO, 0x00b6)),
            Mark::Is(usb(PICO, 0x00b7)),
            Mark::Named(PICO, "PICO"),
        ],
        picture: Picture::NoDisplay,
        driver: Some("pico"),
        own_name: Some("PICO"),
        ..HEADSET
    },
    Product {
        slug: "playstation_vr2",
        name: "PlayStation VR2",
        vendor: "Sony",
        // Sony's INF, seen. It has no serial number.
        marks: &[Mark::Is(usb(0x054c, 0x0cde))],
        // Sony's driver describes the display and shows nothing itself: it has the class for
        // `IVRDisplayComponent` in it, but not the one for `IVRDriverDirectModeComponent`
        // that Oculus' driver has. SteamVR lists the display among those it draws on.
        picture: Picture::OpenVrx,
        // Seen.
        panels: &[panel(b"SNY", 0xc207)],
        marked: Some(true),
        driver: Some("playstation_vr2"),
        ..HEADSET
    },
    // Windows Mixed Reality: next to the sensors every headset has a device of its
    // maker's. The displays are listed in Microsoft's INF for headset monitors.
    Product {
        name: "Dell Visor",
        vendor: "Dell",
        // Seen, Monado. It calls itself "QHMD".
        marks: &[Mark::Is(usb(0x413c, 0xb0d5))],
        panels: &[panel(b"DEL", 0x7fce)],
        ..WMR
    },
    Product {
        name: "HP Windows Mixed Reality headset",
        vendor: "HP",
        // Monado (VR1000).
        marks: &[Mark::Is(usb(0x03f0, 0x0367))],
        panels: HP_PANELS,
        ..WMR
    },
    Product {
        name: "HP Reverb",
        vendor: "HP",
        // Monado.
        marks: &[Mark::Is(usb(0x03f0, 0x0c6a))],
        panels: HP_PANELS,
        ..WMR
    },
    Product {
        name: "HP Reverb G2",
        vendor: "HP",
        // Monado.
        marks: &[Mark::Is(usb(0x03f0, 0x0580))],
        panels: HP_PANELS,
        ..WMR
    },
    Product {
        name: "Lenovo Explorer",
        vendor: "Lenovo",
        // Monado.
        marks: &[Mark::Is(usb(0x17ef, 0xb801))],
        panels: &[panel(b"LEN", 0x0408), panel(b"LEN", 0xb800)],
        ..WMR
    },
    Product {
        name: "Samsung Odyssey+",
        vendor: "Samsung",
        // Monado.
        marks: &[Mark::Is(usb(0x04e8, 0x7310))],
        panels: &[panel(b"SEC", 0x144a)],
        ..WMR
    },
    Product {
        name: "Samsung Odyssey",
        vendor: "Samsung",
        // Monado.
        marks: &[Mark::Is(usb(0x04e8, 0x7312))],
        panels: &[panel(b"SEC", 0x144a)],
        ..WMR
    },
    Product {
        name: "Medion Erazer X1000",
        vendor: "Medion",
        // Monado. Microsoft's list doesn't say which display is Medion's.
        marks: &[Mark::Is(usb(0x0408, 0xb5d5))],
        ..WMR
    },
];

const HP_PANELS: &[Panel] = &[panel(b"HPN", 0x3515), panel(b"HPN", 0x362e), panel(b"HPN", 0x36c0), panel(b"HPN", 0x36c1)];

/// What is looked for among the devices that no known headset has taken.
pub(crate) const OTHERS: &[Product] = &[
    Product {
        // One whose maker isn't in the list above: Acer, Asus, Fujitsu ...
        name: "Windows Mixed Reality headset",
        vendor: "",
        marks: &[Mark::Is(WMR_SENSORS)],
        panels: &[
            panel(b"ACR", 0x7fce),
            panel(b"AUS", 0xc102),
            panel(b"DSJ", 0x0008),
            panel(b"FUJ", 0x1970),
            panel(b"DEL", 0x7fce),
            panel(b"SEC", 0x144a),
            panel(b"LEN", 0x0408),
            panel(b"LEN", 0xb800),
            HP_PANELS[0],
            HP_PANELS[1],
            HP_PANELS[2],
            HP_PANELS[3],
        ],
        ..WMR
    },
    Product {
        slug: "vive_controller",
        name: "HTC Vive controller",
        vendor: "HTC",
        // SteamVR's manifest, libsurvive, seen. It calls itself "VRC".
        marks: &[Mark::Is(usb(VALVE, 0x2012))],
        driver: Some("lighthouse"),
        ..CONTROLLER
    },
    Product {
        slug: "vive_tracker",
        name: "HTC Vive Tracker",
        vendor: "HTC",
        // SteamVR opens it; that it's the first tracker is in libsurvive.
        marks: &[Mark::Is(usb(VALVE, 0x2022))],
        kind: HardwareKind::Tracker,
        driver: Some("lighthouse"),
        ..ACCESSORY
    },
    Product {
        // Trackers from 2018 on, Index controllers and others are the same
        // device to USB, and may not even say which (seen: "LHR").
        slug: "steamvr_tracked",
        name: "SteamVR tracker or controller",
        vendor: "",
        marks: &[Mark::Is(TRACKING)],
        kind: HardwareKind::Tracker,
        driver: Some("lighthouse"),
        ..ACCESSORY
    },
    Product { slug: "steamvr_radio", name: "SteamVR wireless receiver", marks: &[Mark::Is(RADIO), Mark::Is(RADIO_2)], ..RECEIVER },
    Product {
        slug: "steam_frame_radio",
        name: "Steam Frame wireless adapter",
        // SteamVR's `vrlink` driver and its warning about a missing driver for this adapter.
        // It's a network adapter for the headset's pictures, not a radio for controllers.
        marks: &[Mark::Is(usb(VALVE, 0x2432))],
        kind: HardwareKind::Other,
        driver: Some("vrlink"),
        ..RECEIVER
    },
    Product {
        slug: "oculus_sensor",
        name: "Oculus Rift sensor",
        vendor: "Oculus",
        // Oculus' INF; usb.ids has 0211. 0201 is the DK2's.
        marks: &[
            Mark::Is(usb(OCULUS, 0x0201)),
            Mark::Is(usb(OCULUS, 0x0211)),
            Mark::Is(usb(OCULUS, 0x0221)),
            Mark::Is(usb(OCULUS, 0x0299)),
        ],
        kind: HardwareKind::Other,
        driver: Some("oculus"),
        ..ACCESSORY
    },
    Product {
        slug: "wmr_controller",
        name: "Windows Mixed Reality controller",
        vendor: "",
        // Microsoft's INF, Monado, seen.
        marks: &[Mark::Is(usb(0x045e, 0x065b))],
        driver: Some("oasis"),
        ..CONTROLLER
    },
    Product {
        slug: "wmr_controller",
        name: "Samsung Odyssey controller",
        vendor: "Samsung",
        // Monado; Microsoft's driver has the number without a name.
        marks: &[Mark::Is(usb(0x045e, 0x065d))],
        driver: Some("oasis"),
        ..CONTROLLER
    },
    Product {
        slug: "wmr_controller",
        name: "HP Reverb G2 controller",
        vendor: "HP",
        // Monado; Microsoft's driver has the number without a name.
        marks: &[Mark::Is(usb(0x045e, 0x066a))],
        driver: Some("oasis"),
        ..CONTROLLER
    },
    Product {
        slug: "vr2_sense",
        name: "PlayStation VR2 Sense controller (left)",
        vendor: "Sony",
        // Seen, also which hand it's for.
        marks: &[Mark::Is(usb(0x054c, 0x0e45))],
        driver: Some("playstation_vr2"),
        ..CONTROLLER
    },
    Product {
        slug: "vr2_sense",
        name: "PlayStation VR2 Sense controller (right)",
        vendor: "Sony",
        marks: &[Mark::Is(usb(0x054c, 0x0e46))],
        driver: Some("playstation_vr2"),
        ..CONTROLLER
    },
];
