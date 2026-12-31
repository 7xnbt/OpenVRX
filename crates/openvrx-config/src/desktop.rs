//! The PC's desktop in the headset: where it is once it was taken off the
//! dashboard, how large it is there, and how the pointer that is its mouse
//! behaves.
//!
//! In the settings file:
//!
//! ```toml
//! [dashboard.desktop]
//! steadiness = "high"
//! scroll_reversed = true
//!
//! [dashboard.desktop.detached]
//! width = 1.4
//! follow = true
//! ```

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// How much of a hand's trembling the pointer leaves out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Steadiness {
    /// It is exactly where the hand points.
    Off,
    /// A little, for calm hands.
    Low,
    /// Enough for most people.
    #[default]
    Normal,
    /// A lot.
    High,
}

impl Steadiness {
    /// All of them, from none to the most.
    pub const ALL: [Steadiness; 4] = [Steadiness::Off, Steadiness::Low, Steadiness::Normal, Steadiness::High];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Steadiness::Off => "Off",
            Steadiness::Low => "Low",
            Steadiness::Normal => "Normal",
            Steadiness::High => "High",
        }
    }

    /// What it does, for people.
    pub fn detail(self) -> &'static str {
        match self {
            Steadiness::Off => "The pointer is exactly where the hand points",
            Steadiness::Low => "Takes out a little of the hand's trembling",
            Steadiness::Normal => "Takes out trembling and holds still for a click",
            Steadiness::High => "Holds as still as it can, and starts to move a little later",
        }
    }
}

/// The large screen in front of the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TheaterScreen {
    /// Metres from the eye.
    pub distance: f32,
    /// Its width in metres with a usual wide picture (16:9).  A taller one,
    /// such as that of an upright monitor, gets the same area.
    pub width: f32,
    /// 0 flat, 1 bent so much that all of it is equally far away.
    pub curvature: f32,
}

impl Default for TheaterScreen {
    fn default() -> Self {
        Self { distance: 3.2, width: 4.0, curvature: 0.3 }
    }
}

/// Where a detached desktop was put, seen from the user who looks at the
/// dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DetachedPlace {
    /// Degrees from the middle of the dashboard, to the left.
    pub turn: f32,
    /// Metres above the eye.
    pub lift: f32,
    /// Metres away, along the floor.
    pub away: f32,
}

/// A desktop that stands in the room by itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DetachedScreen {
    /// Its width in metres with a usual wide picture (16:9).  A taller one,
    /// such as that of an upright monitor, gets the same area.
    pub width: f32,
    /// 0 flat, 1 bent so much that all of it is equally far away.
    pub curvature: f32,
    /// It comes along when the user turns or walks away from it.
    pub follow: bool,
    /// Where the user moved it to; beside the dashboard while nobody did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<DetachedPlace>,
}

impl Default for DetachedScreen {
    fn default() -> Self {
        Self { width: 1.0, curvature: 0.35, follow: false, place: None }
    }
}

/// The desktop above a controller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HandScreen {
    /// Its width in metres.
    pub width: f32,
    /// Degrees it leans back from the controller.
    pub lean: f32,
}

impl Default for HandScreen {
    fn default() -> Self {
        Self { width: 0.3, lean: 35.0 }
    }
}

/// The desktop in the headset and its pointer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopConfig {
    /// How much of the hand's trembling the pointer leaves out, everywhere on
    /// the dashboard.
    pub steadiness: Steadiness,
    /// How fast sticks and trackpads scroll, 1 is normal.
    pub scroll_speed: f32,
    /// Up scrolls down.
    pub scroll_reversed: bool,
    /// Opacity of a desktop that isn't on the dashboard.
    pub opacity: f32,
    /// A desktop that isn't on the dashboard stays in view while the
    /// dashboard is closed, over games too.
    pub stays: bool,
    /// Then it can be used right there: a hand that points at it and pulls
    /// the trigger selects it, and meanwhile the game doesn't get the buttons
    /// of that hand.
    pub usable_in_games: bool,
    /// The theater's screen.
    pub theater: TheaterScreen,
    /// The detached one.
    pub detached: DetachedScreen,
    /// The one on a controller.
    pub hand: HandScreen,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            steadiness: Steadiness::Normal,
            scroll_speed: 1.0,
            scroll_reversed: false,
            opacity: 1.0,
            stays: true,
            usable_in_games: true,
            theater: TheaterScreen::default(),
            detached: DetachedScreen::default(),
            hand: HandScreen::default(),
        }
    }
}

/// Allowed speed of scrolling.
pub const SCROLL_SPEED_RANGE: RangeInclusive<f32> = 0.25..=3.0;
/// Allowed opacity of a desktop that isn't on the dashboard; less, and nobody
/// would find it again.
pub const SCREEN_OPACITY_RANGE: RangeInclusive<f32> = 0.2..=1.0;
/// Allowed distance of the theater's screen in metres.
pub const THEATER_DISTANCE_RANGE: RangeInclusive<f32> = 1.5..=8.0;
/// Allowed width of the theater's screen in metres.
pub const THEATER_WIDTH_RANGE: RangeInclusive<f32> = 1.5..=8.0;
/// Allowed width of a detached desktop in metres.
pub const DETACHED_WIDTH_RANGE: RangeInclusive<f32> = 0.3..=4.0;
/// Allowed distance of a detached desktop in metres.
pub const DETACHED_AWAY_RANGE: RangeInclusive<f32> = 0.4..=6.0;
/// How far below and above the eye the middle of a detached desktop may be,
/// in metres.
pub const DETACHED_LIFT_RANGE: RangeInclusive<f32> = -2.5..=5.0;
/// Allowed width of the desktop on a controller in metres.
pub const HAND_WIDTH_RANGE: RangeInclusive<f32> = 0.15..=0.7;
/// How far it may lean back, in degrees.
pub const HAND_LEAN_RANGE: RangeInclusive<f32> = -20.0..=90.0;
/// How far a screen can be bent.
pub const CURVATURE_RANGE: RangeInclusive<f32> = 0.0..=1.0;

