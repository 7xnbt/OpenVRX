//! Settings of what the headset shows: the surroundings when no application
//! runs, the play-area boundary, the dashboard, and where frames go.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// An sRGB colour, written `"#RRGGBB"` in the settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HexColor(pub [u8; 3]);

impl HexColor {
    /// Red, green and blue from 0 to 1 in linear light, as shaders want it.
    pub fn linear(self) -> [f32; 3] {
        self.0.map(|c| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    }
}

impl TryFrom<String> for HexColor {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        let digits = text.trim().trim_start_matches('#');
        match u32::from_str_radix(digits, 16) {
            Ok(v) if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Ok(HexColor([(v >> 16) as u8, (v >> 8) as u8, v as u8]))
            }
            _ => Err(format!("{text:?} is not a colour like #C1DAD6")),
        }
    }
}

impl From<HexColor> for String {
    fn from(color: HexColor) -> Self {
        let [r, g, b] = color.0;
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

/// The place the user stands in while no application draws one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvironmentConfig {
    /// Show it; off leaves an empty space in the horizon's colour.
    pub enabled: bool,
    /// Colour above the horizon, and all around while the place is off.
    /// This one, the ground and the grid are seen where there is no picture,
    /// see [`picture`](Self::picture).  (Files of earlier versions may still
    /// have a `sky` colour, `dunes` and `drawn`, the choice of a sky OpenVRX
    /// drew itself; they are ignored.)
    pub horizon: HexColor,
    /// Colour of the ground.
    pub ground: HexColor,
    /// Colour of the floor grid.
    pub grid: HexColor,
    /// Draw a grid on the ground.
    pub floor_grid: bool,
    /// Brightness, 1 is normal.
    pub brightness: f32,
    /// Panorama picture (2:1) of the user's own, shown instead of the
    /// background.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panorama: Option<PathBuf>,
    /// Which of [`BACKGROUNDS`] is shown.  Empty is none: then there are only
    /// the plain colours.  (Earlier versions showed SteamVR's backgrounds and
    /// had their file names in `steamvr_background`.)
    #[serde(alias = "steamvr_background", deserialize_with = "background_of_today")]
    pub background: String,
    /// Which size the picture has around the user.
    pub dome: DomeConfig,
}

/// OpenVRX's backgrounds by name, the default first.  The pictures are in
/// `openvrx_assets::backgrounds`.
pub const BACKGROUNDS: [&str; 6] = ["aurora", "mountain_night", "quiet_horizon", "blue_hour", "dunes", "morning_mist"];
/// The background that is shown unless the user chose another.
pub const DEFAULT_BACKGROUND: &str = BACKGROUNDS[0];

/// A background's name from a settings file.  The ones of SteamVR that earlier
/// versions showed become OpenVRX's of the same mood, and one nobody knows (any
/// more) the default.
pub fn background_of_today<'de, D: serde::Deserializer<'de>>(file: D) -> Result<String, D::Error> {
    let name = String::deserialize(file)?;
    Ok(match name.trim() {
        "" => String::new(),
        "aurorasky.png" => "aurora".to_owned(),
        "night_mountains.png" => "mountain_night".to_owned(),
        "transition_background.png" => "quiet_horizon".to_owned(),
        name => BACKGROUNDS.into_iter().find(|known| *known == name).unwrap_or(DEFAULT_BACKGROUND).to_owned(),
    })
}

impl EnvironmentConfig {
    /// The picture shown all around: the user's own panorama, else the
    /// background, which `included` finds by its name.  `None` when the place
    /// is off or has no background; then there are only plain colours.
    pub fn picture<P: From<PathBuf>>(&self, included: impl FnOnce(&str) -> Option<P>) -> Option<P> {
        if !self.enabled {
            return None;
        }
        self.panorama.clone().map(P::from).or_else(|| included(&self.background))
    }
}

impl Default for EnvironmentConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            horizon: HexColor([0, 0, 0]),
            ground: HexColor([0, 0, 0]),
            grid: HexColor([0x6D, 0x92, 0x9B]),
            floor_grid: true,
            brightness: 1.0,
            panorama: None,
            background: DEFAULT_BACKGROUND.to_owned(),
            dome: DomeConfig::default(),
        }
    }
}

