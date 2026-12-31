//! The search across all settings: what can be found, on which page it is,
//! and by which words besides its title.
//!
//! [`CARDS`] has to name the titles exactly as the pages draw them; a test
//! goes to each of them.  The groups of Personalize come from its own list.

use openvrx_brand::widgets::spot::Spot;
use openvrx_core::device::DeviceClass;

use super::personalize::{self, Section};
use super::tracking::headset;
use super::{diagnostics, PageCtx};
use crate::page::Page;

/// A card of a page, with the lines on it that can be found.
struct Card {
    page: Page,
    /// Its title.  Empty: the lines stand on a card without one.
    title: &'static str,
    /// Words the card itself is found by; `None` when only its lines are.
    words: Option<&'static str>,
    /// Its lines are only there with "Advanced settings" on.
    advanced: bool,
    /// Titles of lines, and more words for each.
    rows: &'static [(&'static str, &'static str)],
}

const fn card(page: Page, title: &'static str, words: &'static str, rows: &'static [(&'static str, &'static str)]) -> Card {
    Card { page, title, words: Some(words), advanced: false, rows }
}

/// Lines of a card that isn't found itself.
const fn lines(page: Page, title: &'static str, advanced: bool, rows: &'static [(&'static str, &'static str)]) -> Card {
    Card { page, title, words: None, advanced, rows }
}

