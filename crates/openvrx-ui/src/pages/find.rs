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
    card(Page::General, "Starting", "open at sign-in launch at login start vr when openvrx opens start the runtime with openvrx open minimized", &[]),
    card(Page::General, "Power", "turn base stations on and off turn devices off on exit when openvrx ends turn unused devices off", &[]),
    card(Page::General, "Appearance", "light or dark automatic theme text size", &[]),
    card(Page::General, "Updates", "check for updates automatically newer version outdated download install", &[]),
    card(Page::Room, "Your play area", "room setup set up again roomscale standing seated floor height calibrate center guardian chaperone", &[]),
    card(
        Page::Room,
        "Boundary",
        "boundary in the headset chaperone guardian walls grid bounds style look",
        &[
            ("Show the boundary", "chaperone guardian walls off disable hide"),
            ("Preset", "boundary chaperone ready-made looks style"),
            ("Color", "boundary chaperone walls colour"),
            ("Opacity", "boundary chaperone walls transparent see through"),
            ("Up to the ceiling", "boundary chaperone walls height tall"),
            ("Height", "boundary chaperone walls tall"),
            ("Fade at the top", "boundary walls"),
            ("Line along the top", "boundary walls"),
            ("Pattern", "boundary grid dense medium sparse"),
            ("Cell size", "boundary grid lines"),
            ("Line width", "boundary grid lines thickness"),
            ("Fill", "boundary walls grid between lines"),
            ("Moving pattern", "boundary walls animation speed"),
        ],
    ),
    card(
        Page::Room,
        "When it appears",
        "boundary chaperone activation distance fade",
        &[
            ("Appears at", "boundary chaperone activation distance fade starts to appear at"),
            ("Headset", "boundary chaperone your head"),
            ("Controllers", "boundary chaperone your hands"),
            ("Fully visible at", "boundary chaperone distance fade fully there at"),
            ("Own distance for controllers", "boundary chaperone hands own distance for the hands"),
            ("Visible width", "boundary chaperone reach along the edge"),
            ("Soft ends", "boundary chaperone softness fade"),
            ("Show with the dashboard", "boundary chaperone while open"),
        ],
    ),
    card(
        Page::Room,
        "Warning",
        "boundary touch edge outside step over",
        &[
            ("Warn from", "boundary distance hand head color"),
            ("Color everything when outside", "warning color red whole boundary outside"),
            ("Warning color", "boundary colour outside"),
            ("Play a sound when outside", "boundary warning beep leave step over"),
        ],
    ),
    card(
        Page::Room,
        "Floor",
        "boundary line bounds outline ground markers",
        &[
            ("Always show the line", "always show it boundary floor bounds outline chaperone"),
            ("Style", "boundary floor line outline"),
            ("Width", "boundary floor line thickness"),
            ("Own color for the line", "boundary floor colour"),
            ("Own opacity for the line", "boundary floor transparent"),
            ("Glow", "boundary floor line light"),
            ("Fill the floor outside", "boundary"),
            ("Cross in the middle", "marker center floor"),
            ("Arrow to the front", "marker forward floor direction"),
            ("Outline of the play area", "marker rectangle dashed floor"),
        ],
    ),
    card(Page::Devices, "Plugged in", "usb hardware headset connected", &[]),
    lines(
        Page::Devices,
        "",
        false,
        &[
            ("Use in games", "available to apps device hide disable activate"),
            ("Worn on", "tracker role foot waist chest elbow knee manage trackers full body"),
            ("Turn off", "controller tracker power sleep"),
        ],
    ),
    card(
        Page::Devices,
        "Power",
        "battery sleep standby idle power and vibration",
        &[
            ("Turn devices off on exit", "controllers trackers power when openvrx ends quit sleep"),
            ("Turn unused devices off", "controllers trackers power idle minutes after sleep battery only while no game runs"),
            ("Pause when the headset lies still", "headset lying still counts as taken off idle proximity sensor pause seconds after"),
            ("Pause when the PC is locked", "pause vr when the computer is locked lock screen windows"),
            ("Close OpenVRX when unused", "exit openvrx quit automatically idle minutes"),
        ],
    ),
    card(
        Page::Devices,
        "Controllers",
        "joystick gamepad",
        &[
            ("Vibration", "haptics rumble controllers"),
            ("Thumbstick dead zone", "deadzone joystick drift stick controllers"),
        ],
    ),
    card(Page::Bluetooth, "Base stations", "lighthouse list channel identify name this pc's bluetooth adapter state", &[]),
    card(
        Page::Bluetooth,
        "Power",
        "lighthouse sleep standby base station power management",
        &[
            ("Turn base stations on and off", "lighthouse power management sleep standby wake automatically by hand"),
            ("When not in use", "base stations lighthouse when openvrx ends sleep standby"),
        ],
    ),
    card(
        Page::Video,
        "Picture",
        "output display screen",
        &[
            ("Refresh rate", "hz hertz fps 90 120 144"),
            ("Render resolution", "supersampling ss scale pixels sharpness quality"),
            ("Fixed foveated rendering", "ffr performance edges variable rate shading vrs"),
            ("Send the picture to", "output display monitor direct mode window headset screen frame budget milliseconds ms"),
        ],
    ),
    card(
        Page::Video,
        "View",
        "fov world size",
        &[
            ("Eye distance (IPD)", "ipd adjustment override interpupillary pupil lenses manual millimetres mm offset"),
            ("Field of view", "fov narrower width"),
            ("World scale", "size of the world bigger smaller giant"),
            ("Combine eyes", "vr view mirror window both one picture wide field of view fov side by side"),
        ],
    ),
    card(
        Page::Video,
        "Smoothness",
        "frame timing late missed frames stutter throttling",
        &[
            ("Motion smoothing", "asw spacewarp interpolation half rate stutter strength"),
            ("Frame rate limit", "frame rate cap fps throttling throttle half rate lock"),
            ("Smooth late frames", "asynchronous reprojection asw atw async timewarp judder stutter"),
            ("Fade out when a game hangs", "fade to the surroundings when a game hangs freeze crash loading stops"),
        ],
    ),
    card(
        Page::Video,
        "Color",
        "colour colors grading filter look preset natural vivid warm cool soft black and white picture",
        &[
            ("Brightness", "picture headset exposure darker brighter light"),
            ("Contrast", "picture headset"),
            ("Saturation", "picture headset color colour vivid vibrance black white"),
            ("Warmth", "picture headset white balance color temperature night blue light"),
            ("Gamma", "picture headset dark parts shadows black"),
            ("Tint", "picture headset green magenta white balance"),
        ],
    ),
    card(Page::Audio, "Speakers", "headphones output playback sound volume device", &[]),
    card(Page::Audio, "Microphone", "mic input recording voice device", &[]),
    card(
        Page::Audio,
        "Dashboard",
        "dashboard sounds audio click",
        &[("Dashboard sounds", "click button beep tone feedback audio effects mute silent on off volume loudness louder quieter")],
    ),
    card(
        Page::Audio,
        "Switching",
        "audio sound switch behavior",
        &[
            ("Switch to the headset", "follow the headset audio sound default speakers microphone automatically"),
            ("Switch back afterwards", "give windows the desktop its devices back audio sound restore default exit"),
            ("Also play on the PC", "mirror to desktop mirror on audio sound speakers stream second device"),
        ],
    ),
    card(
        Page::Camera,
        "Camera",
        "headset camera passthrough room view status use",
        &[
            ("Use the camera", "enable the camera passthrough room view on off"),
            ("Show with a double-click", "double-click the system button camera passthrough room view shortcut"),
            ("Behind the dashboard", "camera passthrough room"),
            ("Near the boundary", "camera passthrough chaperone edge"),
        ],
    ),
    card(
        Page::Camera,
        "Look",
        "camera passthrough",
        &[
            ("View", "show it camera all around screen room view 3d 2d"),
            ("Opacity", "camera passthrough transparent"),
            ("Room distance", "distance of the room walls and things camera depth near far 3d"),
            ("Eyes", "camera left right stereo"),
            ("Brightness", "camera passthrough"),
            ("Contrast", "camera passthrough"),
            ("Color", "camera passthrough saturation black white"),
            ("Automatic exposure", "camera light"),
            ("Frame rate", "camera hz"),
        ],
    ),
    card(
        Page::Dashboard,
        "Position",
        "dashboard place",
        &[
            ("Open with the system button", "system button opens it dashboard disable off"),
            ("Opens on", "dashboard opens on library desktop last page start"),
            ("Distance", "dashboard near far closer"),
            ("Size", "dashboard scale bigger smaller"),
            ("Height", "dashboard position up down"),
            ("Curvature", "dashboard curved flat"),
        ],
    ),
    card(
        Page::Dashboard,
        "Look",
        "dashboard appearance",
        &[
            ("Colors", "dashboard theme dark light colours"),
            ("Opacity", "dashboard transparent"),
            ("Dim the game", "dim the application dashboard darker background"),
        ],
    ),
    card(
        Page::Dashboard,
        "Pointer",
        "dashboard laser beam mouse aim",
        &[
            ("Length", "pointer length dashboard laser beam"),
            ("Steadiness", "pointer steadiness dashboard laser shaky jitter tremble smoothing stabilization aim"),
            ("Scrolling speed", "dashboard stick trackpad wheel faster slower"),
            ("Reverse scrolling", "dashboard natural scroll direction invert"),
        ],
    ),
    card(
        Page::Dashboard,
        "Library",
        "dashboard games",
        &[
            ("Tiles", "dashboard library size games small large"),
            ("Pictures", "dashboard library covers wide upright"),
            ("Recent games on top", "recent ones on top dashboard library shelf"),
        ],
    ),
    card(
        Page::Dashboard,
        "Desktop outside the dashboard",
        "detached desktop theater and hand monitor screen move float window",
        &[
            ("Opacity", "desktop opacity monitor transparent see through"),
            ("Keep in view", "desktop monitor pin stay in game overlay"),
            ("Use it in games", "use it while the dashboard is closed desktop monitor click point select overlay while playing"),
            ("Width", "detached width desktop monitor size bigger smaller"),
            ("Curvature", "detached curvature desktop monitor curved flat"),
            ("Follow me", "come along when i turn away desktop monitor pin world"),
            ("Theater distance", "desktop monitor cinema big screen near far"),
            ("Theater width", "desktop monitor cinema big screen size bigger"),
            ("Theater curvature", "desktop monitor cinema big screen curved flat"),
            ("Width on a hand", "desktop monitor controller wrist size"),
            ("Tilt on a hand", "lean on a hand desktop monitor controller wrist angle"),
        ],
    ),
    card(
        Page::Dashboard,
        "Layout",
        "preview arrange reset on the bar bottom bar quick settings",
        &[
            ("Side buttons", "dashboard buttons beside the panel rail sidebar order hide left right"),
            ("Monitors", "dashboard bottom bar on the bar desktop screens"),
            ("Running game", "dashboard bottom bar on the bar playing picture"),
            ("Other programs", "dashboard bottom bar on the bar overlays"),
            ("Recenter", "dashboard bottom bar on the bar reset seated position"),
            ("Camera", "dashboard bottom bar on the bar passthrough"),
            ("Time", "dashboard bottom bar on the bar clock"),
            ("Batteries", "dashboard bottom bar on the bar battery level"),
            ("Sound", "dashboard bottom bar on the bar volume"),
        ],
    ),
    card(
        Page::Apps,
        "Running",
        "games now quit",
        &[("Close the running game when another starts", "close the game that is running switch games quit automatically")],
    ),
    card(Page::Apps, "Library", "games start launch add program", &[]),
    card(
        Page::Apps,
        "Apps with their own settings",
        "applications per game resolution frame rate profile bindings controller",
        &[("Import from SteamVR", "per game settings copy bindings"), ("Add an app by its key", "steam number application profile")],
    ),
    card(Page::Apps, "Games started elsewhere", "steam shortcut openvr openxr", &[]),
    card(
        Page::Startup,
        "Startup",
        "launch boot begin shutdown exit quit close",
        &[
            ("Start VR when OpenVRX opens", "start the runtime with openvrx launch automatically"),
            ("Open minimized", "start taskbar tray hidden"),
            ("Stop VR when OpenVRX closes", "stop the runtime on exit quit close shutdown keep running"),
            ("Startup animation", "start-up splash logo intro"),
            ("Show the guide next time", "show getting started guide help tutorial welcome"),
        ],
    ),
    lines(Page::Startup, "Startup", false, &[("Open at sign-in", "launch at login autostart boot windows sign in automatically")]),
    card(
        Page::Startup,
        "Games made for SteamVR",
        "openvr openxr runtime default compatibility steam",
        &[
            ("Act as SteamVR", "act as steamvr while openvrx runs openvr runtime default games steam replace"),
            ("Games start VR", "games start the runtime launch automatically steam"),
            ("Keep SteamVR from starting", "block prevent vrserver"),
            ("Warn when SteamVR is running", "warn when steamvr runs too warning notification conflict"),
        ],
    ),
    card(Page::SteamVr, "Import boundary", "chaperone guardian walls play area room setup copy take over from steamvr", &[]),
    card(Page::SteamVr, "Import controller bindings", "input buttons profiles workshop copy take over from steamvr", &[]),
    card(
        Page::SteamVr,
        "Import settings",
        "copy take over vrsettings from steamvr",
        &[("For everything", "import resolution motion smoothing"), ("For single apps", "for single applications import per game settings")],
    ),
    card(Page::SteamVr, "OpenVRX and SteamVR", "act as replace drivers", &[]),
    card(
        Page::Tracking,
        headset::TITLE,
        "lighthouse base stations vive index controllers mixed other headset calibrate calibration space line up align offset",
        &[],
    ),
    card(
        Page::Tracking,
        "Smooth tracking",
        "filtering jitter smoothing outliers noise",
        &[(
            "Strength",
            "filter tracking smoothing jitter shake prediction latency lookahead cutoff noise outliers jump strong light tremor hold still steady aim bridge lost dropouts full body per device",
        )],
    ),
    card(Page::Tracking, "Live quality", "tracking jitter latency measure", &[]),
    card(Page::Tracking, "Benchmarks", "filter accuracy latency test", &[]),
    card(
        Page::Drivers,
        "SteamVR drivers",
        "headset plugin folder",
        &[
            ("Use SteamVR's drivers", "native disable off"),
            ("Several drivers at once", "activatemultipledrivers mix trackers other headset"),
            ("Warn when a headset's driver is off", "tell me when a headset's driver is off notification unused"),
            ("Look for unregistered drivers", "look for drivers nothing registered search find install"),
            ("Your own drivers", "drivers you added add folder manifest custom"),
        ],
    ),
    card(Page::Drivers, "Device sources", "where devices come from providers simulation", &[]),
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
        (Hit { page, section: None, card: "", row: None, advanced: page.advanced() }, [page.words(), page.subtitle(), ""])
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
