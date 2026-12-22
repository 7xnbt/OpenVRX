//! How the edge of the play area (SteamVR's "chaperone") looks and when it
//! appears.
//!
//! Every field has a default that draws what OpenVRX drew before the field
//! existed, so settings files written by older versions look the same.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::headset::HexColor;

/// What the walls of the boundary look like.
///
/// SteamVR offers "Grid (Dense)", "Grid (Medium)", "Grid (Sparse)", "Squares"
/// and "Floor only" (`collisionBounds.CollisionBoundsStyle` 0 to 4).  Its
/// three grids differ only in the size of the cells, which is
/// [`BoundaryConfig::grid_size`] here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryStyle {
    /// Lines of a grid from the floor to the configured height.
    #[default]
    Grid,
    /// Posts with a line at the top.
    Posts,
    /// No walls; only the line on the floor.
    Floor,
    /// Squares with gaps between them.
    Squares,
    /// A plain see-through wall with a line at the top.
    Wall,
}

impl BoundaryStyle {
    /// Every style, in the order the settings show them.
    pub const ALL: [BoundaryStyle; 5] =
        [BoundaryStyle::Grid, BoundaryStyle::Squares, BoundaryStyle::Posts, BoundaryStyle::Wall, BoundaryStyle::Floor];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            BoundaryStyle::Grid => "Grid",
            BoundaryStyle::Posts => "Posts",
            BoundaryStyle::Floor => "Floor only",
            BoundaryStyle::Squares => "Squares",
            BoundaryStyle::Wall => "Plain wall",
        }
    }

    /// Whether it has walls at all.
    pub fn has_walls(self) -> bool {
        self != BoundaryStyle::Floor
    }
}

/// How the line on the floor is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloorLine {
    /// One unbroken line.
    #[default]
    Solid,
    /// Dashes as long as four times their width.
    Dashed,
    /// Round dots.
    Dotted,
}

impl FloorLine {
    /// Every kind, in the order the settings show them.
    pub const ALL: [FloorLine; 3] = [FloorLine::Solid, FloorLine::Dashed, FloorLine::Dotted];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            FloorLine::Solid => "Solid",
            FloorLine::Dashed => "Dashed",
            FloorLine::Dotted => "Dotted",
        }
    }
}

/// The play-area boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoundaryConfig {
    /// Show it when the user comes close.
    pub enabled: bool,
    /// How the walls are drawn.
    pub style: BoundaryStyle,
    /// Colour of the walls.
    pub color: HexColor,
    /// Opacity of the walls at their strongest, 0 to 1.
    pub opacity: f32,
    /// Distance of the headset from the edge in metres at which it starts
    /// to appear (SteamVR's "activation distance").
    pub fade_distance: f32,
    /// Distance of the headset from the edge in metres at which it is fully
    /// there; 0 is at the edge itself.  Less than `fade_distance`.
    pub full_distance: f32,
    /// Height of the walls in metres.
    pub height: f32,
    /// Walls go up as far as anybody can look, whatever `height` says.
    pub to_ceiling: bool,
    /// Keep the line on the floor visible at any distance (SteamVR's
    /// "Always show floor bounds").
    pub floor_outline: bool,
    /// The headset makes the walls appear.
    pub headset: bool,
    /// Controllers make the walls appear.
    pub controllers: bool,
    /// Distance of a controller at which the walls start to appear; `None`
    /// is the headset's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_fade_distance: Option<f32>,
    /// How far along the edge somebody close to it makes it appear, in
    /// metres beyond their own distance.
    pub reach: f32,
    /// Size of a cell of the grid and of the squares, in metres (SteamVR's
    /// dense, medium and sparse grids are about 0.2, 0.34 and 0.6).
    pub grid_size: f32,
    /// Distance between posts in metres.
    pub post_spacing: f32,
    /// Width of the lines on the walls in metres.
    pub line_width: f32,
    /// How the line on the floor is drawn.
    pub floor_line: FloorLine,
    /// Width of the line on the floor in metres.
    pub floor_line_width: f32,
    /// Colour of the line on the floor; `None` is the walls' colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor_color: Option<HexColor>,
    /// Opacity of the line on the floor; `None` is the walls'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor_opacity: Option<f32>,
    /// Colour of the posts; `None` is the walls' colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_color: Option<HexColor>,
    /// Show the whole boundary while the dashboard is open.
    pub in_dashboard: bool,
    /// A cross on the floor in the middle of the play area.
    pub center_marker: bool,
    /// An arrow on the floor that points to the play area's front.
    pub forward_marker: bool,
    /// The rectangle of the play area on the floor (SteamVR's "play space").
    pub play_area: bool,
    /// Colour of the markers and the play-area rectangle; `None` is the
    /// floor line's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker_color: Option<HexColor>,
    /// What happens when the headset is outside the boundary.
    pub outside: OutsideWarning,
}

