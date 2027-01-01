//! What is at the connectors of the graphics cards, from `/sys/class/drm`.
//!
//! Linux knows headsets' displays by their identification data and marks them
//! `non-desktop`. The desktop then leaves them alone, and a program can borrow
//! one from it (a "DRM lease"). The mark itself isn't in `/sys`, only what
//! follows from it: such a display is connected and nobody uses it. So a
//! headset's display is told by the same data that the kernel goes by, and
//! counts as kept for headsets whether it's in use or not. When it is in use,
//! that is mostly because OpenVRX shows its picture there.
//!
//! The mark could be asked of the graphics card itself. But whoever opens a
//! card while no desktop has it (while the user changes to another one, for
//! example) becomes its master and keeps the desktop out, so it's left alone.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use openvrx_core::display::EdidId;
use openvrx_core::hardware::{HardwareItem, PanelState};

use super::{target_name, text, Tree};
use crate::edid::{self, Edid};
use crate::panel::{Display, Reach};
use crate::products;

const FOLDER: &str = "class/drm";

/// A display at a connector of a graphics card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connector {
    /// The connector's name, `DP-1`, as the desktop's tools show it. With
    /// several cards the names can be there twice.
    pub name: String,
    /// The number the graphics card's driver uses for it (a DRM object id), for
    /// `vkGetDrmDisplayEXT`. Older kernels don't tell it here; then
    /// it has to be found by the name.
    pub id: Option<u32>,
    /// Maker and product, as OpenVR counts them.
    pub edid: EdidId,
    /// The serial number in the display's data. 0 when there is none.
    pub serial: u32,
    /// The serial number that is written out in the data, if there is one.
    pub serial_text: Option<String>,
    /// What the display calls itself.
    pub model: Option<String>,
    /// It's a headset's: its data say so, or it's in the list of known ones.
    pub headset: bool,
    /// Some program shows a picture on it now.
    pub in_use: bool,
    /// The graphics card it's at.
    pub card: Card,
}

/// A graphics card.
///
/// Its Vulkan device UUID can't be known without Vulkan. The device to take is
/// the one whose `VkPhysicalDeviceDrmPropertiesEXT` has the numbers of `node`
/// as the primary or those of `render_node` as the render node, or whose
/// `VkPhysicalDevicePCIBusInfoPropertiesEXT` is `pci`; its
/// `VkPhysicalDeviceIDProperties` then has the UUID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// The kernel's name, `card1`. It can be another one after the next start.
    pub name: String,
    /// The node that displays are controlled through, `/dev/dri/card1`.
    pub node: PathBuf,
    /// Its number.
    pub node_number: Option<DeviceNumber>,
    /// The node for drawing only, `/dev/dri/renderD128`.
    pub render_node: Option<PathBuf>,
    /// Its number.
    pub render_node_number: Option<DeviceNumber>,
    /// Where the card is, if it's on a PCI bus.
    pub pci: Option<PciAddress>,
    /// The kernel's driver, `amdgpu`.
    pub driver: Option<String>,
}

/// The two halves of a device node's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceNumber {
    pub major: u32,
    pub minor: u32,
}

/// The place of a card on the PCI bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciAddress {
    pub domain: u32,
    pub bus: u32,
    pub device: u32,
    pub function: u32,
}

impl PciAddress {
    /// From the kernel's name, `0000:01:00.0`.
    fn read(name: &str) -> Option<Self> {
        let number = |text: &str| u32::from_str_radix(text, 16).ok();
        let (rest, function) = name.split_once('.')?;
        let mut parts = rest.split(':');
        let (domain, bus, device) = (number(parts.next()?)?, number(parts.next()?)?, number(parts.next()?)?);
        let address = Self { domain, bus, device, function: number(function)? };
        parts.next().is_none().then_some(address)
    }
}