/// Every setting outside Personalize.  Lines that only show up once another
/// setting is on are found by the words of that one.
static CARDS: &[Card] = &[
    // Its lines are those of other pages, and each is found there.
    card(Page::General, "Picture", "refresh rate render resolution motion smoothing", &[]),
    card(Page::General, "Play area", "recenter set up", &[]),
    card(Page::General, "Starting", "launch at login start the runtime with openvrx open minimized", &[]),
    card(Page::General, "Power", "turn base stations on and off turn devices off when openvrx ends turn unused devices off", &[]),
    card(Page::General, "Appearance", "light or dark automatic theme text size", &[]),
    card(Page::General, "Updates", "check for updates automatically newer version outdated download install", &[]),
    card(Page::Room, "Your play area", "room setup set up again roomscale standing seated floor height calibrate center guardian chaperone", &[]),
    card(
        Page::Room,
        "Boundary in the headset",
        "chaperone guardian walls grid bounds",
        &[
            ("Show the boundary", "chaperone guardian walls off disable hide"),
            ("Ready-made looks", "boundary chaperone preset style"),
            ("Color", "boundary chaperone walls colour"),
            ("Opacity", "boundary chaperone walls transparent see through"),
            ("Up to the ceiling", "boundary chaperone walls height tall"),
            ("Height", "boundary chaperone walls tall"),
            ("Fade at the top", "boundary walls"),
            ("Pattern", "boundary grid dense medium sparse"),
            ("Cell size", "boundary grid lines"),
            ("Line width", "boundary grid lines thickness"),
        ],
    ),
    lines(
        Page::Room,
        "Boundary in the headset",
        true,
        &[
            ("Fill", "boundary walls grid between lines"),
            ("Line along the top", "boundary walls"),
            ("Moving pattern", "boundary walls animation speed"),
        ],
    ),
    card(
        Page::Room,
        "When it appears",
        "boundary chaperone activation distance fade",
        &[
            ("Your head", "boundary chaperone headset"),
            ("Starts to appear at", "boundary chaperone activation distance fade"),
            ("Fully there at", "boundary chaperone distance fade"),
            ("Your hands", "boundary chaperone controllers"),
            ("Own distance for the hands", "boundary chaperone controllers"),
            ("Reach along the edge", "boundary chaperone"),
            ("With the dashboard", "boundary chaperone while open"),
        ],
    ),
    lines(Page::Room, "When it appears", true, &[("Soft ends", "boundary chaperone softness fade")]),
    card(
        Page::Room,
        "Floor",
        "boundary line bounds outline ground",
        &[
            ("Always show it", "boundary floor bounds outline chaperone"),
            ("Line", "boundary floor outline style"),
            ("Width", "boundary floor line thickness"),
            ("Own color", "boundary floor line colour"),
            ("Own opacity", "boundary floor line transparent"),
            ("Glow", "boundary floor line light"),
            ("Fill the floor outside", "boundary"),
        ],
    ),
    card(
        Page::Room,
        "Warning",
        "boundary touch edge outside step over",
        &[
            ("Warn from", "boundary distance hand head color"),
            ("Whole boundary outside", "warning color red"),
            ("Warning color", "boundary colour outside"),
            ("Sound", "boundary warning beep leave"),
        ],
    ),
    card(
        Page::Room,
        "Markers",
        "floor center front arrow cross",
        &[
            ("Middle", "marker center cross floor"),
            ("Front", "marker forward arrow floor direction"),
            ("Play area", "marker rectangle dashed floor"),
        ],
    ),
    card(Page::Devices, "Plugged in", "usb hardware headset connected", &[]),
    lines(
        Page::Devices,
        "",
        false,
        &[
            ("Available to apps", "device hide disable activate"),
            ("Worn on", "tracker role foot waist chest elbow knee manage trackers full body"),
            ("Turn off", "controller tracker power sleep"),
        ],
    ),
    card(
        Page::Devices,
        "Power and vibration",
        "battery sleep standby idle",
        &[
            ("Turn devices off when OpenVRX ends", "controllers trackers power exit quit sleep"),
            ("Turn unused devices off", "controllers trackers power idle minutes after sleep battery only while no game runs"),
            ("Headset lying still counts as taken off", "idle proximity sensor pause seconds after"),
            ("Base stations", "lighthouse power sleep standby bluetooth"),
            ("Pause VR when the computer is locked", "lock screen windows"),
            ("Exit OpenVRX", "quit close automatically idle minutes"),
            ("Vibration", "haptics rumble controllers"),
            ("Thumbstick dead zone", "deadzone joystick drift stick controllers"),
        ],
    ),
    card(Page::Bluetooth, "This PC's Bluetooth", "adapter state", &[]),
    card(
        Page::Bluetooth,
        "Base station power management",
        "lighthouse sleep standby",
        &[("Turn base stations on and off", "lighthouse power management sleep standby wake automatically")],
    ),
    card(Page::Bluetooth, "Base stations", "lighthouse list channel identify name", &[]),
    card(
        Page::Tracking,
        headset::TITLE,
        "lighthouse base stations vive index controllers mixed other headset calibrate calibration space line up align offset",
        &[],
    ),
    card(
        Page::Tracking,
        "Filtering",
        "jitter smoothing outliers noise",
        &[(
            "Filter tracking",
            "smoothing jitter shake prediction latency lookahead cutoff noise outliers jump strong light tremor hold still steady aim bridge lost dropouts full body per device",
        )],
    ),
    card(Page::Tracking, "Live quality", "tracking jitter latency measure", &[]),
    card(Page::Tracking, "Benchmarks", "filter accuracy latency test", &[]),
    card(Page::Video, "Picture", "output display monitor direct mode window headset screen", &[]),
    card(Page::Video, "Refresh rate", "hz hertz fps 90 120 144", &[]),
    card(
        Page::Video,
        "Render resolution",
        "supersampling ss scale pixels sharpness quality",
        &[("Fixed foveated rendering", "ffr performance edges variable rate shading vrs")],
    ),
    card(
        Page::Video,
        "View",
        "fov world size",
        &[("Field of view", "fov narrower width"), ("World scale", "size of the world bigger smaller giant")],
    ),
    card(
        Page::Video,
        "IPD",
        "eye distance interpupillary pupil lenses",
        &[("IPD adjustment", "eye distance interpupillary override manual millimetres mm offset")],
    ),
    card(Page::Video, "VR View", "mirror window monitor desktop both eyes", &[("Combine eyes", "vr view both one picture wide field of view fov side by side")]),
    card(
        Page::Video,
        "Frame timing",
        "late missed frames stutter",
        &[
            ("Asynchronous reprojection", "asw atw async timewarp late frames judder stutter"),
            ("Fade to the surroundings when a game hangs", "freeze crash loading stops"),
            ("Motion smoothing", "asw spacewarp interpolation half rate stutter strength"),
        ],
    ),
    card(Page::Video, "Throttling", "limit fps", &[("Frame rate cap", "fps limit throttle half rate lock")]),
    card(Page::Video, "Frame budget", "milliseconds ms", &[]),
    card(Page::Audio, "Speakers", "headphones output playback sound volume device", &[]),
    card(Page::Audio, "Microphone", "mic input recording voice device", &[]),
    card(
        Page::Audio,
        "Behavior",
        "audio sound switch",
        &[
            ("Follow the headset", "audio sound switch default speakers microphone automatically"),
            (super::audio::GIVE_BACK, "audio sound restore default exit"),
            ("Mirror to desktop", "audio sound play also on speakers stream second device"),
        ],
    ),
    card(Page::Camera, "Headset camera", "passthrough room view status", &[]),
    card(
        Page::Camera,
        "Use",
        "camera passthrough room view",
        &[
            ("Enable the camera", "passthrough room view on off"),
            ("Double-click the system button", "camera passthrough room view shortcut"),
            ("Behind the dashboard", "camera passthrough room"),
            ("Near the boundary", "camera passthrough chaperone edge"),
            ("Frame rate", "camera hz"),
            ("Automatic exposure", "camera light"),
        ],
    ),
    card(
        Page::Camera,
        "Look",
        "camera passthrough",
        &[
            ("Show it", "camera all around screen room view 3d 2d"),
            ("Eyes", "camera left right stereo"),
            ("Distance of the room", "camera depth near far walls 3d"),
            ("Opacity", "camera passthrough transparent"),
            ("Brightness", "camera passthrough"),
            ("Contrast", "camera passthrough"),
            ("Color", "camera passthrough saturation black white"),
        ],
    ),
    card(Page::Dashboard, "Layout", "preview arrange reset", &[]),
    card(Page::Dashboard, "Buttons beside the panel", "rail sidebar order hide", &[("Side", "dashboard buttons rail left right")]),
    card(
        Page::Dashboard,
        "On the bar",
        "quick settings bottom",
        &[
            ("Monitors", "dashboard bar desktop screens"),
            ("Running game", "dashboard bar playing picture"),
            ("Other programs", "dashboard bar overlays"),
            ("Recenter", "dashboard bar reset seated position"),
            ("Camera", "dashboard bar passthrough"),
            ("Time", "dashboard bar clock"),
            ("Batteries", "dashboard bar battery level"),
            ("Sound", "dashboard bar volume"),
        ],
    ),
    card(
        Page::Dashboard,
        "Library",
        "dashboard games",
        &[
            ("Tiles", "dashboard library size games small large"),
            ("Pictures", "dashboard library covers wide upright"),
            ("Recent ones on top", "dashboard library games shelf"),
            ("Dashboard opens on", "library desktop last page start"),
        ],
    ),
    card(
        Page::Dashboard,
        "Look",
        "dashboard appearance",
        &[
            ("Colors", "dashboard theme dark light colours"),
            ("Opacity", "dashboard transparent"),
            ("Dim the application", "dashboard game darker background"),
            ("Pointer length", "dashboard laser beam"),
        ],
    ),
    card(
        Page::Dashboard,
        "Place",
        "dashboard position",
        &[
            ("System button opens it", "dashboard disable off"),
            ("Distance", "dashboard near far closer"),
            ("Size", "dashboard scale bigger smaller"),
            ("Height", "dashboard position up down"),
            ("Curvature", "dashboard curved flat"),
        ],
    ),
    card(
        Page::Dashboard,
        "Pointer",
        "dashboard laser beam mouse aim",
        &[
            ("Pointer steadiness", "dashboard laser shaky jitter tremble smoothing stabilization aim"),
            ("Scrolling speed", "dashboard stick trackpad wheel faster slower"),
            ("Reverse scrolling", "dashboard natural scroll direction invert"),
        ],
    ),
    card(
        Page::Dashboard,
        "Detached desktop",
        "monitor screen move float window",
        &[
            ("Detached width", "desktop monitor size bigger smaller"),
            ("Detached curvature", "desktop monitor curved flat"),
            ("Come along when I turn away", "desktop monitor follow me pin world"),
            ("Desktop opacity", "monitor transparent see through"),
            ("Keep in view", "desktop monitor pin stay in game overlay"),
            ("Use it while the dashboard is closed", "desktop monitor click point select in game overlay while playing"),
        ],
    ),
    card(
        Page::Dashboard,
        "Theater and hand",
        "desktop monitor cinema big screen wrist controller",
        &[
            ("Theater distance", "desktop cinema near far"),
            ("Theater width", "desktop cinema size bigger"),
            ("Theater curvature", "desktop cinema curved flat"),
            ("Width on a hand", "desktop controller wrist size"),
            ("Lean on a hand", "desktop controller wrist tilt angle"),
        ],
    ),
    card(
        Page::Apps,
        "Running",
        "games now quit",
        &[("Close the game that is running when another starts", "switch games quit automatically")],
    ),
    card(Page::Apps, "Library", "games start launch add program", &[]),
    card(Page::Apps, "Applications with their own settings", "per game resolution frame rate profile bindings controller", &[]),
    card(Page::Apps, "Import from SteamVR", "per game settings copy bindings", &[]),
    card(Page::Apps, "Games started elsewhere", "steam shortcut openvr openxr", &[]),
    card(Page::SteamVr, "Import boundary", "chaperone guardian walls play area room setup copy take over from steamvr", &[]),
    card(Page::SteamVr, "Import controller bindings", "input buttons profiles workshop copy take over from steamvr", &[]),
    card(
        Page::SteamVr,
        "Import settings",
        "copy take over vrsettings from steamvr",
        &[("For everything", "import resolution motion smoothing"), ("For single applications", "import per game settings")],
    ),
    card(Page::SteamVr, "OpenVRX and SteamVR", "act as replace drivers", &[]),
    card(
        Page::Startup,
        "Startup",
        "launch boot begin",
        &[
            ("Start the runtime with OpenVRX", "launch automatically"),
            ("Open minimized", "start taskbar tray hidden"),
            ("Start-up animation", "splash logo intro"),
            ("Show Getting Started", "guide help tutorial welcome"),
        ],
    ),
    card(
        Page::Startup,
        "Shutdown",
        "exit quit close",
        &[("Stop the runtime on exit", "quit close shutdown keep running")],
    ),
    lines(Page::Startup, "Startup", false, &[("Launch at login", "autostart boot windows sign in automatically")]),
    card(
        Page::Startup,
        "Games made for SteamVR",
        "openvr openxr runtime default compatibility steam",
        &[
            ("Act as SteamVR while OpenVRX runs", "openvr runtime default games steam replace"),
            ("Games start the runtime", "launch automatically steam"),
            ("Keep SteamVR from starting", "block prevent vrserver"),
            ("Warn when SteamVR runs too", "warning notification conflict"),
        ],
    ),
    card(
        Page::Drivers,
        "SteamVR drivers",
        "headset plugin folder",
        &[
            ("Use SteamVR's drivers", "native disable off"),
            ("Several drivers at once", "activatemultipledrivers mix trackers other headset"),
            ("Look for drivers nothing registered", "search find install"),
            ("Drivers you added", "add folder manifest custom"),
        ],
    ),
    card(Page::Drivers, "Where devices come from", "providers simulation", &[]),
    card(Page::Developer, "Problem report", "help bug problem logs diagnostics", &[]),
    card(Page::About, "Source code", "github website releases update questions", &[]),
    card(Page::About, "Device artwork", "icons 3d models steamvr", &[]),
    card(Page::About, "Folders", "logs settings file location path", &[]),
];

