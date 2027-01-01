//! Which connector, mode and plane a headset's pictures go to.  Nothing here
//! asks anybody anything.

use openvrx_core::display::EdidId;
use openvrx_vulkan::DeviceFile;

use crate::gpu::Vendor;

/// Where the headset's display is plugged in, as the kernel says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// `DP-1`.
    pub name: String,
    /// The kernel's number for the connector, if it tells.
    pub id: Option<u32>,
    /// `/dev/dri/card*` of its card.
    pub card: Option<DeviceFile>,
}

/// A display the kernel knows, as far as it matters here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugged {
    pub place: Place,
    pub edid: EdidId,
    /// It says itself that it is a headset's, or is known to be one.
    pub headset: bool,
}

/// Which of the displays is the headset's: the only one with its
/// identification, else the only one that is a headset's at all.
pub fn headsets_place(plugged: &[Plugged], edid: Option<EdidId>) -> Option<&Place> {
    let only = |test: &dyn Fn(&&Plugged) -> bool| {
        let mut like_it = plugged.iter().filter(test);
        like_it.next().filter(|_| like_it.next().is_none()).map(|found| &found.place)
    };
    // Two of the same kind can't be told apart, and taking any of them could
    // light up the wrong headset.
    if edid.is_some() && plugged.iter().any(|it| Some(it.edid) == edid) {
        return only(&|it| Some(it.edid) == edid);
    }
    only(&|it| it.headset)
}

/// A display that the desktop lends to programs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    /// `DP-1`, if the desktop calls it by the kernel's name.
    pub name: String,
    /// The kernel's number for the connector.
    pub id: Option<u32>,
    /// The card it is at.
    pub card: Option<DeviceFile>,
}

/// Which of the desktop's offers is the headset's.
pub fn headsets_offer(offers: &[Offer], place: Option<&Place>) -> Option<usize> {
    let Some(place) = place else {
        // The kernel doesn't say which one it is.  The desktop only offers what
        // isn't a monitor.
        return (offers.len() == 1).then_some(0);
    };
    let differ = |a: Option<DeviceFile>, b: Option<DeviceFile>| a.zip(b).is_some_and(|(a, b)| a != b);
    let fits = |offer: &Offer| {
        !differ(offer.card, place.card)
            && match offer.id.zip(place.id) {
                Some((a, b)) => a == b,
                None => offer.name.eq_ignore_ascii_case(&place.name),
            }
    };
    offers.iter().position(fits)
}

/// An output of an X server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    pub id: u32,
    pub name: String,
    pub connected: bool,
    pub edid: Option<EdidId>,
    /// The server keeps it out of the desktop.
    pub non_desktop: bool,
    /// The kernel's number for the connector.
    pub connector: Option<u32>,
    /// What scans it out now, 0 for nothing.
    pub crtc: u32,
    /// What could.
    pub crtcs: Vec<u32>,
}

/// Which output is the headset's.  Those that are part of the desktop are left
/// alone: a window can cover them.
pub fn headsets_output(outputs: &[Output], edid: Option<EdidId>, place: Option<&Place>) -> Option<usize> {
    let free = |output: &&(usize, &Output)| output.1.connected && output.1.crtc == 0;
    let all: Vec<_> = outputs.iter().enumerate().collect();
    let only = |test: &dyn Fn(&Output) -> bool| {
        let mut like_it = all.iter().filter(free).filter(|(_, output)| test(output));
        like_it.next().filter(|_| like_it.next().is_none()).map(|(index, _)| *index)
    };
    let at_place = |output: &Output| place.is_some_and(|place| place.id.is_some() && place.id == output.connector);
    let its_own = |output: &Output| edid.is_some() && output.edid == edid;
    only(&at_place).or_else(|| only(&its_own)).or_else(|| {
        // One with another identification isn't it, unless nobody knows the
        // headset's.
        let unknown = |output: &Output| edid.is_none() || output.edid.is_none();
        only(&|output| output.non_desktop && unknown(output))
    })
}

/// What can scan an output out while everything else goes on: `busy` are those
/// that have something to do.
pub fn free_crtc(output: &Output, busy: &[u32]) -> Option<u32> {
    output.crtcs.iter().copied().find(|crtc| !busy.contains(crtc))
}

/// A mode of a panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    pub size: [u32; 2],
    pub hz: f64,
}

