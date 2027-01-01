//! Secondary windows (Settings, VR View, Headset Camera, Advanced Frame Timing, Debug
//! Commands, System Report, Room Setup, Getting Started, and the device
//! tools: Pair Controller, Update Device, Base Stations).  Each is a native
//! window of its own, shown with egui's immediate viewports so it can borrow
//! the app's state.  They open at the sizes of SteamVR's windows.

pub mod base_stations;
pub mod camera;
pub mod console;
pub mod device_tools;
pub mod firmware;
pub mod guide;
pub mod herald;
pub mod pairing;
pub mod perf;
pub mod report;
pub mod settings;
pub mod vrview;

use egui::{vec2, Vec2, ViewportBuilder};

use crate::prefs::{Prefs, WindowPlace};

/// Which window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowKind {
    Settings,
    VrView,
    Camera,
    Performance,
    Console,
    Report,
    RoomSetup,
    Guide,
    Pairing,
    Firmware,
    BaseStations,
}

impl WindowKind {
    pub const ALL: [WindowKind; 11] = [
        WindowKind::Settings,
        WindowKind::VrView,
        WindowKind::Camera,
        WindowKind::Performance,
        WindowKind::Console,
        WindowKind::Report,
        WindowKind::RoomSetup,
        WindowKind::Guide,
        WindowKind::Pairing,
        WindowKind::Firmware,
        WindowKind::BaseStations,
    ];

    /// Stable key (window geometry is saved under it).
    pub fn key(self) -> &'static str {
        match self {
            WindowKind::Settings => "settings",
            WindowKind::VrView => "vr-view",
            WindowKind::Camera => "camera",
            WindowKind::Performance => "performance",
            WindowKind::Console => "console",
            WindowKind::Report => "report",
            WindowKind::RoomSetup => "room-setup",
            WindowKind::Guide => "guide",
            WindowKind::Pairing => "pairing",
            WindowKind::Firmware => "firmware",
            WindowKind::BaseStations => "base-stations",
        }
    }

    pub fn from_key(key: &str) -> Option<WindowKind> {
        WindowKind::ALL.into_iter().find(|w| w.key() == key)
    }

    /// Window title.
    pub fn title(self) -> &'static str {
        match self {
            WindowKind::Settings => "OpenVRX Settings",
            WindowKind::VrView => "VR View",
            WindowKind::Camera => "Headset Camera",
            WindowKind::Performance => "Advanced Frame Timing",
            WindowKind::Console => "Debug Commands",
            WindowKind::Report => "System Report",
            WindowKind::RoomSetup => "Room Setup",
            WindowKind::Guide => "Getting Started",
            WindowKind::Pairing => "Pair Controller",
            WindowKind::Firmware => "Update Device",
            WindowKind::BaseStations => "Base Stations",
        }
    }

    fn default_size(self) -> Vec2 {
        match self {
            WindowKind::Settings => vec2(800.0, 600.0),
            WindowKind::VrView => vec2(1078.0, 799.0),
            WindowKind::Camera => vec2(960.0, 560.0),
            WindowKind::Performance => vec2(1100.0, 385.0),
            WindowKind::Console => vec2(600.0, 800.0),
            WindowKind::Report => vec2(600.0, 500.0),
            WindowKind::RoomSetup => vec2(900.0, 640.0),
            WindowKind::Guide => vec2(600.0, 600.0),
            WindowKind::Pairing => vec2(560.0, 520.0),
            WindowKind::Firmware => vec2(640.0, 560.0),
            WindowKind::BaseStations => vec2(680.0, 560.0),
        }
    }

    fn min_size(self) -> Vec2 {
        match self {
            WindowKind::Settings => vec2(700.0, 400.0),
            WindowKind::Performance => vec2(700.0, 300.0),
            _ => vec2(480.0, 360.0),
        }
    }
}

/// The builder a window opens with: its saved place, else defaults.  Keep
/// it unchanged while the window is open (egui moves a window whose
/// builder position changes, which would fight the user dragging it).
///
/// A saved place on a screen that isn't there any more is left to the window
/// system.
pub fn builder(kind: WindowKind, prefs: &Prefs, icon: &std::sync::Arc<egui::IconData>, pixels_per_point: f32) -> ViewportBuilder {
    let place = prefs.windows.get(kind.key()).copied();
    let mut builder = ViewportBuilder::default()
        .with_title(kind.title())
        .with_icon(icon.clone())
        .with_min_inner_size(kind.min_size())
        .with_inner_size(place.map(|p| vec2(p.size[0], p.size[1])).unwrap_or(kind.default_size()));
    if let Some(p) = place.filter(|p| can_be_grabbed(p, pixels_per_point)) {
        builder = builder.with_position(egui::pos2(p.pos[0], p.pos[1]));
    }
    builder
}

/// Whether the middle of a window's title bar is on a screen.
fn can_be_grabbed(place: &WindowPlace, pixels_per_point: f32) -> bool {
    let bar = egui::pos2(place.pos[0] + place.size[0] * 0.5, place.pos[1] + 16.0) * pixels_per_point;
    crate::platform::work_area(bar).is_none_or(|area| area.contains(bar))
}

/// Where the current viewport is, for saving (none while minimized).
pub fn place_of(ctx: &egui::Context) -> Option<WindowPlace> {
    ctx.input(|i| {
        let v = i.viewport();
        match (v.outer_rect, v.inner_rect) {
            // One that fills the screen goes back to its own place later.
            (Some(o), Some(inner)) if v.minimized != Some(true) && v.fullscreen != Some(true) && inner.width() > 50.0 => {
                Some(WindowPlace { pos: [o.min.x.round(), o.min.y.round()], size: [inner.width().round(), inner.height().round()] })
            }
            _ => None,
        }
    })
}