// The boundary has a file of its own; its names stay reachable from here.
pub use crate::boundary::{
    BoundaryConfig, BoundaryPreset, BoundaryStyle, FloorLine, OutsideWarning, BOUNDARY_HEIGHT_RANGE, CEILING_HEIGHT, FADE_DISTANCE_RANGE,
    FILL_RANGE, FLOOR_LINE_WIDTH_RANGE, FULL_DISTANCE_RANGE, GRID_SIZE_RANGE, LINE_WIDTH_RANGE, OPACITY_RANGE, PATTERN_SPEED_RANGE,
    POST_SPACING_RANGE, REACH_RANGE, TOP_FADE_RANGE, WARNING_DISTANCE_RANGE,
};

/// Which colours of the user's theme the dashboard has.  What each of them
/// means for a look is decided there, in `Look::in_headset`.
pub use openvrx_brand::look::DashboardColors;

use crate::dashboard::DashboardLayout;
use crate::desktop::DesktopConfig;
use crate::dome::DomeConfig;

/// The dashboard in the headset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DashboardConfig {
    /// The system button opens it.
    pub enabled: bool,
    /// Distance from the user in metres.
    pub distance: f32,
    /// Size relative to the normal one.
    pub scale: f32,
    /// Height in metres relative to the normal one.
    pub height_offset: f32,
    /// 0 flat, 1 wrapped around the user.
    pub curvature: f32,
    /// Opacity of the panels.
    pub opacity: f32,
    /// How much the application behind it is darkened, 0 to 1.
    pub dim: f32,
    /// Length of the pointer's beam in metres.
    pub laser_length: f32,
    /// Show the time in the bar.
    pub clock: bool,
    /// Show the batteries in the bar.
    pub batteries: bool,
    /// Which colours of the app's theme it has.
    pub colors: DashboardColors,
    /// What it consists of.
    pub layout: DashboardLayout,
    /// The PC's desktop, and the pointer.
    pub desktop: DesktopConfig,
}

impl Default for DashboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            distance: 1.05,
            scale: 1.0,
            height_offset: 0.0,
            curvature: 0.35,
            opacity: 1.0,
            dim: 0.35,
            laser_length: 2.5,
            clock: true,
            batteries: true,
            colors: DashboardColors::Theme,
            layout: DashboardLayout::default(),
            desktop: DesktopConfig::default(),
        }
    }
}

/// Where the compositor sends its frames.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "name")]
pub enum OutputChoice {
    /// The headset, in whichever way it can be reached.
    #[default]
    Automatic,
    /// Nowhere; only the VR View shows what the headset would.
    Nothing,
    /// A window on the desktop, for testing.
    Window,
    /// Full screen on this monitor (`\\.\DISPLAY2`).
    Monitor(String),
}

/// Allowed environment brightness.
pub const BRIGHTNESS_RANGE: RangeInclusive<f32> = 0.0..=2.0;
/// Allowed dashboard distance in metres.
pub const DASHBOARD_DISTANCE_RANGE: RangeInclusive<f32> = 0.5..=3.0;
/// Allowed dashboard size.
pub const DASHBOARD_SCALE_RANGE: RangeInclusive<f32> = 0.5..=2.0;
/// Allowed dashboard height offset in metres.
pub const DASHBOARD_HEIGHT_RANGE: RangeInclusive<f32> = -0.75..=0.75;
/// Allowed beam length in metres.
pub const LASER_LENGTH_RANGE: RangeInclusive<f32> = 0.1..=10.0;
const FRACTION: RangeInclusive<f32> = 0.0..=1.0;

fn check(name: &str, value: f32, range: RangeInclusive<f32>) -> Result<(), String> {
    if range.contains(&value) {
        Ok(())
    } else {
        Err(format!("{name} {value} outside {range:?}"))
    }
}

impl EnvironmentConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        check("environment brightness", self.brightness, BRIGHTNESS_RANGE)?;
        self.dome.validate()
    }
}

impl DashboardConfig {
    /// Whether what it consists of was changed; the time and the batteries
    /// belong to that too.
    pub fn is_customized(&self) -> bool {
        self.layout != DashboardLayout::default() || !self.clock || !self.batteries
    }

