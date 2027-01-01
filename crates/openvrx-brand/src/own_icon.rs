//! What the user can change about a single icon: a picture of their own in
//! its place, how that is cut and colored, and its size.  And the icons that
//! have such settings in a look: those of the dashboard's buttons and of the
//! pages in the settings, see [`IconPlace`].
//!
//! Drawing them is in `icon_paint` (feature `egui`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

/// The outline of a picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// As it is.
    #[default]
    Whole,
    /// The middle of it, a square with round corners.
    Rounded,
    /// The middle of it, round.
    Circle,
}

impl Shape {
    /// Every choice, in the order to show them.
    pub const ALL: [Shape; 3] = [Shape::Whole, Shape::Rounded, Shape::Circle];

    /// Name for people.
    pub const fn label(self) -> &'static str {
        match self {
            Shape::Whole => "Whole",
            Shape::Rounded => "Rounded",
            Shape::Circle => "Circle",
        }
    }

    /// The radius of the corners, in parts of the picture's side.
    pub const fn radius(self) -> f32 {
        match self {
            Shape::Whole => 0.0,
            Shape::Rounded => 0.22,
            Shape::Circle => 0.5,
        }
    }
}

/// One of OpenVRX's own icons, as the user wants it.  The default changes
/// nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnIcon {
    /// The picture that is shown instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<PathBuf>,
    /// How the picture is cut.
    pub shape: Shape,
    /// The picture has the icon's color instead of its own.
    pub recolor: bool,
    /// The icon's color; `None` is the one it has anyway.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgb>,
    /// How large it is; 1 is as large as the others.
    pub scale: f32,
}

impl OwnIcon {
    /// What [`Self::scale`] can be: more wouldn't fit on the buttons.
    pub const SCALE: std::ops::RangeInclusive<f32> = 0.5..=1.5;

    /// Whether the icon is as OpenVRX has it.
    pub fn is_stock(&self) -> bool {
        *self == OwnIcon::default()
    }

    /// Bring a value from a file into its limits.
    pub fn sanitize(&mut self) {
        self.scale = if self.scale.is_finite() { self.scale.clamp(*Self::SCALE.start(), *Self::SCALE.end()) } else { 1.0 };
    }
}

impl Default for OwnIcon {
    fn default() -> Self {
        OwnIcon { picture: None, shape: Shape::Whole, recolor: false, color: None, scale: 1.0 }
    }
}

/// The program an icon belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconArea {
    /// The dashboard in the headset.
    Dashboard,
    /// The list of pages in the desktop app's settings.
    Settings,
}

macro_rules! places {
    ($($name:ident = $key:literal, $area:ident, $label:literal;)*) => {
        /// An icon of OpenVRX's own that the user can change.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum IconPlace {
            $(#[doc = $label] $name,)*
        }

        impl IconPlace {
            /// All of them, in the order to show them.
            pub const ALL: &'static [IconPlace] = &[$(IconPlace::$name),*];

            /// Its name in files.
            pub const fn key(self) -> &'static str {
                match self { $(IconPlace::$name => $key,)* }
            }

            /// Name for people.
            pub const fn label(self) -> &'static str {
                match self { $(IconPlace::$name => $label,)* }
            }

            /// The program that shows it.
            pub const fn area(self) -> IconArea {
                match self { $(IconPlace::$name => IconArea::$area,)* }
            }
        }
    };
}

places! {
    DashLibrary = "dash_library", Dashboard, "Library";
    DashRoom = "dash_room", Dashboard, "Room";
    DashDevices = "dash_devices", Dashboard, "Devices";
    DashSurroundings = "dash_surroundings", Dashboard, "Surroundings";
    DashStatus = "dash_status", Dashboard, "Status";
    DashSettings = "dash_settings", Dashboard, "Settings";
    DashPower = "dash_power", Dashboard, "Power";
    DashMonitors = "dash_monitors", Dashboard, "Monitors";
    DashPrograms = "dash_programs", Dashboard, "Other programs";
    DashMore = "dash_more", Dashboard, "More";
    DashRecenter = "dash_recenter", Dashboard, "Recenter";
    DashCamera = "dash_camera", Dashboard, "Camera";
    PageGeneral = "page_general", Settings, "General";
    PageRoom = "page_room", Settings, "Play area";
    PageDevices = "page_devices", Settings, "Devices";
    PageBluetooth = "page_bluetooth", Settings, "Base stations";
    PageVideo = "page_video", Settings, "Video";
    PageAudio = "page_audio", Settings, "Audio";
    PageCamera = "page_camera", Settings, "Camera";
    PageDashboard = "page_dashboard", Settings, "Dashboard";
    PageApps = "page_apps", Settings, "Apps";
    PagePersonalize = "page_personalize", Settings, "Personalize";
    PageStartup = "page_startup", Settings, "Startup";
    PageSteamVr = "page_steamvr", Settings, "Import from SteamVR";
    PageTracking = "page_tracking", Settings, "Tracking";
    PageDrivers = "page_drivers", Settings, "Drivers";
    PageDeveloper = "page_developer", Settings, "Developer";
    PageAbout = "page_about", Settings, "About";
}

impl IconPlace {
    /// The place with this name in files.
    pub fn from_key(key: &str) -> Option<IconPlace> {
        IconPlace::ALL.iter().copied().find(|place| place.key() == key)
    }
}

