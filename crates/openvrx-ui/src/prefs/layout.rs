//! What the status window shows, and where else its background is used.

use openvrx_core::device::DeviceClass;
use serde::{Deserialize, Serialize};

/// The kinds of devices the status window can order and hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Headset,
    Controllers,
    BaseStations,
    Trackers,
    /// Everything else, such as accessories and virtual displays.
    Other,
}

impl DeviceKind {
    /// Every kind, in the order of SteamVR's status window.
    pub const ALL: [DeviceKind; 5] =
        [DeviceKind::Headset, DeviceKind::Controllers, DeviceKind::BaseStations, DeviceKind::Trackers, DeviceKind::Other];

    pub fn of(class: DeviceClass) -> DeviceKind {
        match class {
            DeviceClass::HeadMountedDisplay => DeviceKind::Headset,
            DeviceClass::Controller => DeviceKind::Controllers,
            DeviceClass::TrackingReference => DeviceKind::BaseStations,
            DeviceClass::GenericTracker => DeviceKind::Trackers,
            _ => DeviceKind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Headset => "Headset",
            DeviceKind::Controllers => "Controllers",
            DeviceKind::BaseStations => "Base stations",
            DeviceKind::Trackers => "Trackers",
            DeviceKind::Other => "Other devices",
        }
    }
}

/// What the status window shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusLayout {
    /// The text next to the logo; empty for "OpenVRX".
    pub title: String,
    /// A bar below each icon that shows how full the device's battery is.
    pub batteries: bool,
    /// The kinds of devices from left to right.
    pub order: Vec<DeviceKind>,
    /// Kinds that have no icon.  What is wrong with such a device still
    /// shows as a message.
    pub hidden: Vec<DeviceKind>,
}

impl Default for StatusLayout {
    fn default() -> Self {
        StatusLayout { title: String::new(), batteries: false, order: DeviceKind::ALL.to_vec(), hidden: Vec::new() }
    }
}

impl StatusLayout {
    /// Longest title in characters; the window is as narrow as its icons.
    pub const TITLE_LEN: usize = 32;

    /// Each kind once, none missing, and a title on one line.
    pub fn sanitize(&mut self) {
        let mut order: Vec<DeviceKind> = Vec::with_capacity(DeviceKind::ALL.len());
        for kind in self.order.iter().copied().chain(DeviceKind::ALL) {
            if !order.contains(&kind) {
                order.push(kind);
            }
        }
        self.order = order;
        let hidden = std::mem::take(&mut self.hidden);
        self.hidden = DeviceKind::ALL.into_iter().filter(|kind| hidden.contains(kind)).collect();
        if self.title.chars().count() > Self::TITLE_LEN || self.title.contains(char::is_control) {
            self.title = self.title.chars().filter(|c| !c.is_control()).take(Self::TITLE_LEN).collect();
        }
    }

    /// The text next to the logo.
    pub fn title(&self) -> &str {
        match self.title.trim() {
            "" => "OpenVRX",
            title => title,
        }
    }

    pub fn shows(&self, kind: DeviceKind) -> bool {
        !self.hidden.contains(&kind)
    }

    /// Show or hide a kind of device.
    pub fn show(&mut self, kind: DeviceKind, shown: bool) {
        self.hidden.retain(|k| *k != kind);
        if !shown {
            self.hidden.push(kind);
        }
        self.sanitize();
    }

    /// Where a kind comes from the left.
    pub fn position(&self, kind: DeviceKind) -> usize {
        self.order.iter().position(|k| *k == kind).unwrap_or(self.order.len())
    }

    /// Move a kind one place to the left (`-1`) or the right (`1`).
    pub fn shift(&mut self, kind: DeviceKind, by: i32) {
        let from = self.position(kind);
        let to = from as i32 + by;
        if from < self.order.len() && (0..self.order.len() as i32).contains(&to) {
            self.order.swap(from, to as usize);
        }
    }
}

/// What else is painted with the status window's background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Surfaces {
    /// The status window's menus and hints.  It was off by default once, under
    /// the name `menus`.  Files and themes from then say so although nobody
    /// chose it, so that name isn't read any more.
    #[serde(rename = "menus_like_window")]
    pub menus: bool,
    /// Notifications.
    pub notifications: bool,
    /// The list of categories in Settings.
    pub sidebar: bool,
}

impl Default for Surfaces {
    fn default() -> Self {
        Surfaces { menus: true, notifications: false, sidebar: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_one_place_whatever_the_file_says() {
        let mut layout = StatusLayout {
            order: vec![DeviceKind::Trackers, DeviceKind::Headset, DeviceKind::Trackers],
            hidden: vec![DeviceKind::Other, DeviceKind::Headset, DeviceKind::Other],
            ..StatusLayout::default()
        };
        layout.sanitize();
        assert_eq!(layout.order[..2], [DeviceKind::Trackers, DeviceKind::Headset]);
        assert_eq!(layout.order.len(), DeviceKind::ALL.len());
        assert_eq!(layout.hidden, [DeviceKind::Headset, DeviceKind::Other]);
        assert!(!layout.shows(DeviceKind::Headset) && layout.shows(DeviceKind::Trackers));
        let mut empty = StatusLayout { order: vec![], ..StatusLayout::default() };
        empty.sanitize();
        assert_eq!(empty, StatusLayout::default());
    }

    #[test]
    fn kinds_move_one_place_and_not_past_the_ends() {
        let mut layout = StatusLayout::default();
        layout.shift(DeviceKind::Headset, -1);
        assert_eq!(layout, StatusLayout::default());
        layout.shift(DeviceKind::Headset, 1);
        assert_eq!(layout.order[..2], [DeviceKind::Controllers, DeviceKind::Headset]);
        layout.shift(DeviceKind::Other, 1);
        assert_eq!(layout.position(DeviceKind::Other), 4);
        layout.show(DeviceKind::Headset, false);
        layout.show(DeviceKind::Headset, false);
        assert_eq!(layout.hidden, [DeviceKind::Headset]);
        layout.show(DeviceKind::Headset, true);
        assert!(layout.hidden.is_empty());
    }

    #[test]
    fn the_title_is_one_short_line() {
        let mut layout = StatusLayout { title: format!("My\nroom {}", "x".repeat(100)), ..StatusLayout::default() };
        layout.sanitize();
        assert_eq!(layout.title.chars().count(), StatusLayout::TITLE_LEN);
        assert!(layout.title().starts_with("Myroom x"));
        assert_eq!(StatusLayout { title: "  ".into(), ..StatusLayout::default() }.title(), "OpenVRX");
    }

    #[test]
    fn the_stock_order_is_the_one_devices_are_listed_in() {
        let classes = [
            DeviceClass::HeadMountedDisplay,
            DeviceClass::Controller,
            DeviceClass::TrackingReference,
            DeviceClass::GenericTracker,
            DeviceClass::Accessory,
        ];
        for class in classes {
            let listed = crate::model::device_order(&crate::model::test_device(1, class)).0 as usize;
            assert_eq!(StatusLayout::default().position(DeviceKind::of(class)), listed, "{class:?}");
        }
    }
}
