//! Which display belongs to which headset.
//!
//! USB says which headset it is; a display only says where its pictures go.
//! The name a display gives itself can be false: to get direct mode for their
//! Windows Mixed Reality headset, people replace its identification data so
//! that it calls itself a Vive. So the surest sign counts first:
//!
//! 1. The display names its housing, and a headset's USB devices are in that
//!    housing. Nobody else gets this display, whatever it calls itself.
//! 2. It has the name that the headset's display is known to have. But not when
//!    it names a housing and this headset's display is known to name none.
//! 3. For a headset whose display isn't known: it's the one display left that
//!    is a headset's and names no housing.
//!
//! When two headsets could own a display, neither gets it, and the log says so.

use openvrx_core::display::{EdidId, PixelRect};
use openvrx_core::hardware::PanelState;

use crate::ids::ContainerId;
use crate::products::{self, Product};
use crate::scan::DriverDisplay;

/// A display that Windows or a graphics driver knows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Display {
    /// Its name from the factory, as far as that can be known.
    pub id: Option<EdidId>,
    /// The name in data that replaces its own.
    pub alias: Option<EdidId>,
    /// The housing it's in, when it says so.
    pub container: Option<ContainerId>,
    /// It says that it's a headset, or Windows treats it as one.
    pub headset: bool,
    /// How to get pictures onto it.
    pub reach: Reach,
}

/// How to get pictures onto a display.
#[derive(Debug, Clone, PartialEq)]
// Linux only tells of displays that it keeps for headsets.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum Reach {
    /// It's a part of the desktop.
    Desktop { monitor: String, bounds: PixelRect, refresh_hz: f32 },
    /// It only repeats what is on a monitor. Whoever draws there covers both.
    Copy { monitor: String },
    /// Connected, but Windows doesn't use it.
    Off,
    /// Windows keeps the desktop off it.
    Reserved { target: u32 },
    /// Only this maker's graphics driver knows it.
    Hidden { vendor: &'static str },
}

impl Display {
    /// What to tell about it.
    pub fn state(&self) -> PanelState {
        match &self.reach {
            Reach::Desktop { monitor, bounds, refresh_hz } => {
                PanelState::Desktop { monitor: monitor.clone(), bounds: *bounds, refresh_hz: *refresh_hz }
            }
            Reach::Reserved { target } => PanelState::Reserved { target: *target },
            Reach::Hidden { vendor } => PanelState::DirectMode { vendor: (*vendor).to_owned() },
            // There is no state of its own for these. The words for a missing
            // display mention both.
            Reach::Off | Reach::Copy { .. } => PanelState::Missing,
        }
    }

    fn describe(&self) -> String {
        let name = self.id.map_or_else(|| "a display without a name".to_owned(), |id| id.to_string());
        match &self.reach {
            Reach::Desktop { monitor, .. } => format!("{name} ({monitor})"),
            Reach::Copy { monitor } => format!("{name} (repeats {monitor})"),
            Reach::Off => format!("{name} (not in use)"),
            Reach::Reserved { target } => format!("{name} (kept off the desktop, target {target})"),
            Reach::Hidden { vendor } => format!("{name} (hidden by {vendor})"),
        }
    }
}

/// The displays in a graphics driver's list that Windows doesn't have.
pub(crate) fn hidden(list: &[DriverDisplay], windows: &[Display]) -> Vec<Display> {
    let mut visible: Vec<&Display> = windows.iter().collect();
    let mut hidden = Vec::new();
    for &(edid, vendor) in list {
        // Two displays can have the same name, so each of Windows' accounts for one.
        // The housing has to agree: a headset that only calls itself a Vive must
        // not stand in for a Vive that is hidden.
        let same = |display: &&Display| (display.id == Some(edid.id) || display.alias == Some(edid.id)) && display.container == edid.container;
        match visible.iter().position(same) {
            Some(known) => {
                visible.swap_remove(known);
            }
            None => hidden.push(Display {
                id: Some(edid.id),
                alias: None,
                container: edid.container,
                headset: edid.headset,
                reach: Reach::Hidden { vendor },
            }),
        }
    }
    hidden
}

/// A headset that needs its display found.
#[derive(Debug, Clone)]
pub(crate) struct Wish<'a> {
    /// For the log.
    pub name: &'a str,
    /// Its entry in the table.
    pub product: Option<&'static Product>,
    /// The housings of its USB devices.
    pub containers: Vec<ContainerId>,
}