/// The mode with the panel's size whose rate is nearest to the wanted one.
pub fn best_mode(modes: &[Mode], size: [u32; 2], hz: f64) -> Option<usize> {
    let fitting = modes.iter().enumerate().filter(|(_, mode)| mode.size == size && mode.hz > 1.0);
    fitting.min_by(|(_, a), (_, b)| (a.hz - hz).abs().total_cmp(&(b.hz - hz).abs())).map(|(index, _)| index)
}

/// A plane, which lays an image over a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plane {
    /// It can be used with the headset's display.
    pub fits: bool,
    /// It is on another display now.
    pub elsewhere: bool,
    /// Where it lies in the stack.
    pub level: u32,
}

/// The lowest plane that is free.
pub fn best_plane(planes: &[Plane]) -> Option<usize> {
    let usable = planes.iter().enumerate().filter(|(_, plane)| plane.fits && !plane.elsewhere);
    usable.min_by_key(|(_, plane)| plane.level).map(|(index, _)| index)
}

/// The ways to a panel under X11.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Through {
    /// The server lends the connector.
    Lease,
    /// Vulkan's driver talks to the server itself.
    Driver,
}

/// Which way to try first.  NVIDIA's driver keeps headsets for itself, and its
/// server lends them only since its newer versions; Mesa's takes a lease.
pub fn ways_through_x11(vendor: Vendor) -> [Through; 2] {
    if vendor == Vendor::Nvidia {
        [Through::Driver, Through::Lease]
    } else {
        [Through::Lease, Through::Driver]
    }
}

/// Which of the displays that Vulkan's driver lists is the headset's, when the X
/// server doesn't say: the only one of its size that isn't part of the
/// desktop.  Each one: its size, and whether the desktop has it.
pub fn drivers_display(displays: &[([u32; 2], bool)], size: [u32; 2]) -> Option<usize> {
    let mut like_it = displays.iter().enumerate().filter(|(_, (its, on_desktop))| *its == size && !on_desktop);
    like_it.next().filter(|_| like_it.next().is_none()).map(|(index, _)| index)
}