/// Why a headset's connector isn't known.
#[derive(Debug, thiserror::Error)]
pub enum ConnectorError {
    /// The kernel's files can't be read.
    #[error("Linux can't list the displays: {0}")]
    Unknown(#[from] io::Error),
    /// The display wasn't found when the hardware was looked at.
    #[error("the display of the {0} isn't connected, or it isn't known which one it is")]
    NoDisplay(String),
    /// It has been unplugged since.
    #[error("no display {0} is connected to a graphics card of this PC")]
    Gone(EdidId),
    /// Several displays call themselves the same.
    #[error("more than one display calls itself {0}: at {1}")]
    Several(EdidId, String),
}

/// Every display that is connected to a graphics card of this PC, headsets'
/// and others. Reads what the kernel knows already, which takes a millisecond.
pub fn connectors() -> io::Result<Vec<Connector>> {
    all(&Tree::default())
}

/// Where the display of a headset is connected.
pub fn connector_of(headset: &HardwareItem) -> Result<Connector, ConnectorError> {
    of(&Tree::default(), headset)
}

/// Where the display that calls itself this is connected, for example the one
/// that a headset's driver names.
pub fn connector_with(edid: EdidId) -> Result<Connector, ConnectorError> {
    with(&Tree::default(), edid, None)
}

pub(super) fn of(tree: &Tree, headset: &HardwareItem) -> Result<Connector, ConnectorError> {
    let (PanelState::Reserved { target }, Some(edid)) = (&headset.panel, headset.display) else {
        return Err(ConnectorError::NoDisplay(headset.name.clone()));
    };
    with(tree, edid, Some(*target).filter(|&id| id != NO_ID))
}

/// `id` tells displays apart that call themselves the same.
fn with(tree: &Tree, edid: EdidId, id: Option<u32>) -> Result<Connector, ConnectorError> {
    let mut found = all(tree)?;
    found.retain(|connector| connector.edid == edid);
    if id.is_some() && found.len() > 1 {
        found.retain(|connector| connector.id == id);
    }
    if found.len() > 1 {
        let places: Vec<String> = found.iter().map(|it| format!("{} of {}", it.name, it.card.name)).collect();
        return Err(ConnectorError::Several(edid, places.join(" and ")));
    }
    found.pop().ok_or(ConnectorError::Gone(edid))
}

/// Stands for a connector's number in [`Reach::Reserved`] when the kernel
/// doesn't tell it. No DRM object has this one.
const NO_ID: u32 = 0;

/// The displays of headsets. Monitors are left out: a headset never gets one,
/// and what happens to them is no reason to look at the hardware again.
pub(super) fn list(tree: &Tree) -> io::Result<Vec<Display>> {
    let mut displays = Vec::new();
    for (name, folder) in connected(tree)? {
        let Some(edid) = read_edid(&name, &folder).and_then(|data| Edid::parse(&data)) else { continue };
        if is_headsets(&edid) {
            displays.push(Display {
                id: Some(edid.id),
                alias: None,
                container: edid.container,
                headset: edid.headset,
                reach: Reach::Reserved { target: id(&folder).unwrap_or(NO_ID) },
            });
        }
    }
    Ok(displays)
}

fn is_headsets(edid: &Edid) -> bool {
    edid.headset || products::all().any(|product| product.has_panel(edid.id))
}

/// The connectors with something plugged in, `card1-DP-1`, and their folders.
/// The kernel notices by itself when a cable comes or goes; reading this
/// doesn't make it look, which could make monitors flicker.
fn connected(tree: &Tree) -> io::Result<Vec<(String, PathBuf)>> {
    let names = tree.names(FOLDER)?.into_iter().filter(|name| name.starts_with("card") && name.contains('-'));
    let with_folder = names.map(|name| (name.clone(), tree.sys.join(FOLDER).join(name)));
    Ok(with_folder.filter(|(_, folder)| text(&folder.join("status")).as_deref() == Some("connected")).collect())
}

fn read_edid(name: &str, folder: &Path) -> Option<Vec<u8>> {
    let data = fs::read(folder.join("edid"));
    let data = data.inspect_err(|error| tracing::debug!(%error, name, "a display's identification data can't be read")).ok()?;
    if data.is_empty() {
        tracing::debug!(name, "a display is connected, but the graphics driver has no identification data of it");
    }
    Some(data)
}

fn id(folder: &Path) -> Option<u32> {
    text(&folder.join("connector_id"))?.parse().ok()
}

pub(super) fn all(tree: &Tree) -> io::Result<Vec<Connector>> {
    let mut connectors = Vec::new();
    for (name, folder) in connected(tree)? {
        let Some(data) = read_edid(&name, &folder) else { continue };
        let Some(edid) = Edid::parse(&data) else { continue };
        let Some((card, connector)) = name.split_once('-') else { continue };
        let unit = edid::unit(&data);
        connectors.push(Connector {
            name: connector.to_owned(),
            id: id(&folder),
            edid: edid.id,
            serial: unit.serial,
            serial_text: unit.serial_text,
            model: unit.model,
            headset: is_headsets(&edid),
            in_use: text(&folder.join("enabled")).as_deref() == Some("enabled"),
            card: read_card(tree, card),
        });
    }
    Ok(connectors)
}

fn read_card(tree: &Tree, name: &str) -> Card {
    let folder = tree.sys.join(FOLDER);
    let device = folder.join(name).join("device");
    let nodes = fs::read_dir(device.join("drm")).into_iter().flatten().flatten();
    let render = nodes.filter_map(|entry| entry.file_name().into_string().ok()).find(|name| name.starts_with("renderD"));
    let number = |node: &str| {
        let numbers = text(&folder.join(node).join("dev"))?;
        let (major, minor) = numbers.split_once(':')?;
        Some(DeviceNumber { major: major.parse().ok()?, minor: minor.parse().ok()? })
    };
    Card {
        node: tree.dev.join("dri").join(name),
        node_number: number(name),
        render_node_number: render.as_deref().and_then(number),
        render_node: render.map(|render| tree.dev.join("dri").join(render)),
        pci: target_name(&device).and_then(|name| PciAddress::read(&name)),
        driver: target_name(&device.join("driver")),
        name: name.to_owned(),
    }
}

/// Whether a card runs with NVIDIA's own driver and shows no connectors at
/// all. The driver only does with its option `modeset=1`. The option itself
/// can only be read by the administrator.
pub(super) fn nvidia_shows_nothing(tree: &Tree) -> bool {
    let drm = tree.names(FOLDER).unwrap_or_default();
    let cards = drm.iter().filter(|name| name.starts_with("card") && !name.contains('-'));
    let of_nvidia: BTreeSet<&String> = cards.filter(|card| read_card(tree, card).driver.as_deref() == Some("nvidia")).collect();
    let is_there = tree.names("bus/pci/drivers/nvidia").unwrap_or_default().iter().any(|name| PciAddress::read(name).is_some());
    is_there && !drm.iter().any(|name| name.split_once('-').is_some_and(|(card, _)| of_nvidia.iter().any(|&nvidia| nvidia == card)))
}

/// Writes down what is at the connectors, for whoever has to find out why a
/// headset stays dark.
#[derive(Debug, Default)]
pub(super) struct Log {
    told: Option<Vec<String>>,
}

impl Log {
    pub fn tell(&mut self, tree: &Tree) {
        // The error is told by whoever asks for the list.
        let Ok(connectors) = all(tree) else { return };
        let lines: Vec<String> = connectors.iter().map(describe).collect();
        if self.told.as_ref() == Some(&lines) {
            return;
        }
        for line in &lines {
            tracing::info!("display {line}");
        }
        if lines.is_empty() {
            tracing::info!("no display with identification data is connected to a graphics card");
        }
        if nvidia_shows_nothing(tree) {
            tracing::warn!(
                "NVIDIA's driver shows no connectors, so a headset at that card can't be found. \
                 The kernel option nvidia-drm.modeset=1 changes that, if the card has connectors at all"
            );
        }
        self.told = Some(lines);
    }
}

/// Without the serial number: logs are shown to others.
fn describe(it: &Connector) -> String {
    let model = it.model.as_deref().map(|model| format!(" ({model})")).unwrap_or_default();
    let kind = if it.headset { "a headset's" } else { "a monitor" };
    let used = if it.in_use { "in use" } else { "not in use" };
    let driver = it.card.driver.as_deref().unwrap_or("an unknown driver");
    format!("{}{model} at {} of {} with {driver}: {kind}, {used}", it.edid, it.name, it.card.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_on_the_bus_are_read() {
        assert_eq!(PciAddress::read("0000:0a:00.1"), Some(PciAddress { domain: 0, bus: 10, device: 0, function: 1 }));
        for odd in ["", "0000:01:00", "01:00.0", "0000:01:00:00.0", "platform-gpu.0", "module"] {
            assert_eq!(PciAddress::read(odd), None, "{odd}");
        }
    }
}
