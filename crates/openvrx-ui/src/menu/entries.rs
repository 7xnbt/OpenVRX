//! What stands in the menus and what it does.

use openvrx_brand::color::Mode;
use openvrx_brand::icons;
use openvrx_core::device::DeviceClass;
use openvrx_core::DeviceSnapshot;

use super::Entry;
use crate::app::{AppAction, Page, RuntimeView, WindowKind};
use crate::backend::Command;
use crate::model::display_name;
use crate::pages::personalize::Section;
use crate::prefs::{Follow, Prefs};

/// What the menus need to know.
pub struct MenuEnv<'a> {
    pub view: RuntimeView,
    /// Connected to the runtime.
    pub connected: bool,
    pub devices: &'a [DeviceSnapshot],
    /// The dashboard is open.
    pub dashboard: bool,
    pub prefs: &'a Prefs,
}

const NOT_RUNNING: &str = "The runtime isn't running.";
pub const NO_HEADSET: &str = "No headset is being tracked.";
const NO_RESTART: &str = "OpenVRX can't restart headsets yet.";

pub(super) fn main_menu(env: &MenuEnv<'_>) -> Vec<Entry> {
    let up = env.connected;
    let graph = env.prefs.status_graph;
    let mode = env.prefs.look.mode;
    let tracked = env.devices.iter().any(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.pose.result.is_valid());
    vec![
        Entry::item(icons::BOUNDING_BOX, "Room setup", AppAction::Open(WindowKind::RoomSetup)),
        Entry::item(icons::ROCKET, "Getting started", AppAction::Open(WindowKind::Guide)),
        if up {
            Entry::checked(icons::SQUARES_FOUR, "Toggle dashboard", env.dashboard, AppAction::Send(Command::ShowDashboard(!env.dashboard)))
        } else {
            Entry::missing(icons::SQUARES_FOUR, "Toggle dashboard", NOT_RUNNING)
        },
        Entry::when(tracked, NO_HEADSET, icons::CROSSHAIR, "Recenter", AppAction::Send(Command::ResetSeated)),
        Entry::Sep,
        Entry::item(icons::EYE, "Display VR view", AppAction::Open(WindowKind::VrView)),
        Entry::item(icons::VIDEO_CAMERA, "Show headset camera", AppAction::Open(WindowKind::Camera)),
        Entry::checked(icons::CHART_LINE, "Display performance graph", graph, AppAction::ShowStatusGraph(!graph)),
        Entry::Sep,
        Entry::Sub {
            icon: icons::VIRTUAL_REALITY,
            label: "Devices",
            items: vec![
                Entry::item(icons::DOWNLOAD_SIMPLE, "Update device", AppAction::Open(WindowKind::Firmware)),
                Entry::item(icons::LINK, "Pair controller", AppAction::Open(WindowKind::Pairing)),
                Entry::item(icons::GAME_CONTROLLER, "Controller settings", AppAction::Navigate(Page::Devices)),
                Entry::item(icons::BLUETOOTH, "Bluetooth settings", AppAction::Navigate(Page::Bluetooth)),
                Entry::item(icons::LIGHTHOUSE, "Base station settings", AppAction::Open(WindowKind::BaseStations)),
                Entry::item(icons::TARGET, "Manage trackers", AppAction::Navigate(Page::Devices)),
                Entry::Sep,
                Entry::when(up, NOT_RUNNING, icons::ARROWS_CLOCKWISE, "Rescan for devices", AppAction::Send(Command::Rescan)),
                Entry::missing(icons::ARROW_CLOCKWISE, "Restart headset", NO_RESTART),
            ],
        },
        Entry::Sub {
            icon: icons::PAINT_BRUSH,
            label: "Personalize",
            items: vec![
                Entry::item(icons::SWATCHES, "Themes", AppAction::Personalize(Section::Themes)),
                Entry::item(icons::APP_WINDOW, "Status window", AppAction::Personalize(Section::StatusWindow)),
                Entry::item(icons::MOUNTAINS, "Default environment", AppAction::Personalize(Section::Surroundings)),
                Entry::Sep,
                Entry::checked(icons::SUN, "Light", mode == Mode::Light, AppAction::SetMode(Mode::Light)),
                Entry::checked(icons::MOON, "Dark", mode == Mode::Dark, AppAction::SetMode(Mode::Dark)),
                Entry::checked(
                    icons::CLOCK,
                    "Switch automatically…",
                    env.prefs.auto_mode.follow != Follow::Off,
                    AppAction::Personalize(Section::Colors),
                ),
            ],
        },
        Entry::Sep,
        // Also without a runtime: it may have crashed.
        Entry::item(icons::FILE_TEXT, "Create system report", AppAction::Report { reveal: true }),
        Entry::Sep,
        Entry::item(icons::GEAR_SIX, "Settings", AppAction::Open(WindowKind::Settings)),
        Entry::Sub {
            icon: icons::CODE,
            label: "Developer",
            items: vec![
                Entry::item(icons::LIST_BULLETS, "Runtime log", AppAction::Navigate(Page::Developer)),
                Entry::item(icons::GAUGE, "Advanced frame timing", AppAction::Open(WindowKind::Performance)),
                Entry::item(icons::FILE_MAGNIFYING_GLASS, "System report viewer", AppAction::Open(WindowKind::Report)),
                Entry::item(icons::TERMINAL_WINDOW, "Debug commands", AppAction::Open(WindowKind::Console)),
                Entry::Sep,
                Entry::when(up, NOT_RUNNING, icons::CHART_BAR, "Run tracking benchmarks", AppAction::Send(Command::Benchmarks)),
                Entry::item(icons::FOLDER_OPEN, "Open runtime folder", AppAction::OpenFolder(openvrx_core::logging::runtime_dir())),
                Entry::Sep,
                Entry::when(up, NOT_RUNNING, icons::ARROW_CLOCKWISE, "Restart runtime", AppAction::RestartRuntime),
                match env.view {
                    RuntimeView::Running => Entry::item(icons::STOP, "Stop runtime", AppAction::StopRuntime),
                    RuntimeView::Stopped => Entry::item(icons::PLAY, "Start runtime", AppAction::StartRuntime),
                    RuntimeView::Starting => Entry::missing(icons::PLAY, "Start runtime", "The runtime is starting."),
                    RuntimeView::Stopping => Entry::missing(icons::STOP, "Stop runtime", "The runtime is stopping."),
                },
            ],
        },
        Entry::Sub {
            icon: icons::QUESTION,
            label: "Help",
            items: vec![
                Entry::item(icons::ROCKET, "Getting started", AppAction::Open(WindowKind::Guide)),
                Entry::item(icons::LIFEBUOY, "Report a problem", AppAction::Open(WindowKind::Report)),
                Entry::missing(icons::USERS, "Community", "OpenVRX has no community pages yet."),
                Entry::Sep,
                Entry::item(icons::INFO, "About OpenVRX", AppAction::Navigate(Page::About)),
            ],
        },
        Entry::Sep,
        Entry::item(icons::SIGN_OUT, "Quit", AppAction::Exit),
    ]
}