impl Wish<'_> {
    /// Whether the display has the name that this headset's is known to have.
    fn knows(&self, display: &Display) -> bool {
        self.product.is_some_and(|product| display.id.is_some_and(|id| product.has_panel(id)))
    }

    /// Whether the display names a housing although this headset's is known not to.
    ///
    /// For other headsets it only proves something that a display names the
    /// housing they are in. When it names one that isn't on USB, nobody knows
    /// whether these headsets say the same on both cables.
    fn is_refuted_by_housing(&self, display: &Display) -> bool {
        display.container.is_some() && self.product.is_some_and(|product| product.marked == Some(false))
    }

    /// Whether the display is this headset's, going by the name.
    fn has_by_name(&self, display: &Display) -> bool {
        self.knows(display) && !self.is_refuted_by_housing(display)
    }

    /// Whether nothing speaks against the display being this headset's, when
    /// nothing speaks for it either.
    fn could_have(&self, display: &Display) -> bool {
        let unknown = self.product.is_none_or(|product| product.panels.is_empty());
        let for_headsets = display.headset || matches!(display.reach, Reach::Hidden { .. });
        unknown && for_headsets && display.container.is_none() && !display.id.is_some_and(products::is_exactly_known)
    }
}

/// Who got which display.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Assignment {
    /// For every headset the position of its display.
    pub found: Vec<Option<usize>>,
    /// What couldn't be decided, for the log.
    pub doubts: Vec<String>,
}

/// Find the display of every headset.
pub(crate) fn assign(wishes: &[Wish], displays: &[Display]) -> Assignment {
    let mut result = Assignment { found: vec![None; wishes.len()], doubts: Vec::new() };
    // The headset in whose housing each display is.
    let is_in = |wish: &Wish, display: &Display| display.container.is_some_and(|container| wish.containers.contains(&container));
    let owners: Vec<Option<usize>> = displays.iter().map(|display| wishes.iter().position(|wish| is_in(wish, display))).collect();
    for (position, owner) in owners.iter().enumerate() {
        if let Some(owner) = *owner {
            result.found[owner].get_or_insert(position);
        }
    }
    let mut free: Vec<bool> = owners.iter().map(Option::is_none).collect();
    let signs: [fn(&Wish, &Display) -> bool; 2] = [|wish, display| wish.has_by_name(display), |wish, display| wish.could_have(display)];
    for suits in signs {
        let open: Vec<Vec<usize>> = (wishes.iter().enumerate())
            .map(|(i, wish)| match result.found[i] {
                Some(_) => Vec::new(),
                None => (0..displays.len()).filter(|&d| free[d] && suits(wish, &displays[d])).collect(),
            })
            .collect();
        settle(wishes, displays, &open, &mut result);
        for &taken in result.found.iter().flatten() {
            free[taken] = false;
        }
    }
    for (wish, _) in wishes.iter().zip(&result.found).filter(|(_, found)| found.is_none()) {
        for (display, owner) in displays.iter().zip(&owners).filter(|(display, _)| wish.knows(display)) {
            let housing = match owner {
                Some(owner) => format!("in the {}", wishes[*owner].name),
                None if wish.is_refuted_by_housing(display) => "in another housing".to_owned(),
                None => continue,
            };
            result.doubts.push(format!("{} looks like the display of the {}, but says it's {housing}", display.describe(), wish.name));
        }
    }
    result
}

/// Give out the displays where there is no doubt. `open` has the displays that
/// each headset could own.
fn settle(wishes: &[Wish], displays: &[Display], open: &[Vec<usize>], result: &mut Assignment) {
    for (i, mine) in open.iter().enumerate() {
        let Some(&first) = mine.first() else { continue };
        let rivals: Vec<usize> = (0..open.len()).filter(|&other| open[other].iter().any(|display| mine.contains(display))).collect();
        // Two Vives whose displays are both hidden by the same driver: it isn't
        // known which is whose, but what there is to say about them is the same.
        let alike = mine.iter().all(|&d| matches!(displays[d].reach, Reach::Hidden { .. }) && displays[d].reach == displays[first].reach);
        if (mine.len(), rivals.len()) == (1, 1) || alike && mine.len() >= rivals.len() {
            let turn = rivals.iter().position(|&rival| rival == i).unwrap_or(0);
            result.found[i] = Some(mine[turn]);
            continue;
        }
        let names: Vec<&str> = rivals.iter().map(|&rival| wishes[rival].name).collect();
        let choice: Vec<String> = mine.iter().map(|&d| displays[d].describe()).collect();
        result.doubts.push(format!("can't tell which display is whose: {} could belong to {}", choice.join(" and "), names.join(" and ")));
    }
    result.doubts.dedup();
}

#[cfg(test)]
mod tests;