/// The warning while the headset is outside the boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutsideWarning {
    /// Draw the whole boundary in `color` meanwhile.
    pub recolor: bool,
    /// The warning colour.
    pub color: HexColor,
    /// Play Windows' warning sound when the headset leaves.
    pub sound: bool,
}

impl Default for OutsideWarning {
    fn default() -> Self {
        Self { recolor: false, color: HexColor([0xD5, 0x61, 0x5C]), sound: false }
    }
}

impl Default for BoundaryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            style: BoundaryStyle::Grid,
            color: HexColor([0xAC, 0xD1, 0xE9]),
            opacity: 0.8,
            fade_distance: 0.7,
            full_distance: 0.0,
            height: 2.0,
            to_ceiling: false,
            floor_outline: false,
            headset: true,
            controllers: true,
            controller_fade_distance: None,
            reach: 1.3,
            grid_size: 0.34,
            post_spacing: 0.5,
            line_width: 0.01,
            floor_line: FloorLine::Solid,
            floor_line_width: 0.0225,
            floor_color: None,
            floor_opacity: None,
            post_color: None,
            in_dashboard: false,
            center_marker: false,
            forward_marker: false,
            play_area: false,
            marker_color: None,
            outside: OutsideWarning::default(),
        }
    }
}

/// Allowed distance at which the boundary appears, in metres.
pub const FADE_DISTANCE_RANGE: RangeInclusive<f32> = 0.1..=3.0;
/// Allowed distance at which it is fully there, in metres.
pub const FULL_DISTANCE_RANGE: RangeInclusive<f32> = 0.0..=2.9;
/// Allowed boundary height in metres.
pub const BOUNDARY_HEIGHT_RANGE: RangeInclusive<f32> = 0.2..=4.0;
/// Height of walls that go up to the ceiling, in metres: more than anybody
/// close to a wall can see the top of.
pub const CEILING_HEIGHT: f32 = 50.0;
/// Allowed reach along the edge in metres.
pub const REACH_RANGE: RangeInclusive<f32> = 0.3..=10.0;
/// Allowed size of a grid cell in metres.
pub const GRID_SIZE_RANGE: RangeInclusive<f32> = 0.1..=2.0;
/// Allowed distance between posts in metres.
pub const POST_SPACING_RANGE: RangeInclusive<f32> = 0.1..=3.0;
/// Allowed width of the lines on the walls in metres.
pub const LINE_WIDTH_RANGE: RangeInclusive<f32> = 0.002..=0.1;
/// Allowed width of the line on the floor in metres.
pub const FLOOR_LINE_WIDTH_RANGE: RangeInclusive<f32> = 0.005..=0.2;
const FRACTION: RangeInclusive<f32> = 0.0..=1.0;

fn check(name: &str, value: f32, range: RangeInclusive<f32>) -> Result<(), String> {
    if range.contains(&value) {
        Ok(())
    } else {
        Err(format!("{name} {value} outside {range:?}"))
    }
}