/// The menu of a device; empty when it is gone.
pub(super) fn device_menu(env: &MenuEnv<'_>, id: u32) -> Vec<Entry> {
    let Some(dev) = env.devices.iter().find(|d| d.descriptor.id.0 == id) else { return Vec::new() };
    // Only what its driver can do: SteamVR offers it on the same condition.
    let turn_off = |label| {
        let why = if !dev.connected { "It is off." } else { openvrx_ipc::turn_off::CANT };
        let action = AppAction::Send(Command::TurnOff { device: id, name: display_name(dev) });
        Entry::when(openvrx_ipc::turn_off::possible(dev), why, icons::POWER, label, action)
    };
    let details = Entry::item(icons::INFO, "Details", AppAction::ShowDevice(id));
    let available = Entry::checked(icons::APP_WINDOW, "Available to apps", dev.activated, AppAction::Send(Command::SetActivated(id, !dev.activated)));
    let identify = |label| Entry::item(icons::VIBRATE, label, AppAction::Send(Command::Identify { device: id, name: display_name(dev) }));
    match dev.descriptor.class {
        DeviceClass::HeadMountedDisplay => vec![
            Entry::missing(icons::HAND_FIST, "Knock knock", "OpenVRX can't play sounds in the headset yet."),
            Entry::item(icons::EYE, "Display VR view", AppAction::Open(WindowKind::VrView)),
            Entry::item(icons::VIDEO_CAMERA, "Show headset camera", AppAction::Open(WindowKind::Camera)),
            Entry::when(dev.pose.result.is_valid(), NO_HEADSET, icons::CROSSHAIR, "Recenter", AppAction::Send(Command::ResetSeated)),
            Entry::item(icons::MONITOR, "Video settings", AppAction::Navigate(Page::Video)),
            details,
            Entry::Sep,
            Entry::missing(icons::ARROW_CLOCKWISE, "Restart headset", NO_RESTART),
        ],
        DeviceClass::Controller => {
            vec![identify("Identify controller"), details, available, Entry::Sep, turn_off("Turn off controller")]
        }
        DeviceClass::GenericTracker => vec![
            Entry::item(icons::LINK, "Pair tracker", AppAction::Open(WindowKind::Pairing)),
            identify("Identify tracker"),
            Entry::item(icons::TARGET, "Manage trackers", AppAction::Navigate(Page::Devices)),
            details,
            available,
            Entry::Sep,
            turn_off("Turn off tracker"),
        ],
        DeviceClass::TrackingReference => vec![
            // Blinking is in the base station window: it reaches them over Bluetooth.
            Entry::item(icons::LIGHTBULB, "Identify base station…", AppAction::Open(WindowKind::BaseStations)),
            Entry::item(icons::BOUNDING_BOX, "Room setup", AppAction::Open(WindowKind::RoomSetup)),
            details,
        ],
        _ => vec![details, available],
    }
}