/// Something the search found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub page: Page,
    /// The part of Personalize it is in.
    section: Option<Section>,
    /// The card and the line; without either it is the page itself.
    card: &'static str,
    row: Option<&'static str>,
    advanced: bool,
}

impl Hit {
    /// Its title, as the page has it.
    pub fn title(&self) -> &'static str {
        match self.row {
            Some(row) => row,
            None if self.card.is_empty() => self.page.title(),
            None => self.card,
        }
    }

    /// Where it is, for the line below the title.  `hidden` says that the
    /// advanced settings don't show at the moment.
    pub fn place(&self, hidden: bool) -> String {
        let part = match self.section {
            Some(section) => section.label(),
            None if self.row.is_some() => self.card,
            None => "",
        };
        let mut place = if self.is_page() { "Page".to_owned() } else { self.page.title().to_owned() };
        if !part.is_empty() && part != self.title() {
            place = format!("{place} · {part}");
        }
        if self.advanced && hidden {
            place.push_str(" · Advanced");
        }
        place
    }

    fn is_page(&self) -> bool {
        self.card.is_empty() && self.row.is_none()
    }

    /// Get the page ready for it.  Returns the place to scroll to, if it is
    /// not the page as a whole.
    pub fn prepare(&self, ctx: &mut PageCtx<'_>) -> Option<Spot> {
        ctx.prefs.advanced |= self.advanced;
        if let Some(section) = self.section {
            ctx.state.personalize.go(section);
        }
        if self.page == Page::Apps {
            // Not on the page of a single application.
            ctx.state.apps.open = None;
        }
        if self.page == Page::Developer && !self.is_page() {
            // The tab that its cards are on.
            ctx.state.diagnostics.tab = diagnostics::Tab::Connection;
        }
        // Lines that only some devices have.
        let class: &[DeviceClass] = match self.row {
            Some("Worn on") => &[DeviceClass::GenericTracker],
            Some("Turn off") => &[DeviceClass::Controller, DeviceClass::GenericTracker],
            _ => &[],
        };
        if let Some(device) = class.iter().find_map(|class| ctx.model.devices.iter().find(|d| d.descriptor.class == *class)) {
            ctx.state.devices.selected = Some(device.descriptor.id.0);
        }
        match self.row {
            Some(row) => Some(Spot::row(self.card, row)),
            None => (!self.is_page()).then(|| Spot::card(self.card)),
        }
    }
}