/// Maker and product in a display's data.
pub fn identification(edid: &[u8]) -> Option<EdidId> {
    let id = |at: usize| Some(u16::from_le_bytes([*edid.get(at)?, *edid.get(at + 1)?]));
    Some(EdidId { vendor: id(8)?, product: id(10)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITS_OWN: EdidId = EdidId { vendor: 0x1234, product: 1 };
    const ANOTHER: EdidId = EdidId { vendor: 0x4321, product: 2 };

    fn card(minor: i64) -> Option<DeviceFile> {
        Some(DeviceFile { major: 226, minor })
    }

    fn place(name: &str, id: Option<u32>, minor: i64) -> Place {
        Place { name: name.into(), id, card: card(minor) }
    }

    fn plugged(name: &str, edid: EdidId, headset: bool) -> Plugged {
        Plugged { place: place(name, None, 1), edid, headset }
    }

    #[test]
    fn the_headsets_place_is_never_guessed() {
        let all = [plugged("DP-1", ANOTHER, false), plugged("DP-2", ITS_OWN, true)];
        let name = |all: &[Plugged], edid| headsets_place(all, edid).map(|place| place.name.clone());
        assert_eq!(name(&all, Some(ITS_OWN)).as_deref(), Some("DP-2"));
        assert_eq!(name(&all, None).as_deref(), Some("DP-2"));
        assert_eq!(name(&all[..1], None), None, "a monitor is no headset");
        assert_eq!(name(&all[..1], Some(ITS_OWN)), None);
        // Its driver names another identification than the display has.
        assert_eq!(name(&all[1..], Some(EdidId { vendor: 9, product: 9 })).as_deref(), Some("DP-2"));
        let two = [plugged("DP-1", ITS_OWN, true), plugged("DP-2", ITS_OWN, true)];
        assert_eq!((name(&two, Some(ITS_OWN)), name(&two, None)), (None, None));
    }

    #[test]
    fn the_desktops_offer_has_to_be_the_headsets() {
        let offer = |name: &str, id, minor| Offer { name: name.into(), id, card: card(minor) };
        let offers = [offer("DP-1", Some(77), 0), offer("DP-1", Some(77), 1), offer("DP-2", Some(80), 1)];
        assert_eq!(headsets_offer(&offers, Some(&place("DP-1", Some(77), 1))), Some(1), "both cards have such a connector");
        assert_eq!(headsets_offer(&offers, Some(&place("dp-2", None, 1))), Some(2), "an older kernel tells no number");
        assert_eq!(headsets_offer(&offers, Some(&place("DP-3", Some(81), 1))), None);
        assert_eq!(headsets_offer(&offers[2..], Some(&place("DP-3", Some(81), 1))), None, "it is known to be another one");
        // Without a place there must be no choice.
        assert_eq!(headsets_offer(&offers, None), None);
        assert_eq!(headsets_offer(&offers[2..], None), Some(0));
        assert_eq!(headsets_offer(&[], None), None);
    }

    #[test]
    fn an_output_of_the_desktop_is_never_taken() {
        let output = |id, edid, non_desktop, crtc| Output { id, connected: true, edid, non_desktop, crtc, ..Default::default() };
        let monitor = output(1, Some(ANOTHER), false, 60);
        let headset = output(2, Some(ITS_OWN), true, 0);
        let all = [monitor.clone(), headset.clone()];
        assert_eq!(headsets_output(&all, Some(ITS_OWN), None), Some(1));
        assert_eq!(headsets_output(&all, None, None), Some(1));
        // It is part of the desktop: a window covers it.
        let extended = [monitor.clone(), output(2, Some(ITS_OWN), false, 61)];
        assert_eq!(headsets_output(&extended, Some(ITS_OWN), None), None);
        // A monitor that is switched off isn't the headset.
        let off = [output(1, Some(ANOTHER), false, 0)];
        assert_eq!((headsets_output(&off, Some(ITS_OWN), None), headsets_output(&off, None, None)), (None, None));
        // Another headset beside it.
        let other = output(3, Some(ANOTHER), true, 0);
        assert_eq!(headsets_output(&[headset.clone(), other.clone()], Some(ITS_OWN), None), Some(0));
        assert_eq!(headsets_output(&[other], Some(ITS_OWN), None), None);
        assert_eq!(headsets_output(&[output(3, None, true, 0)], Some(ITS_OWN), None), Some(0));
        // Two of the same kind: the kernel's number tells them apart.
        let twins = [Output { connector: Some(5), ..headset.clone() }, Output { connector: Some(6), ..headset }];
        assert_eq!(headsets_output(&twins, Some(ITS_OWN), None), None);
        assert_eq!(headsets_output(&twins, Some(ITS_OWN), Some(&place("DP-2", Some(6), 1))), Some(1));
    }

    #[test]
    fn what_scans_the_desktop_out_goes_on_doing_so() {
        let output = Output { crtcs: vec![60, 61, 62], ..Default::default() };
        assert_eq!(free_crtc(&output, &[60, 62]), Some(61));
        assert_eq!(free_crtc(&output, &[62, 61, 60]), None);
    }

    #[test]
    fn the_mode_and_the_plane_fit_the_panel() {
        let mode = |size, hz| Mode { size, hz };
        let modes = [mode([2160, 1200], 89.53), mode([2160, 1200], 60.0), mode([1920, 1080], 90.0), mode([2160, 1200], 0.0)];
        assert_eq!(best_mode(&modes, [2160, 1200], 90.0), Some(0));
        assert_eq!(best_mode(&modes, [2160, 1200], 72.0), Some(1));
        assert_eq!(best_mode(&modes, [2880, 1600], 90.0), None);
        let plane = |fits, elsewhere, level| Plane { fits, elsewhere, level };
        assert_eq!(best_plane(&[plane(true, true, 0), plane(false, false, 0), plane(true, false, 2), plane(true, false, 1)]), Some(3));
        assert_eq!(best_plane(&[plane(true, true, 0)]), None);
    }

    #[test]
    fn a_display_is_taken_from_the_driver_only_when_there_is_no_doubt() {
        let (panel, monitor) = ([2160, 1200], [1920, 1080]);
        assert_eq!(drivers_display(&[(monitor, true), (panel, false)], panel), Some(1));
        assert_eq!(drivers_display(&[(panel, true)], panel), None, "the desktop has it");
        assert_eq!(drivers_display(&[(panel, false), (panel, false)], panel), None);
        assert_eq!(drivers_display(&[(monitor, false)], panel), None);
        assert_eq!(ways_through_x11(Vendor::Nvidia), [Through::Driver, Through::Lease]);
        assert_eq!(ways_through_x11(Vendor::Amd)[0], Through::Lease);
    }

    #[test]
    fn the_identification_is_read_as_openvr_counts_it() {
        let mut edid = [0; 128];
        edid[8..12].copy_from_slice(&[0x22, 0xD2, 0x01, 0xAA]);
        assert_eq!(identification(&edid), Some(EdidId { vendor: 0xD222, product: 0xAA01 }));
        assert_eq!(identification(&edid[..9]), None);
    }
}