impl BoundaryConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        check("boundary opacity", self.opacity, FRACTION)?;
        check("boundary fade distance", self.fade_distance, FADE_DISTANCE_RANGE)?;
        check("boundary full distance", self.full_distance, FULL_DISTANCE_RANGE)?;
        if self.full_distance >= self.fade_distance {
            return Err(format!(
                "the boundary is fully there at {} m, which isn't closer than where it starts to appear ({} m)",
                self.full_distance, self.fade_distance
            ));
        }
        if let Some(distance) = self.controller_fade_distance {
            check("controllers' fade distance", distance, FADE_DISTANCE_RANGE)?;
        }
        check("boundary height", self.height, BOUNDARY_HEIGHT_RANGE)?;
        check("boundary reach", self.reach, REACH_RANGE)?;
        check("grid size", self.grid_size, GRID_SIZE_RANGE)?;
        check("post spacing", self.post_spacing, POST_SPACING_RANGE)?;
        check("line width", self.line_width, LINE_WIDTH_RANGE)?;
        check("floor line width", self.floor_line_width, FLOOR_LINE_WIDTH_RANGE)?;
        if let Some(opacity) = self.floor_opacity {
            check("floor line opacity", opacity, FRACTION)?;
        }
        Ok(())
    }

    /// Height of the walls as drawn, in metres.
    pub fn wall_height(&self) -> f32 {
        if self.to_ceiling {
            CEILING_HEIGHT
        } else {
            self.height
        }
    }

    /// Distance of a controller at which the walls start to appear.
    pub fn controller_distance(&self) -> f32 {
        self.controller_fade_distance.unwrap_or(self.fade_distance)
    }

    /// Colour of the line on the floor.
    pub fn floor_line_color(&self) -> HexColor {
        self.floor_color.unwrap_or(self.color)
    }

    /// Opacity of the line on the floor.
    pub fn floor_line_opacity(&self) -> f32 {
        self.floor_opacity.unwrap_or(self.opacity)
    }

    /// Colour of the posts.
    pub fn posts_color(&self) -> HexColor {
        self.post_color.unwrap_or(self.color)
    }

    /// Colour of the markers.
    pub fn markers_color(&self) -> HexColor {
        self.marker_color.unwrap_or_else(|| self.floor_line_color())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_before_these_settings_looks_the_same() {
        // What version 0.1 wrote, with a colour of the user's own.
        let old = "enabled = true\nstyle = \"posts\"\ncolor = \"#112233\"\nopacity = 0.5\nfade_distance = 1.0\n\
                   height = 2.5\nfloor_outline = true\n";
        let config: BoundaryConfig = toml::from_str(old).unwrap();
        assert_eq!(config.style, BoundaryStyle::Posts);
        assert_eq!(config.floor_line_color(), HexColor([0x11, 0x22, 0x33]), "the floor line keeps the walls' colour");
        assert_eq!(config.posts_color(), HexColor([0x11, 0x22, 0x33]));
        assert_eq!(config.floor_line_opacity(), 0.5);
        assert_eq!(config.controller_distance(), 1.0);
        assert_eq!(config.wall_height(), 2.5);
        let new = BoundaryConfig { style: BoundaryStyle::Posts, color: HexColor([0x11, 0x22, 0x33]), ..Default::default() };
        assert_eq!(
            BoundaryConfig { opacity: 0.5, fade_distance: 1.0, height: 2.5, floor_outline: true, ..new },
            config,
            "nothing else is set"
        );
        assert!(config.validate().is_ok());
    }

    #[test]
    fn every_setting_survives_the_file() {
        let config = BoundaryConfig {
            enabled: false,
            style: BoundaryStyle::Squares,
            color: HexColor([1, 2, 3]),
            opacity: 0.25,
            fade_distance: 1.5,
            full_distance: 0.4,
            height: 3.0,
            to_ceiling: true,
            floor_outline: true,
            headset: false,
            controllers: false,
            controller_fade_distance: Some(0.3),
            reach: 2.5,
            grid_size: 0.6,
            post_spacing: 1.25,
            line_width: 0.02,
            floor_line: FloorLine::Dotted,
            floor_line_width: 0.05,
            floor_color: Some(HexColor([4, 5, 6])),
            floor_opacity: Some(0.75),
            post_color: Some(HexColor([7, 8, 9])),
            in_dashboard: true,
            center_marker: true,
            forward_marker: true,
            play_area: true,
            marker_color: Some(HexColor([10, 11, 12])),
            outside: OutsideWarning { recolor: true, color: HexColor([13, 14, 15]), sound: true },
        };
        assert!(config.validate().is_ok());
        let text = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<BoundaryConfig>(&text).unwrap(), config, "{text}");
        let text = toml::to_string(&BoundaryConfig::default()).unwrap();
        assert_eq!(toml::from_str::<BoundaryConfig>(&text).unwrap(), BoundaryConfig::default(), "{text}");
        for style in BoundaryStyle::ALL {
            let text = toml::to_string(&BoundaryConfig { style, ..Default::default() }).unwrap();
            assert_eq!(toml::from_str::<BoundaryConfig>(&text).unwrap().style, style);
        }
    }

    #[test]
    fn impossible_boundaries_are_refused() {
        let bad = |config: BoundaryConfig| config.validate().is_err();
        assert!(bad(BoundaryConfig { full_distance: 0.7, ..Default::default() }), "full where it starts");
        assert!(bad(BoundaryConfig { grid_size: 0.0, ..Default::default() }));
        assert!(bad(BoundaryConfig { line_width: f32::NAN, ..Default::default() }));
        assert!(bad(BoundaryConfig { controller_fade_distance: Some(9.0), ..Default::default() }));
        assert!(bad(BoundaryConfig { floor_opacity: Some(2.0), ..Default::default() }));
        assert!(bad(BoundaryConfig { reach: 0.0, ..Default::default() }));
        assert!(bad(BoundaryConfig { post_spacing: 50.0, ..Default::default() }));
        assert!(bad(BoundaryConfig { floor_line_width: 1.0, ..Default::default() }));
        assert_eq!(BoundaryConfig { to_ceiling: true, ..Default::default() }.wall_height(), CEILING_HEIGHT);
    }
}