/// Everything there is, with the text it is found by besides its title.
fn all() -> impl Iterator<Item = (Hit, [&'static str; 3])> {
    let pages = Page::ALL.into_iter().map(|page| {
        (Hit { page, section: None, card: "", row: None, advanced: page.advanced() }, [page.subtitle(), "", ""])
    });
    let cards = CARDS.iter().flat_map(|card| {
        let hit = Hit { page: card.page, section: None, card: card.title, row: None, advanced: card.advanced || card.page.advanced() };
        let itself = card.words.map(|words| (hit, [words, card.page.title(), ""]));
        let rows = card.rows.iter().map(move |(row, words)| (Hit { row: Some(row), ..hit }, [*words, card.page.title(), card.title]));
        itself.into_iter().chain(rows)
    });
    let groups = personalize::groups().map(|(section, title, text)| {
        (Hit { page: Page::Personalize, section: Some(section), card: title, row: None, advanced: false }, text)
    });
    pages.chain(cards).chain(groups)
}

/// What a search finds, the best first: every word has to occur.  Nothing for
/// an empty search.
pub fn found(query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, Hit)> = all()
        .filter_map(|(hit, more)| {
            let title = hit.title().to_lowercase();
            let text = format!("{title} {}", more.join(" ").to_lowercase());
            if !words.iter().all(|word| text.contains(word)) {
                return None;
            }
            let starts = |text: &str| words.iter().all(|word| text.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(word)));
            let rank = match () {
                _ if title.starts_with(&query) => 0,
                _ if starts(&title) => 1,
                // "sound" before "background".
                _ if starts(&text) => 2,
                _ => 3,
            };
            Some((rank, hit))
        })
        .collect();
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

#[cfg(test)]
pub(super) mod tests;
