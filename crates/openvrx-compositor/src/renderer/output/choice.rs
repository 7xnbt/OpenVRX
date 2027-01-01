//! Which way leads to the headset's panel, and on which graphics card the
//! compositor has to draw for it.
//!
//! A headset's display that is plugged into a graphics card is reached in one
//! of three ways, whoever made the card.  They are tried in this order:
//!
//! 1. Windows keeps it for headsets ([`super::reserved`]): Windows' own
//!    interface, which every graphics driver for Windows 10 and later
//!    supports.  It is how a headset is reached on AMD's and Intel's cards,
//!    and on NVIDIA's while their direct mode is off.
//! 2. NVIDIA's driver hides it for its direct mode ([`super::nvidia_direct`]).
//!    AMD's driver hides it the same way for SteamVR, but AMD doesn't document
//!    how a program draws on it then, so OpenVRX can't.
//! 3. It is a monitor of the desktop, which SteamVR calls extended mode
//!    ([`super::monitor`]): a window without a frame covers it.
//!
//! The first way that finds the panel opens it.  A way that can't look, or
//! finds the panel but can't use it, doesn't stop the others; when none of
//! them opens it, the first problem is the one the user hears of.

use super::Refused;
#[cfg(windows)]
use crate::gpu::{Card, Vendor};

/// One way to the panel: its name for the log, and an attempt that says
/// `Ok(None)` when the panel isn't there.
pub(super) type Way<'a, T> = (&'static str, Box<dyn FnOnce() -> Result<Option<T>, Refused> + 'a>);

/// Try the ways in order until one opens the panel.  `nothing` says what is
/// wrong when no way found it.
pub(super) fn first_that_opens<T>(ways: Vec<Way<'_, T>>, nothing: impl FnOnce() -> Refused) -> Result<T, Refused> {
    let mut first: Option<Refused> = None;
    for (way, attempt) in ways {
        match attempt() {
            Ok(Some(opened)) => return Ok(opened),
            Ok(None) => tracing::debug!("the headset's panel isn't reached through {way}"),
            Err(refused) => {
                // Repeated at every attempt; the workshop logs the problem
                // that counts once.
                tracing::debug!("the headset's panel can't be used through {way}: {}", refused.problem);
                // One way that may work later is worth another try.
                let retry = refused.retry;
                first.get_or_insert(refused).retry |= retry;
            }
        }
    }
    Err(first.unwrap_or_else(nothing))
}

/// Where the headset's panel was seen.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seen {
    /// Windows keeps it for headsets; it is connected to the card with this
    /// LUID.
    Reserved(u64),
    /// NVIDIA's driver keeps it.
    NvidiaDirect,
    /// It is a monitor of the desktop, connected to the card with this LUID.
    Monitor(u64),
    /// Nowhere: its driver takes the pictures, on the card with this LUID.
    Driver(u64),
}

/// The card the compositor should draw on instead of `current`, if any.
///
/// Programs draw on the compositor's card, so it should be the one the
/// headset is connected to.  For Windows' interface and NVIDIA's direct mode
/// it must be.  For a monitor Windows copies the picture to the other card,
/// which costs time, but drawing on a slower card costs more: the processor's
/// graphics of a laptop can have the connector the headset is in.
#[cfg(windows)]
pub(super) fn card_to_use<'a>(current: &Card, seen: Seen, cards: &'a [Card]) -> Option<&'a Card> {
    let other = |luid: u64| cards.iter().find(|card| card.luid == luid && luid != current.luid);
    match seen {
        Seen::Reserved(luid) | Seen::Driver(luid) => other(luid),
        Seen::NvidiaDirect if current.vendor == Vendor::Nvidia => None,
        // Which of several of NVIDIA's cards it is, their driver isn't asked.
        Seen::NvidiaDirect => {
            let mut theirs = cards.iter().filter(|card| card.vendor == Vendor::Nvidia && !card.made_up);
            theirs.next().filter(|_| theirs.next().is_none())
        }
        Seen::Monitor(luid) => other(luid).filter(|card| card.memory >= current.memory),
    }
}

