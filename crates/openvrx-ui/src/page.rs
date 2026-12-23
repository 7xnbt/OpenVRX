//! The categories of the Settings window.

use openvrx_brand::icons;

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
    Startup,
    About,
}

impl Page {
    /// Every category, in sidebar order.
    pub const ALL: [Page; 15] = [
        Page::General,
        Page::Room,
        Page::Devices,
        Page::Bluetooth,
        Page::Tracking,
        Page::Video,
        Page::Audio,
        Page::Camera,
        Page::Dashboard,
        Page::Apps,
        Page::Startup,
        Page::Personalize,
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
            Page::Bluetooth => "Bluetooth",
            Page::Tracking => "Tracking",
            Page::Room => "Play Area",
            Page::Drivers => "Drivers",
            Page::Apps => "Apps",
            Page::Personalize => "Personalize",
            Page::Developer => "Developer",
            Page::Startup => "Startup / Shutdown",
            Page::About => "About",
        }
    }

    /// One line under the title.
    pub fn subtitle(self) -> &'static str {
        match self {
            Page::General => "Hardware, the default environment and notifications",
            Page::Video => "Where the picture goes, refresh rate and render resolution",
            Page::Audio => "Headset speakers and microphone",
            Page::Camera => "The headset's camera in the headset or in a window, and how it looks",
            Page::Dashboard => "The panel in the headset: its look, its place and what is on it",
            Page::Devices => "Headsets, controllers, trackers and base stations",
            Page::Bluetooth => "Base stations over this PC's Bluetooth",
            Page::Tracking => "Filtering, prediction and live tracking quality",
            Page::Room => "Play area, boundary, floor height and seated position",
            Page::Drivers => "SteamVR's drivers and what else provides devices",
            Page::Apps => "Your VR applications and their settings",
            Page::Personalize => "Themes, colors, text, the status window and notifications",
            Page::Developer => "Logs, events, connection and tools",
            Page::Startup => "What happens when OpenVRX and Windows start",
            Page::About => "Version, source code, folders and where device art comes from",
        }
    }

    /// Sidebar icon.
    pub fn icon(self) -> &'static str {
        match self {
            Page::General => icons::SLIDERS,
            Page::Video => icons::MONITOR,
            Page::Audio => icons::SPEAKER_HIGH,
            Page::Camera => icons::VIDEO_CAMERA,
            Page::Dashboard => icons::SQUARES_FOUR,
            Page::Devices => icons::VIRTUAL_REALITY,
            Page::Bluetooth => icons::BLUETOOTH,
            Page::Tracking => icons::CROSSHAIR,
            Page::Room => icons::BOUNDING_BOX,
            Page::Drivers => icons::PUZZLE_PIECE,
            Page::Apps => icons::APP_WINDOW,
            Page::Personalize => icons::PAINT_BRUSH,
            Page::Developer => icons::CODE,
            Page::Startup => icons::POWER,
            Page::About => icons::INFO,
        }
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
    use super::*;

    #[test]
    fn tracking_is_for_the_advanced_settings() {
        assert!(Page::Tracking.advanced());
        assert!(!Page::Devices.advanced() && !Page::General.advanced());
    }
}