impl DesktopConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, value: f32, range: RangeInclusive<f32>| {
            range.contains(&value).then_some(()).ok_or_else(|| format!("{name} {value} outside {range:?}"))
        };
        check("scrolling speed", self.scroll_speed, SCROLL_SPEED_RANGE)?;
        check("desktop opacity", self.opacity, SCREEN_OPACITY_RANGE)?;
        check("theater distance", self.theater.distance, THEATER_DISTANCE_RANGE)?;
        check("theater width", self.theater.width, THEATER_WIDTH_RANGE)?;
        check("theater curvature", self.theater.curvature, CURVATURE_RANGE)?;
        check("detached desktop width", self.detached.width, DETACHED_WIDTH_RANGE)?;
        check("detached desktop curvature", self.detached.curvature, CURVATURE_RANGE)?;
        if let Some(place) = &self.detached.place {
            check("detached desktop direction", place.turn, -180.0..=180.0)?;
            check("detached desktop height", place.lift, DETACHED_LIFT_RANGE)?;
            check("detached desktop distance", place.away, DETACHED_AWAY_RANGE)?;
        }
        check("width of the desktop on a controller", self.hand.width, HAND_WIDTH_RANGE)?;
        check("lean of the desktop on a controller", self.hand.lean, HAND_LEAN_RANGE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_before_has_the_desktop_as_it_was() {
        // A whole file as the version before wrote it: without these tables.
        let new = toml::to_string_pretty(&crate::RuntimeConfig::default()).unwrap();
        let start = new.find("[dashboard.desktop]").expect("its table");
        let end = new[start..].match_indices("\n[").map(|(at, _)| start + at + 1).find(|at| !new[*at..].starts_with("[dashboard.desktop"));
        let old = format!("{}{}", &new[..start], end.map_or("", |end| &new[end..]));
        assert!(!old.contains("steadiness") && old.contains("[dashboard.layout]"), "{old}");
        let config = crate::parse(&old).unwrap();
        assert_eq!(config, crate::RuntimeConfig::default());
        let desktop = &config.dashboard.desktop;
        // What was fixed before is the default now.
        assert_eq!((desktop.theater.distance, desktop.theater.width, desktop.hand.width, desktop.hand.lean), (3.2, 4.0, 0.3, 35.0));
        assert!(desktop.stays && desktop.opacity == 1.0 && !desktop.scroll_reversed);
    }

    #[test]
    fn a_file_from_before_lets_the_desktop_be_used_in_games() {
        // As the version before wrote its table: without that switch.
        let old: DesktopConfig = toml::from_str("steadiness = \"high\"\nopacity = 0.8\nstays = true\n\n[detached]\nwidth = 1.4\n").unwrap();
        assert!(old.usable_in_games && old.stays);
        assert_eq!((old.steadiness, old.opacity, old.detached.width), (Steadiness::High, 0.8, 1.4));
        let off: DesktopConfig = toml::from_str("usable_in_games = false").unwrap();
        assert_eq!(off, DesktopConfig { usable_in_games: false, ..DesktopConfig::default() });
    }

    #[test]
    fn every_setting_survives_the_file() {
        let own = DesktopConfig {
            steadiness: Steadiness::High,
            scroll_speed: 2.0,
            scroll_reversed: true,
            opacity: 0.6,
            stays: false,
            usable_in_games: false,
            theater: TheaterScreen { distance: 5.0, width: 6.0, curvature: 0.0 },
            detached: DetachedScreen { width: 1.5, curvature: 0.0, follow: true, place: Some(DetachedPlace { turn: 40.0, lift: 0.1, away: 1.4 }) },
            hand: HandScreen { width: 0.5, lean: 10.0 },
        };
        assert!(own.validate().is_ok());
        let mut config = crate::RuntimeConfig::default();
        config.dashboard.desktop = own.clone();
        assert_eq!(crate::parse(&toml::to_string_pretty(&config).unwrap()).unwrap().dashboard.desktop, own);
        // As the runtime sends it.
        assert_eq!(serde_json::from_str::<DesktopConfig>(&serde_json::to_string(&own).unwrap()).unwrap(), own);
        for steadiness in Steadiness::ALL {
            let text = format!("steadiness = \"{}\"", steadiness.label().to_lowercase());
            assert_eq!(toml::from_str::<DesktopConfig>(&text).unwrap().steadiness, steadiness);
        }
    }

    #[test]
    fn impossible_values_are_refused() {
        let refused = |change: fn(&mut DesktopConfig)| {
            let mut config = crate::RuntimeConfig::default();
            change(&mut config.dashboard.desktop);
            config.validate().is_err()
        };
        assert!(!refused(|_| {}));
        assert!(refused(|d| d.opacity = 0.0) && refused(|d| d.theater.width = f32::NAN) && refused(|d| d.hand.lean = 180.0));
        assert!(refused(|d| d.detached.place = Some(DetachedPlace { turn: 0.0, lift: 0.0, away: 0.0 })));
    }
}