/// The same when `current` may be the processor, which draws only while no card
/// works: Microsoft's software renderer isn't among `cards`.  Every one of them
/// is better, also when nobody knows where the headset is connected.
#[cfg(windows)]
pub(super) fn card_instead_of<'a>(current: &Card, seen: Option<Seen>, cards: &'a [Card]) -> Option<&'a Card> {
    let known = cards.iter().any(|card| card.luid == current.luid);
    let fastest = || cards.iter().filter(|card| !card.made_up).max_by_key(|card| card.memory).filter(|_| !known);
    seen.and_then(|seen| card_to_use(current, seen, cards)).or_else(fastest)
}

/// What to tell the user when no way finds the panel.  `vendors` are the
/// makers of this PC's graphics cards.
///
/// SteamVR hides headsets through NVIDIA's and AMD's drivers.  Those of other
/// makers can't do that, so there only the cable is left.
#[cfg(windows)]
pub(super) fn not_found(headset: &str, vendors: &[Vendor]) -> Refused {
    const RUNS: &str = "Programs run, and the VR View shows what they draw.";
    let has = |vendor: Vendor| vendors.contains(&vendor);
    let missing = format!("Windows doesn't show the display of the {headset}, so nothing can be drawn on it.");
    let hidden = match (has(Vendor::Nvidia), has(Vendor::Amd)) {
        (false, true) => "AMD's graphics driver keeps it for SteamVR's \"direct mode\", which OpenVRX can't use on AMD's cards",
        (false, false) if !vendors.is_empty() => {
            return Refused::for_now(format!(
                "{missing} Check that the headset has power and that its video cable is plugged into this PC's graphics card. {RUNS}"
            ))
        }
        _ => "the graphics driver keeps it for its \"direct mode\" in a way OpenVRX can't use",
    };
    Refused::for_now(format!(
        "{missing} Either its video cable isn't connected, or {hidden}. To free it, quit OpenVRX, because SteamVR can't start while it is open. \
         In SteamVR's Settings turn on \"Advanced Settings\", choose \"Developer\" and press \"Disable Direct Mode\". Then close SteamVR and open \
         OpenVRX again. SteamVR may switch it back on by itself later. {RUNS}"
    ))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[cfg(windows)]
    const GB: u64 = 1 << 30;

    #[cfg(windows)]
    fn card(luid: u64, vendor: Vendor, memory: u64) -> Card {
        Card { luid, name: format!("card {luid}"), vendor, memory, made_up: false }
    }

    /// The same card again, as Windows lists it for made-up monitors.
    #[cfg(windows)]
    fn again(luid: u64, card: &Card) -> Card {
        Card { luid, made_up: true, ..card.clone() }
    }

    /// Ways that answer as given, and the order in which they were asked.
    fn ways<'a>(answers: &[Result<Option<&'static str>, Refused>], asked: &'a RefCell<Vec<usize>>) -> Vec<Way<'a, &'static str>> {
        let names = ["Windows' interface for headsets", "NVIDIA's direct mode", "the desktop"];
        answers
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, answer)| {
                let attempt = move || {
                    asked.borrow_mut().push(i);
                    answer
                };
                (names[i], Box::new(attempt) as Box<dyn FnOnce() -> _>)
            })
            .collect()
    }

    fn nothing() -> Refused {
        Refused::for_now("nothing")
    }

    #[test]
    fn the_first_way_that_finds_the_panel_opens_it() {
        let asked = RefCell::new(Vec::new());
        // A Vive in NVIDIA's direct mode: Windows doesn't keep it.
        assert_eq!(first_that_opens(ways(&[Ok(None), Ok(Some("nvidia")), Ok(Some("desktop"))], &asked), nothing), Ok("nvidia"));
        assert_eq!(*asked.borrow(), [0, 1], "nothing is tried after the way that works");
        // A headset that Windows keeps on an AMD or Intel card.
        assert_eq!(first_that_opens(ways(&[Ok(Some("reserved")), Ok(None), Ok(None)], &RefCell::default()), nothing), Ok("reserved"));
        // Without NVIDIA's driver its way finds nothing, and the headset is a
        // monitor: extended mode.
        assert_eq!(first_that_opens(ways(&[Ok(None), Ok(None), Ok(Some("desktop"))], &RefCell::default()), nothing), Ok("desktop"));
    }

    #[test]
    fn a_way_that_fails_does_not_stop_the_others() {
        // Windows without the interface for headsets, or NVIDIA's driver that
        // can't list its displays: the monitor is used all the same.
        let failed = Err(Refused::for_now("can't look"));
        assert_eq!(first_that_opens(ways(&[failed.clone(), Ok(None), Ok(Some("desktop"))], &RefCell::default()), nothing), Ok("desktop"));
        assert_eq!(first_that_opens(ways(&[Ok(None), failed, Ok(Some("desktop"))], &RefCell::default()), nothing), Ok("desktop"));
    }

    #[test]
    fn the_first_problem_is_told_when_nothing_works() {
        let asked = RefCell::new(Vec::new());
        let busy = Err(Refused::for_now("SteamVR has it"));
        let gone = Err(Refused::for_good("no mode"));
        assert_eq!(first_that_opens(ways(&[Ok(None), busy, gone], &asked), nothing), Err(Refused::for_now("SteamVR has it")));
        assert_eq!(*asked.borrow(), [0, 1, 2]);
        // A later way may work after all, so it is tried again.
        let (gone, busy) = (Err(Refused::for_good("no mode")), Err(Refused::for_now("SteamVR has it")));
        assert_eq!(first_that_opens(ways(&[gone.clone(), busy, Ok(None)], &RefCell::default()), nothing), Err(Refused::for_now("no mode")));
        assert_eq!(first_that_opens(ways(&[gone.clone(), gone, Ok(None)], &RefCell::default()), nothing), Err(Refused::for_good("no mode")));
        // No way saw the panel at all.
        assert_eq!(first_that_opens(ways(&[Ok(None), Ok(None), Ok(None)], &RefCell::default()), nothing), Err(nothing()));
    }

    #[test]
    #[cfg(windows)]
    fn the_compositor_moves_to_the_card_windows_keeps_the_panel_on() {
        let (intel, amd) = (card(1, Vendor::Intel, 0), card(2, Vendor::Amd, 8 * GB));
        let cards = [intel.clone(), amd.clone()];
        assert_eq!(card_to_use(&intel, Seen::Reserved(2), &cards), Some(&amd));
        // Also to a slower one: Windows hands the display to no other.
        assert_eq!(card_to_use(&amd, Seen::Reserved(1), &cards), Some(&intel));
        assert_eq!(card_to_use(&amd, Seen::Reserved(2), &cards), None);
        // A card that isn't there any more.
        assert_eq!(card_to_use(&amd, Seen::Reserved(9), &cards), None);
        // A driver's word counts just as much.
        assert_eq!(card_to_use(&amd, Seen::Driver(1), &cards), Some(&intel));
        assert_eq!(card_to_use(&amd, Seen::Driver(2), &cards), None);
    }

    #[test]
    #[cfg(windows)]
    fn nvidias_direct_mode_needs_one_of_nvidias_cards() {
        let (intel, nvidia) = (card(1, Vendor::Intel, 0), card(2, Vendor::Nvidia, 8 * GB));
        // As it is on the PC it was tried on: nothing changes.
        assert_eq!(card_to_use(&nvidia, Seen::NvidiaDirect, std::slice::from_ref(&nvidia)), None);
        assert_eq!(card_to_use(&nvidia, Seen::NvidiaDirect, &[intel.clone(), nvidia.clone()]), None);
        // A laptop that started on the processor's graphics.
        assert_eq!(card_to_use(&intel, Seen::NvidiaDirect, &[intel.clone(), nvidia.clone()]), Some(&nvidia));
        // Two of NVIDIA's cards: nobody knows which.
        let second = card(3, Vendor::Nvidia, 8 * GB);
        assert_eq!(card_to_use(&intel, Seen::NvidiaDirect, &[intel.clone(), nvidia.clone(), second]), None);
        // One that is listed twice, because a program makes up monitors.
        let twice = [intel.clone(), nvidia.clone(), again(3, &nvidia)];
        assert_eq!(card_to_use(&intel, Seen::NvidiaDirect, &twice), Some(&nvidia));
    }

    #[test]
    #[cfg(windows)]
    fn a_monitor_is_drawn_for_on_its_card_unless_that_is_slower() {
        let (intel, amd, nvidia) = (card(1, Vendor::Intel, 128 << 20), card(2, Vendor::Amd, 16 * GB), card(3, Vendor::Nvidia, 8 * GB));
        let cards = [intel.clone(), amd.clone(), nvidia.clone()];
        assert_eq!(card_to_use(&intel, Seen::Monitor(2), &cards), Some(&amd));
        assert_eq!(card_to_use(&nvidia, Seen::Monitor(2), &cards), Some(&amd));
        // A laptop whose connector is on the processor's graphics: the fast
        // card draws, and Windows copies.
        assert_eq!(card_to_use(&amd, Seen::Monitor(1), &cards), None);
        assert_eq!(card_to_use(&amd, Seen::Monitor(3), &cards), None);
        assert_eq!(card_to_use(&amd, Seen::Monitor(2), &cards), None);
    }

    #[test]
    #[cfg(windows)]
    fn every_card_is_better_than_the_processor() {
        let software = card(9, Vendor::Other(0x1414), 0);
        let (intel, nvidia) = (card(1, Vendor::Intel, 128 << 20), card(2, Vendor::Nvidia, 8 * GB));
        let cards = [intel.clone(), nvidia.clone()];
        // The one the panel is on, or else the fastest.
        assert_eq!(card_instead_of(&software, Some(Seen::Reserved(1)), &cards), Some(&intel));
        assert_eq!(card_instead_of(&software, Some(Seen::Monitor(1)), &cards), Some(&intel));
        assert_eq!(card_instead_of(&software, Some(Seen::NvidiaDirect), &cards), Some(&nvidia));
        assert_eq!(card_instead_of(&software, None, &cards), Some(&nvidia));
        assert_eq!(card_instead_of(&software, None, &[]), None);
        // The card itself, not its entry for made-up monitors.
        assert_eq!(card_instead_of(&software, None, &[intel.clone(), nvidia.clone(), again(3, &nvidia)]), Some(&nvidia));
        // A card stays until the panel is seen on another one.
        assert_eq!(card_instead_of(&intel, None, &cards), None);
        assert_eq!(card_instead_of(&intel, Some(Seen::Reserved(1)), &cards), None);
        assert_eq!(card_instead_of(&intel, Some(Seen::Reserved(2)), &cards), Some(&nvidia));
    }

    #[test]
    #[cfg(windows)]
    fn the_words_fit_the_graphics_cards() {
        let text = |vendors: &[Vendor]| not_found("Vive", vendors).problem;
        let amd = text(&[Vendor::Amd]);
        assert!(amd.contains("AMD's graphics driver") && amd.contains("Disable Direct Mode"), "{amd}");
        // SteamVR can't start as long as OpenVRX runs.
        assert!(amd.contains("quit OpenVRX") && amd.contains("Advanced Settings"), "{amd}");
        assert!(text(&[Vendor::Intel, Vendor::Amd]).contains("AMD's graphics driver"));
        // Nobody's driver but theirs has a direct mode.
        for vendors in [&[Vendor::Intel][..], &[Vendor::Other(0x5143)]] {
            let said = text(vendors);
            assert!(!said.contains("irect") && said.contains("video cable") && said.contains("Vive"), "{said}");
        }
        for vendors in [&[Vendor::Nvidia][..], &[Vendor::Amd, Vendor::Nvidia], &[]] {
            let said = text(vendors);
            assert!(!said.contains("AMD") && said.contains("Disable Direct Mode") && said.contains("Vive"), "{said}");
        }
        assert!(not_found("Vive", &[]).retry);
    }
}