    /// Take that back.  Its place, size and colours stay.
    pub fn reset_layout(&mut self) {
        (self.layout, self.clock, self.batteries) = (DashboardLayout::default(), true, true);
    }

    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        check("dashboard distance", self.distance, DASHBOARD_DISTANCE_RANGE)?;
        check("dashboard size", self.scale, DASHBOARD_SCALE_RANGE)?;
        check("dashboard height offset", self.height_offset, DASHBOARD_HEIGHT_RANGE)?;
        check("dashboard curvature", self.curvature, FRACTION)?;
        check("dashboard opacity", self.opacity, FRACTION)?;
        check("dashboard dimming", self.dim, FRACTION)?;
        check("pointer beam length", self.laser_length, LASER_LENGTH_RANGE)?;
        self.desktop.validate()
    }
}

/// Before `colors` the dashboard had a `mode`: "dark", which was written to
/// every file whether the user had chosen it or not, "light" and "app".  Only
/// "light" says something about its user, so that stays; the others are the
/// default now.  `text` is the whole settings file; the old key isn't written
/// again.
pub(crate) fn carry_over_old_mode(text: &str, dashboard: &mut DashboardConfig) {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct File {
        dashboard: Old,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Old {
        mode: Option<toml::Value>,
        colors: Option<toml::Value>,
    }
    // The file was read already, so this can only find other things odd.
    let Ok(File { dashboard: old }) = toml::from_str::<File>(text) else { return };
    if old.colors.is_none() && old.mode.as_ref().and_then(toml::Value::as_str) == Some("light") {
        dashboard.colors = DashboardColors::Light;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_mode_loads_and_does_not_keep_anybody_from_the_theme() {
        // A whole file as the version before wrote it.
        let new = toml::to_string_pretty(&crate::RuntimeConfig::default()).unwrap();
        let start = new.find("colors = \"theme\"").expect("the new key");
        let end = new.find("[dashboard.layout]").expect("its table");
        let after = end + new[end + 1..].find("\n[").expect("more tables") + 2;
        let old = |mode: &str| format!("{}mode = \"{mode}\"\n\n{}", &new[..start], &new[after..]);
        for (mode, colors) in [("dark", DashboardColors::Theme), ("app", DashboardColors::Theme), ("light", DashboardColors::Light)] {
            let text = old(mode);
            assert!(text.contains("batteries = true\nmode = ") && !text.contains("colors") && !text.contains("layout"), "{text}");
            let config = crate::parse(&text).unwrap();
            assert_eq!(config.dashboard, DashboardConfig { colors, ..Default::default() }, "{mode}");
            let again = toml::to_string_pretty(&config).unwrap();
            assert!(!again.contains("mode = \"dark\"") && !again.contains("mode = \"light\""), "{again}");
            assert_eq!(crate::parse(&again).unwrap(), config);
        }
        // What was chosen since counts.
        let both = "[dashboard]\nmode = \"light\"\ncolors = \"black\"\n";
        assert_eq!(crate::parse(both).unwrap().dashboard.colors, DashboardColors::Black);
    }

    #[test]
    fn the_layout_is_reset_without_the_rest() {
        let mut config = DashboardConfig { distance: 2.0, clock: false, colors: DashboardColors::Black, ..Default::default() };
        config.layout.shelf = false;
        assert!(config.is_customized());
        config.reset_layout();
        assert!(!config.is_customized());
        assert_eq!(config, DashboardConfig { distance: 2.0, colors: DashboardColors::Black, ..Default::default() });
    }

    #[test]
    fn colours_are_readable_in_the_file() {
        let text = toml::to_string(&EnvironmentConfig::default()).unwrap();
        assert!(text.contains("ground = \"#000000\""), "{text}");
        assert_eq!(toml::from_str::<EnvironmentConfig>(&text).unwrap(), EnvironmentConfig::default());
        for bad in ["red", "#12345", "#12345G", "#+12345", ""] {
            assert!(HexColor::try_from(bad.to_owned()).is_err(), "{bad}");
        }
        assert_eq!(HexColor([255, 0, 0]).linear(), [1.0, 0.0, 0.0]);
        assert!((HexColor([188, 188, 188]).linear()[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn outputs_survive_the_file() {
        #[derive(Serialize, Deserialize)]
        struct File {
            output: OutputChoice,
        }
        for output in [OutputChoice::Automatic, OutputChoice::Window, OutputChoice::Monitor(r"\\.\DISPLAY2".into())] {
            let text = toml::to_string(&File { output: output.clone() }).unwrap();
            assert_eq!(toml::from_str::<File>(&text).unwrap().output, output, "{text}");
        }
    }

    #[test]
    fn impossible_values_are_refused() {
        assert!(DashboardConfig::default().validate().is_ok());
        assert!(DashboardConfig { distance: 0.0, ..Default::default() }.validate().is_err());
        assert!(DashboardConfig { opacity: f32::NAN, ..Default::default() }.validate().is_err());
        assert!(BoundaryConfig { height: 99.0, ..Default::default() }.validate().is_err());
        assert!(EnvironmentConfig { brightness: -1.0, ..Default::default() }.validate().is_err());
    }

    #[test]
    fn the_background_is_shown_unless_the_user_chose_otherwise() {
        let included = |name: &str| (!name.is_empty()).then(|| PathBuf::from("included").join(name));
        let stock = EnvironmentConfig::default();
        assert_eq!(stock.picture(included), Some(PathBuf::from("included").join("aurora")));
        assert_eq!(EnvironmentConfig { background: String::new(), ..stock.clone() }.picture(included), None, "there are plain colours");
        let own = EnvironmentConfig { panorama: Some("hall.jpg".into()), ..stock.clone() };
        assert_eq!(own.picture(included), Some(PathBuf::from("hall.jpg")));
        assert_eq!(EnvironmentConfig { enabled: false, ..own }.picture(included), None);
        let older: EnvironmentConfig = toml::from_str("brightness = 0.5").unwrap();
        assert_eq!(older.background, DEFAULT_BACKGROUND);
    }

    #[test]
    fn who_had_a_background_of_steamvr_gets_the_one_of_the_same_mood() {
        // A whole file as earlier versions wrote it, the oldest with the
        // choice of a sky OpenVRX drew itself.
        let new = toml::to_string_pretty(&crate::RuntimeConfig::default()).unwrap();
        assert!(new.contains("\nbackground = \"aurora\"\n"), "{new}");
        for (name, now) in [
            ("aurorasky.png", "aurora"),
            ("night_mountains.png", "mountain_night"),
            ("transition_background.png", "quiet_horizon"),
            ("beach.png", "aurora"),
            ("", ""),
        ] {
            let old = new.replacen("background = \"aurora\"", &format!("drawn = true\nsteamvr_background = \"{name}\""), 1);
            let config = crate::parse(&old).unwrap();
            assert_eq!(config.environment, EnvironmentConfig { background: now.to_owned(), ..Default::default() }, "{name}");
            let again = toml::to_string_pretty(&config).unwrap();
            assert!(!again.contains("steamvr_background") && !again.contains("drawn"), "{again}");
            assert_eq!(crate::parse(&again).unwrap(), config);
        }
        // A picture of the user's own stays, and so does every new choice.
        let own: EnvironmentConfig = toml::from_str("panorama = \"hall.jpg\"\nsteamvr_background = \"night_mountains.png\"").unwrap();
        assert_eq!((own.panorama, own.background.as_str()), (Some("hall.jpg".into()), "mountain_night"));
        for name in BACKGROUNDS {
            assert_eq!(toml::from_str::<EnvironmentConfig>(&format!("background = \"{name}\"")).unwrap().background, name);
        }
    }

    #[test]
    fn the_ground_and_horizon_are_black_and_old_sky_and_dunes_are_ignored() {
        let stock = EnvironmentConfig::default();
        assert_eq!((stock.horizon, stock.ground), (HexColor([0, 0, 0]), HexColor([0, 0, 0])));
        // A whole file of an earlier version, with the sky's colour and the
        // dunes that are gone now.
        let mut text = toml::to_string_pretty(&crate::RuntimeConfig::default()).unwrap();
        let old = "sky = \"#ACD1E9\"\ndunes = true\nhorizon = \"#F5FAFA\"\n";
        text = text.replacen("horizon = \"#000000\"\n", old, 1);
        assert!(text.contains("[environment]\nenabled = true\nsky = "), "{text}");
        let config = crate::parse(&text).unwrap();
        assert_eq!((config.environment.horizon, config.environment.ground), (HexColor([0xF5, 0xFA, 0xFA]), HexColor([0, 0, 0])));
    }
}