/// The icons the user changed, by the name of their place in files.  Names
/// this version doesn't know are kept, so that a file written by a newer one
/// loses nothing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OwnIcons(BTreeMap<String, OwnIcon>);

impl OwnIcons {
    /// Whether every icon is OpenVRX's.
    pub fn is_empty(&self) -> bool {
        self.0.values().all(OwnIcon::is_stock)
    }

    /// The icon at a place, if the user changed it.
    pub fn get(&self, place: IconPlace) -> Option<&OwnIcon> {
        self.0.get(place.key())
    }

    /// Change the icon at a place; a stock one is the same as none.
    pub fn set(&mut self, place: IconPlace, icon: OwnIcon) {
        if icon.is_stock() {
            self.0.remove(place.key());
        } else {
            self.0.insert(place.key().to_owned(), icon);
        }
    }

    /// Bring every number into its range, and drop what changes nothing.
    pub fn sanitize(&mut self) {
        self.0.values_mut().for_each(OwnIcon::sanitize);
        self.0.retain(|_, icon| !icon.is_stock());
    }

    /// The files of the pictures, each once.
    pub fn pictures(&self) -> Vec<&Path> {
        let mut all: Vec<&Path> = self.0.values().filter_map(|icon| icon.picture.as_deref()).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Forget the pictures that `keep` doesn't want.  It gets the name of the
    /// icon and the file.
    pub fn keep_pictures(&mut self, mut keep: impl FnMut(&str, &Path) -> bool) {
        for (key, icon) in &mut self.0 {
            icon.picture = icon.picture.take().filter(|path| keep(key, path));
        }
        self.0.retain(|_, icon| !icon.is_stock());
    }
}

/// Whether a path leads to a drive of this PC, as far as the path tells.
/// Windows signs in to a share to open a file there, so a path from a
/// stranger's theme could send the user's name and password hash to them.
pub fn is_local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    path.is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_place_has_a_name_of_its_own() {
        for (i, place) in IconPlace::ALL.iter().enumerate() {
            assert_eq!(IconPlace::from_key(place.key()), Some(*place), "{place:?}");
            let same = |other: &IconPlace| (other.area(), other.label()) == (place.area(), place.label());
            assert!(!IconPlace::ALL[..i].iter().any(same), "{place:?} is called like another one");
        }
        assert_eq!(IconPlace::from_key("dash_nothing"), None);
    }

    #[test]
    fn only_what_was_changed_is_written() {
        let mut icons = OwnIcons::default();
        icons.set(IconPlace::DashPower, OwnIcon { scale: 1.25, color: Some(Rgb(1, 2, 3)), ..OwnIcon::default() });
        icons.set(IconPlace::DashRoom, OwnIcon { scale: 1.25, ..OwnIcon::default() });
        icons.set(IconPlace::DashRoom, OwnIcon::default());
        let text = toml::to_string(&icons).unwrap();
        assert!(text.contains("[dash_power]") && !text.contains("dash_room") && !text.contains("picture"), "{text}");
        assert_eq!(toml::from_str::<OwnIcons>(&text).unwrap(), icons);
        assert_eq!(icons.get(IconPlace::DashRoom), None);
    }

    #[test]
    fn a_file_with_odd_values_is_brought_into_its_limits() {
        let text = "[dash_room]\nscale = 99.0\n[page_about]\nscale = nan\n[future_thing]\nscale = 1.1\n";
        let mut icons: OwnIcons = toml::from_str(text).unwrap();
        icons.sanitize();
        assert_eq!(icons.get(IconPlace::DashRoom).unwrap().scale, *OwnIcon::SCALE.end());
        assert_eq!(icons.get(IconPlace::PageAbout), None, "no size is the usual one, which changes nothing");
        assert!(toml::to_string(&icons).unwrap().contains("[future_thing]"), "kept for the version that knows it");
    }

    #[test]
    fn pictures_are_listed_once_and_can_be_dropped() {
        let mut icons = OwnIcons::default();
        let with = |name: &str| OwnIcon { picture: Some(name.into()), ..OwnIcon::default() };
        icons.set(IconPlace::DashRoom, with("a.png"));
        icons.set(IconPlace::PageRoom, with("a.png"));
        icons.set(IconPlace::PageAbout, OwnIcon { scale: 0.75, ..with("b.png") });
        assert_eq!(icons.pictures(), [Path::new("a.png"), Path::new("b.png")]);
        icons.keep_pictures(|_, _| false);
        assert!(icons.pictures().is_empty() && icons.get(IconPlace::DashRoom).is_none());
        assert_eq!(icons.get(IconPlace::PageAbout).unwrap().scale, 0.75, "the rest of an icon stays");
    }

    #[cfg(windows)]
    #[test]
    fn a_share_is_no_drive_of_this_pc() {
        assert!(is_local(Path::new(r"C:\pictures\a.png")) && is_local(Path::new(r"\\?\C:\pictures\a.png")));
        for path in [r"\\server\share\a.png", "//server/share/a.png", r"\\?\UNC\server\share\a.png", r"\\.\pipe\a", "a.png", "C:a.png", ""] {
            assert!(!is_local(Path::new(path)), "{path}");
        }
    }
}
