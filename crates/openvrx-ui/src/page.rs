//! The categories of the Settings window.

use openvrx_brand::icon_paint;
use openvrx_brand::own_icon::IconPlace;

/// Settings categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    Video,
    Audio,
    Camera,
    Dashboard,
    Devices,
    Bluetooth,
    Tracking,
    Room,
    Drivers,
    Apps,
    Personalize,
    Developer,
    SteamVr,
    Startup,
    About,
}

impl Page {
    /// Every category, in sidebar order.
    pub const ALL: [Page; 16] = [
        Page::General,
        Page::Room,
        Page::Devices,
        Page::Bluetooth,
        Page::Video,
        Page::Audio,
        Page::Camera,
        Page::Dashboard,
        Page::Apps,
        Page::Personalize,
        Page::Startup,
        Page::SteamVr,
        Page::Tracking,
        Page::Drivers,
        Page::Developer,
        Page::About,
    ];

    /// Stable key for preferences and `--settings`.
    pub fn key(self) -> &'static str {
        match self {
            Page::General => "general",
            Page::Video => "video",
            Page::Audio => "audio",
            Page::Camera => "camera",
            Page::Dashboard => "dashboard",
            Page::Devices => "devices",
            Page::Bluetooth => "bluetooth",
            Page::Tracking => "tracking",
            Page::Room => "room",
            Page::Drivers => "drivers",
            Page::Apps => "apps",
            Page::Personalize => "personalize",
            Page::Developer => "developer",
            Page::SteamVr => "steamvr",
            Page::Startup => "startup",
            Page::About => "about",
        }
    }

    /// Parse a key.
    pub fn from_key(key: &str) -> Option<Page> {
        let key = key.trim().to_ascii_lowercase();
        Page::ALL.into_iter().find(|p| p.key() == key)
    }

    /// Title in the sidebar and header.
    pub fn title(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Video => "Video",
            Page::Audio => "Audio",
            Page::Camera => "Camera",
            Page::Dashboard => "Dashboard",
            Page::Devices => "Devices",
            Page::Bluetooth => "Base stations",
            Page::Tracking => "Tracking",
            Page::Room => "Play area",
            Page::Drivers => "Drivers",
            Page::Apps => "Apps",
            Page::Personalize => "Personalize",
            Page::Developer => "Developer",
            Page::SteamVr => "Import from SteamVR",
            Page::Startup => "Startup",
            Page::About => "About",
        }
    }

    /// One line under the title, for the pages whose title doesn't say it all.
    pub fn subtitle(self) -> &'static str {
        match self {
            Page::SteamVr => "Copies what you set up in SteamVR. SteamVR itself stays as it is",
            Page::Tracking => "Smooth shaky tracking and see how good it is",
            Page::Drivers => "The programs that connect headsets and controllers",
            Page::Developer => "Logs, events and tools for finding a problem",
            _ => "",
        }
    }

    /// Words the search finds it by, besides its title.
    pub fn words(self) -> &'static str {
        match self {
            Page::General => "Picture, play area, power, appearance and updates",
            Page::Video => "Where the picture goes, refresh rate and render resolution",
            Page::Audio => "Headset speakers and microphone",
            Page::Camera => "The headset's camera in the headset or in a window, and how it looks",
            Page::Dashboard => "The panel in the headset: its look, its place and what is on it",
            Page::Devices => "Headsets, controllers, trackers and base stations",
            Page::Bluetooth => "Bluetooth lighthouses power",
            Page::Tracking => "A tracker on the headset, filtering, prediction and live quality",
            Page::Room => "Boundary, floor height and seated position",
            Page::Drivers => "SteamVR's drivers and what else provides devices",
            Page::Apps => "Your VR applications, games and their settings",
            Page::Personalize => "Themes, colors, text, the status window and notifications",
            Page::Developer => "Logs, events, connection and tools",
            Page::SteamVr => "Import the boundary, controller bindings and settings you have in SteamVR",
            Page::Startup if cfg!(windows) => "Startup / Shutdown: what happens when OpenVRX, Windows or the PC start and end",
            Page::Startup => "Startup / Shutdown: what happens when OpenVRX or the PC start and end",
            Page::About => "Version, updates, source code, folders and where device art comes from",
        }
    }

    /// Where its icon in the sidebar can be changed.
    pub fn place(self) -> IconPlace {
        match self {
            Page::General => IconPlace::PageGeneral,
            Page::Video => IconPlace::PageVideo,
            Page::Audio => IconPlace::PageAudio,
            Page::Camera => IconPlace::PageCamera,
            Page::Dashboard => IconPlace::PageDashboard,
            Page::Devices => IconPlace::PageDevices,
            Page::Bluetooth => IconPlace::PageBluetooth,
            Page::Tracking => IconPlace::PageTracking,
            Page::Room => IconPlace::PageRoom,
            Page::Drivers => IconPlace::PageDrivers,
            Page::Apps => IconPlace::PageApps,
            Page::Personalize => IconPlace::PagePersonalize,
            Page::Developer => IconPlace::PageDeveloper,
            Page::SteamVr => IconPlace::PageSteamVr,
            Page::Startup => IconPlace::PageStartup,
            Page::About => IconPlace::PageAbout,
        }
    }

    /// OpenVRX's icon in the sidebar.
    pub fn icon(self) -> &'static str {
        icon_paint::glyph(self.place())
    }

    /// Shown only with "Advanced settings" on.
    pub fn advanced(self) -> bool {
        matches!(self, Page::Tracking | Page::Drivers | Page::Developer)
    }

    /// Draws live device data (wants fast polling).
    pub fn live(self) -> bool {
        matches!(self, Page::Devices | Page::Room | Page::Tracking)
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::own_icon::IconArea;

    use super::*;

    #[test]
    fn every_page_has_an_icon_that_can_be_changed_under_its_name() {
        let places: Vec<IconPlace> = IconPlace::ALL.iter().copied().filter(|place| place.area() == IconArea::Settings).collect();
        assert_eq!(Page::ALL.map(Page::place).to_vec(), places, "in the order of the sidebar");
        for page in Page::ALL {
            assert_eq!(page.place().label(), page.title());
        }
    }

    #[test]
    fn tracking_is_for_the_advanced_settings() {
        assert!(Page::Tracking.advanced());
        assert!(!Page::Devices.advanced() && !Page::General.advanced());
    }
}
