//! How the edge of the play area (SteamVR's "chaperone") looks and when it
//! appears.
//!
//! A settings file from an older version keeps every setting it has; what it
//! doesn't know yet gets the default.  Where a new field replaces something
//! that was fixed before, [`BoundaryPreset::Classic`] has the old value.
//!
//! [`pattern`] says what a point of the walls and the floor looks like, and
//! [`view`] draws a picture of it for the settings pages.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::headset::HexColor;

pub mod pattern;
mod presets;
pub mod view;

pub use presets::BoundaryPreset;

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
    /// Posts.
    Posts,
    /// No walls; only the line on the floor.
    Floor,
    /// Squares with gaps between them.
    Squares,
    /// A plain see-through wall.
    Wall,
    /// Round dots.
    Dots,
    /// The edges of hexagons.
    Hexagons,
    /// Lines from side to side.
    Lines,
    /// Slanted lines.
    Diagonal,
}

impl BoundaryStyle {
    /// Every style, in the order the settings show them.
    pub const ALL: [BoundaryStyle; 9] = [
        BoundaryStyle::Grid,
        BoundaryStyle::Squares,
        BoundaryStyle::Hexagons,
        BoundaryStyle::Dots,
        BoundaryStyle::Lines,
        BoundaryStyle::Diagonal,
        BoundaryStyle::Posts,
        BoundaryStyle::Wall,
        BoundaryStyle::Floor,
    ];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            BoundaryStyle::Grid => "Grid",
            BoundaryStyle::Posts => "Posts",
            BoundaryStyle::Floor => "Floor only",
            BoundaryStyle::Squares => "Squares",
            BoundaryStyle::Wall => "Plain wall",
            BoundaryStyle::Dots => "Dots",
            BoundaryStyle::Hexagons => "Hexagons",
            BoundaryStyle::Lines => "Lines",
            BoundaryStyle::Diagonal => "Diagonal",
        }
    }

    /// Whether it has walls at all.
    pub fn has_walls(self) -> bool {
        self != BoundaryStyle::Floor
    }

    /// Whether its pattern is made of cells of [`BoundaryConfig::grid_size`].
    pub fn has_cells(self) -> bool {
        !matches!(self, BoundaryStyle::Floor | BoundaryStyle::Posts | BoundaryStyle::Wall)
    }

    /// Whether there is a pattern on its walls at all, which can move and
    /// has something between its lines.
    pub fn has_pattern(self) -> bool {
        self.has_walls() && self != BoundaryStyle::Wall
    }

    /// Whether a moving pattern goes up; the others go along the walls.
    pub fn moves_up(self) -> bool {
        self == BoundaryStyle::Lines
    }

    /// How large the parts of its pattern are for every metre of
    /// [`BoundaryConfig::line_width`], as [`pattern::wall`] draws them: the
    /// lines, the posts, the dots, the space between the squares, or the line
    /// along the top of a plain wall.
    fn part_factor(self) -> f32 {
        match self {
            BoundaryStyle::Wall => 1.2,
            BoundaryStyle::Posts => 1.8,
            BoundaryStyle::Diagonal => 2.0,
            BoundaryStyle::Dots => 3.0,
            BoundaryStyle::Squares => 5.0,
            BoundaryStyle::Grid | BoundaryStyle::Hexagons | BoundaryStyle::Lines | BoundaryStyle::Floor => 1.0,
        }
    }

    /// The largest part of a cell those may be, so that there is a pattern
    /// left and the game can be seen between it.
    fn largest_part(self) -> f32 {
        match self {
            // They touch each other then.
            BoundaryStyle::Dots => 0.7,
            // The lines are closer to each other than a cell is wide.
            BoundaryStyle::Diagonal => 0.5 * std::f32::consts::FRAC_1_SQRT_2,
            BoundaryStyle::Wall | BoundaryStyle::Floor => f32::INFINITY,
            // As wide as the space between them.
            _ => 0.5,
        }
    }

    /// The size of the cells its pattern is made of: from post to post for
    /// posts.
    pub fn cell(self, grid_size: f32, post_spacing: f32) -> f32 {
        if self == BoundaryStyle::Posts {
            post_spacing
        } else {
            grid_size
        }
    }

    /// The width of the lines as it is drawn, in metres: the chosen one
    /// unless nothing would be left of cells of this size ([`Self::cell`]),
    /// or of the space between their lines.
    pub fn drawn_line_width(self, line_width: f32, cell: f32) -> f32 {
        line_width.min(cell * self.largest_part() / self.part_factor())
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
    /// Opacity of the walls at their strongest, 0 to 1.  Drawn with
    /// [`LEAST_OPACITY`] at least.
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
    /// Width of the lines on the walls in metres.  What some styles draw is
    /// larger by a fixed factor, dots three times for instance
    /// ([`BoundaryConfig::part_size`]).
    pub line_width: f32,
    /// How much of the wall is filled between the lines of its pattern, 0 to
    /// 0.5.
    pub fill: f32,
    /// The upper part of the walls over which they fade away, as a part of
    /// their height; 0 cuts them off.
    pub top_fade: f32,
    /// A fine line along the top of the walls.
    pub top_line: bool,
    /// How much of `reach` the walls take to fade away: 0 is a hard end, 1
    /// begins to fade right beside whoever made them appear.  The point of
    /// the edge that is nearest to them always has the full strength.
    pub softness: f32,
    /// How fast the pattern moves in metres a second; 0 is still.  It stands
    /// still too while the user wants less motion ([`wants_less_motion`]).
    pub pattern_speed: f32,
    /// How the line on the floor is drawn.
    pub floor_line: FloorLine,
    /// Width of the line on the floor in metres.
    pub floor_line_width: f32,
    /// Colour of the line on the floor; `None` is the walls' colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor_color: Option<HexColor>,
    /// Opacity of the line on the floor, and of what is beside it; `None` is
    /// the walls'.  Drawn with [`LEAST_OPACITY`] at least.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor_opacity: Option<f32>,
    /// Light on the floor beside the line, inside the room, 0 to 1.
    pub floor_glow: f32,
    /// How much of the floor beyond the line is filled, 0 to 1.
    pub outside_fill: f32,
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
    /// Closer to the edge than this the walls and the line turn into the
    /// colour of [`OutsideWarning`] around whoever is that close, in metres;
    /// 0 is never.
    pub warning_distance: f32,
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
            fill: 0.05,
            top_fade: 0.12,
            top_line: true,
            softness: 0.8,
            pattern_speed: 0.0,
            floor_line: FloorLine::Solid,
            floor_line_width: 0.0225,
            floor_color: None,
            floor_opacity: None,
            floor_glow: 0.35,
            outside_fill: 0.0,
            post_color: None,
            in_dashboard: false,
            center_marker: false,
            forward_marker: false,
            play_area: false,
            marker_color: None,
            warning_distance: 0.15,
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
/// Allowed part of a wall that is filled between its lines.
pub const FILL_RANGE: RangeInclusive<f32> = 0.0..=0.5;
/// Allowed part of a wall's height over which it fades away.  Not all of it:
/// what is in front of the eyes has to be seen.
pub const TOP_FADE_RANGE: RangeInclusive<f32> = 0.0..=0.5;
/// The most that settings files could say about it before.
const OLD_MOST_TOP_FADE: f32 = 0.8;
/// Allowed speed of the pattern in metres a second.  Faster ones make some
/// people sick.
pub const PATTERN_SPEED_RANGE: RangeInclusive<f32> = 0.0..=0.1;
/// Allowed distance at which the warning colour begins, in metres.
pub const WARNING_DISTANCE_RANGE: RangeInclusive<f32> = 0.0..=1.0;
/// Opacity that the walls and the line on the floor have at least while the
/// boundary is switched on, whatever a settings file says: one that can't be
/// seen warns nobody.
pub const LEAST_OPACITY: f32 = 0.1;
/// Opacities to choose from.
pub const OPACITY_RANGE: RangeInclusive<f32> = LEAST_OPACITY..=1.0;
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
        check("boundary fill", self.fill, FILL_RANGE)?;
        check("boundary top fade", self.top_fade, TOP_FADE_RANGE)?;
        check("boundary softness", self.softness, FRACTION)?;
        check("pattern speed", self.pattern_speed, PATTERN_SPEED_RANGE)?;
        check("floor glow", self.floor_glow, FRACTION)?;
        check("fill of the floor outside", self.outside_fill, FRACTION)?;
        check("warning distance", self.warning_distance, WARNING_DISTANCE_RANGE)?;
        check("floor line width", self.floor_line_width, FLOOR_LINE_WIDTH_RANGE)?;
        if let Some(opacity) = self.floor_opacity {
            check("floor line opacity", opacity, FRACTION)?;
        }
        Ok(())
    }

    /// Bring what an older version wrote into what is allowed now.
    pub(crate) fn update(&mut self) {
        let most = *TOP_FADE_RANGE.end();
        if self.top_fade > most && self.top_fade <= OLD_MOST_TOP_FADE {
            self.top_fade = most;
        }
    }

    /// It appears when somebody comes close.
    pub fn appears(&self) -> bool {
        self.enabled && (self.headset || self.controllers)
    }

    /// What to tell somebody who has switched it on, but has switched off
    /// everything that would make it appear.
    pub fn stays_away(&self) -> Option<&'static str> {
        if !self.enabled || self.appears() {
            return None;
        }
        match (self.floor_outline, self.in_dashboard) {
            // The line is all there is, and it always shows.
            (true, _) if !self.style.has_walls() => None,
            (true, _) => Some("Only the line on the floor shows. Turn on your head or your hands for the walls"),
            (false, true) => Some("It shows only while the dashboard is open. Turn on your head or your hands"),
            (false, false) => Some("Nothing makes it appear. Turn on your head or your hands"),
        }
    }

    /// Switch it on, so that there is something to see: when nobody would
    /// make it appear, the headset does.  Somebody who has chosen only the
    /// line on the floor, which always shows, keeps it like that.
    pub fn switch_on(&mut self) {
        self.enabled = true;
        self.headset |= !self.controllers && !self.floor_outline;
    }

    /// What a switch for all of it does.
    pub fn show(&mut self, on: bool) {
        if on {
            self.switch_on();
        } else {
            self.enabled = false;
        }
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

    /// The farthest from the edge that anybody makes it appear: whoever is
    /// farther away sees no warning colour either.
    pub fn appears_from(&self) -> f32 {
        match (self.headset, self.controllers) {
            (true, true) => self.fade_distance.max(self.controller_distance()),
            (false, true) => self.controller_distance(),
            _ => self.fade_distance,
        }
    }

    /// Distances from which the warning colour can begin.
    pub fn warning_range(&self) -> RangeInclusive<f32> {
        *WARNING_DISTANCE_RANGE.start()..=self.appears_from().min(*WARNING_DISTANCE_RANGE.end())
    }

    /// Size of what the pattern is made of, as it is drawn, in metres: the
    /// width of its lines or posts, the size of its dots, or the space
    /// between its squares; for a plain wall that of the line along the top.
    pub fn part_size(&self) -> f32 {
        self.drawn_line_width() * self.style.part_factor()
    }

    /// Choose [`Self::part_size`].
    pub fn set_part_size(&mut self, size: f32) {
        self.line_width = (size / self.style.part_factor()).clamp(*LINE_WIDTH_RANGE.start(), *LINE_WIDTH_RANGE.end());
    }

    /// What can be chosen for [`Self::part_size`].
    pub fn part_range(&self) -> RangeInclusive<f32> {
        let factor = self.style.part_factor();
        let most = self.style.drawn_line_width(*LINE_WIDTH_RANGE.end(), self.cell());
        LINE_WIDTH_RANGE.start() * factor..=most * factor
    }

    /// Width of the lines on the walls as drawn, in metres, before the style
    /// makes them wider ([`Self::part_size`]).
    pub fn drawn_line_width(&self) -> f32 {
        self.style.drawn_line_width(self.line_width, self.cell())
    }

    fn cell(&self) -> f32 {
        self.style.cell(self.grid_size, self.post_spacing)
    }

    /// The colour that a style is seen in: the walls', or the line's where
    /// there are no walls.
    pub fn main_color(&self) -> HexColor {
        if self.style.has_walls() {
            self.color
        } else {
            self.floor_line_color()
        }
    }

    /// Choose [`Self::main_color`].
    pub fn set_main_color(&mut self, color: HexColor) {
        match &mut self.floor_color {
            Some(own) if !self.style.has_walls() => *own = color,
            _ => self.color = color,
        }
    }

    /// The opacity as drawn of what [`Self::main_color`] is the colour of.
    pub fn main_opacity(&self) -> f32 {
        if self.style.has_walls() {
            self.wall_opacity()
        } else {
            self.floor_line_opacity()
        }
    }

    /// Choose [`Self::main_opacity`].
    pub fn set_main_opacity(&mut self, opacity: f32) {
        match &mut self.floor_opacity {
            Some(own) if !self.style.has_walls() => *own = opacity,
            _ => self.opacity = opacity,
        }
    }

    /// Opacity of the walls and the posts as drawn.
    pub fn wall_opacity(&self) -> f32 {
        self.opacity.max(LEAST_OPACITY)
    }

    /// Colour of the line on the floor.
    pub fn floor_line_color(&self) -> HexColor {
        self.floor_color.unwrap_or(self.color)
    }

    /// Opacity of the line on the floor as drawn.
    pub fn floor_line_opacity(&self) -> f32 {
        self.floor_opacity.unwrap_or(self.opacity).max(LEAST_OPACITY)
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

/// Whether the app's settings (the text of its `ui.toml`) ask for less
/// motion.  What moves in the headset by itself then stands still.
pub fn wants_less_motion(ui_settings: &str) -> bool {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Asked {
        reduce_motion: bool,
    }
    // A file that can't be read is the app's to complain about.
    toml::from_str::<Asked>(ui_settings).unwrap_or_default().reduce_motion
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_file_keeps_its_values_and_gets_the_defaults_for_the_rest() {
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
            fill: 0.2,
            top_fade: 0.45,
            top_line: false,
            softness: 0.1,
            pattern_speed: 0.05,
            floor_line: FloorLine::Dotted,
            floor_line_width: 0.05,
            floor_color: Some(HexColor([4, 5, 6])),
            floor_opacity: Some(0.75),
            floor_glow: 0.9,
            outside_fill: 0.7,
            post_color: Some(HexColor([7, 8, 9])),
            in_dashboard: true,
            center_marker: true,
            forward_marker: true,
            play_area: true,
            marker_color: Some(HexColor([10, 11, 12])),
            warning_distance: 0.4,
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

    /// Everything that a file could say before the walls faded, glowed and
    /// moved, none of it at its default.
    const BEFORE_THE_FADES: &str = "enabled = false\nstyle = \"squares\"\ncolor = \"#62C8A0\"\nopacity = 0.6\nfade_distance = 0.9\n\
        full_distance = 0.1\nheight = 2.4\nto_ceiling = true\nfloor_outline = true\nheadset = false\ncontrollers = false\n\
        controller_fade_distance = 0.4\nreach = 2.0\ngrid_size = 0.6\npost_spacing = 0.75\nline_width = 0.02\nfloor_line = \"dashed\"\n\
        floor_line_width = 0.04\nfloor_color = \"#010203\"\nfloor_opacity = 0.3\npost_color = \"#040506\"\nin_dashboard = true\n\
        center_marker = true\nforward_marker = true\nplay_area = true\nmarker_color = \"#070809\"\n\
        [outside]\nrecolor = true\ncolor = \"#0A0B0C\"\nsound = true\n";

    #[test]
    fn a_complete_older_file_keeps_everything_it_says() {
        let config: BoundaryConfig = toml::from_str(BEFORE_THE_FADES).unwrap();
        config.validate().unwrap();
        let expected = BoundaryConfig {
            enabled: false,
            style: BoundaryStyle::Squares,
            color: HexColor([0x62, 0xC8, 0xA0]),
            opacity: 0.6,
            fade_distance: 0.9,
            full_distance: 0.1,
            height: 2.4,
            to_ceiling: true,
            floor_outline: true,
            headset: false,
            controllers: false,
            controller_fade_distance: Some(0.4),
            reach: 2.0,
            grid_size: 0.6,
            post_spacing: 0.75,
            line_width: 0.02,
            floor_line: FloorLine::Dashed,
            floor_line_width: 0.04,
            floor_color: Some(HexColor([1, 2, 3])),
            floor_opacity: Some(0.3),
            post_color: Some(HexColor([4, 5, 6])),
            in_dashboard: true,
            center_marker: true,
            forward_marker: true,
            play_area: true,
            marker_color: Some(HexColor([7, 8, 9])),
            outside: OutsideWarning { recolor: true, color: HexColor([10, 11, 12]), sound: true },
            // Only what it can't know has its default.
            ..BoundaryConfig::default()
        };
        assert_eq!(config, expected);
        // Written back, it says the same as before, and more.
        let old: toml::Table = toml::from_str(BEFORE_THE_FADES).unwrap();
        let new = toml::Table::try_from(&config).unwrap();
        let close = |a: &toml::Value, b: &toml::Value| match (a.as_float(), b.as_float()) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-6,
            _ => a == b,
        };
        for (key, value) in &old {
            assert!(new.get(key).is_some_and(|new| close(value, new)), "{key}: {value} became {:?}", new.get(key));
        }
    }

    #[test]
    fn looks_change_only_how_it_looks() {
        let mine: BoundaryConfig = toml::from_str(BEFORE_THE_FADES).unwrap();
        assert_eq!(BoundaryPreset::of(&mine), None);
        assert_eq!(BoundaryPreset::of(&BoundaryConfig::default()), Some(BoundaryPreset::Standard));
        for preset in BoundaryPreset::ALL {
            let config = preset.applied_to(&mine);
            config.validate().unwrap_or_else(|e| panic!("{}: {e}", preset.label()));
            assert_eq!(BoundaryPreset::of(&config), Some(preset));
            assert_eq!((config.enabled, config.headset, config.controllers, config.controller_fade_distance), (false, false, false, Some(0.4)));
            assert_eq!((config.fade_distance, config.full_distance, config.reach), (0.9, 0.1, 2.0));
            assert!(config.outside.sound && config.center_marker && config.floor_outline && config.in_dashboard);
            // Nobody who picks a look may end up with one that can't be seen.
            assert!(config.style.has_walls() && config.opacity >= 0.5 && config.floor_line_opacity() >= 0.5, "{}", preset.label());
        }
        assert!(BoundaryPreset::ALL[1..].iter().all(|p| p.applied_to(&mine) != BoundaryPreset::Standard.applied_to(&mine)));
    }

    #[test]
    fn a_boundary_that_is_switched_on_is_never_invisible() {
        // Older files may say so, and are still read.
        let config: BoundaryConfig = toml::from_str("opacity = 0.0\nfloor_opacity = 0.0\n").unwrap();
        config.validate().unwrap();
        assert_eq!((config.wall_opacity(), config.floor_line_opacity()), (LEAST_OPACITY, LEAST_OPACITY));
        let follows = BoundaryConfig { floor_opacity: None, ..config };
        assert_eq!(follows.floor_line_opacity(), LEAST_OPACITY);
        assert_eq!(BoundaryConfig::default().wall_opacity(), 0.8, "others stay as they are");
    }

    #[test]
    fn a_long_fade_of_an_older_file_becomes_the_longest_there_is() {
        let read = |fade: f32| crate::parse(&format!("schema_version = 2\n[boundary]\ntop_fade = {fade}\n"));
        assert_eq!(read(0.8).unwrap().boundary.top_fade, 0.5);
        assert_eq!(read(0.4).unwrap().boundary.top_fade, 0.4);
        assert!(read(3.0).is_err(), "no version wrote that");
    }

    #[test]
    fn switched_on_it_appears() {
        for (headset, controllers) in [(true, false), (false, true), (false, false)] {
            let mut boundary = BoundaryConfig { enabled: false, headset, controllers, ..BoundaryConfig::default() };
            assert!(!boundary.appears());
            boundary.switch_on();
            assert!(boundary.appears());
            assert_eq!((boundary.headset, boundary.controllers), (!controllers, controllers), "no more than needed");
        }
    }

    #[test]
    fn off_and_on_again_keeps_the_choice_of_only_the_line_on_the_floor() {
        for style in [BoundaryStyle::Floor, BoundaryStyle::Grid] {
            let chosen = BoundaryConfig { style, enabled: true, headset: false, controllers: false, floor_outline: true, ..BoundaryConfig::default() };
            let mut boundary = chosen.clone();
            boundary.show(false);
            assert!(!boundary.enabled);
            boundary.show(true);
            assert_eq!(boundary, chosen, "{style:?}");
        }
    }

    #[test]
    fn a_size_that_is_chosen_is_the_size_that_is_shown() {
        // That it is also what is drawn is tested where that is done.
        for (style, stock) in [
            (BoundaryStyle::Dots, 0.03),
            (BoundaryStyle::Squares, 0.05),
            (BoundaryStyle::Grid, 0.01),
            (BoundaryStyle::Diagonal, 0.02),
            (BoundaryStyle::Posts, 0.018),
            (BoundaryStyle::Wall, 0.012),
        ] {
            let mut config = BoundaryConfig { style, ..Default::default() };
            assert!((config.part_size() - stock).abs() < 1e-6, "{style:?}");
            for grid_size in [0.1, 0.34, 2.0] {
                (config.grid_size, config.post_spacing) = (grid_size, grid_size);
                let range = config.part_range();
                for size in [*range.start(), (range.start() + range.end()) / 2.0, *range.end()] {
                    config.set_part_size(size);
                    config.validate().unwrap_or_else(|e| panic!("{style:?} {grid_size} {size}: {e}"));
                    assert!((config.part_size() - size).abs() < 1e-5, "{style:?} {grid_size}: {size} became {}", config.part_size());
                }
            }
            // Cells that became smaller than their parts.
            let small = BoundaryConfig { grid_size: 0.1, post_spacing: 0.1, line_width: 0.1, ..config };
            assert!(small.part_range().contains(&small.part_size()), "{style:?}");
        }
    }

    #[test]
    fn a_boundary_that_nothing_brings_up_says_so() {
        let stock = BoundaryConfig::default();
        assert_eq!(stock.stays_away(), None);
        let nobody = BoundaryConfig { headset: false, controllers: false, ..stock };
        assert!(nobody.stays_away().unwrap().starts_with("Nothing makes it appear"));
        assert_eq!(BoundaryConfig { enabled: false, ..nobody.clone() }.stays_away(), None, "that is what was asked for");
        assert_eq!(BoundaryConfig { controllers: true, ..nobody.clone() }.stays_away(), None);
        assert!(BoundaryConfig { in_dashboard: true, ..nobody.clone() }.stays_away().unwrap().contains("dashboard"));
        let line = BoundaryConfig { floor_outline: true, ..nobody.clone() };
        assert!(line.stays_away().unwrap().starts_with("Only the line"));
        assert_eq!(BoundaryConfig { style: BoundaryStyle::Floor, ..line }.stays_away(), None, "all of it is always there");
        assert!(BoundaryConfig { style: BoundaryStyle::Floor, ..nobody }.stays_away().is_some());
    }

    #[test]
    fn color_and_opacity_are_those_of_what_a_style_draws() {
        let own = (HexColor([1, 2, 3]), HexColor([4, 5, 6]));
        for style in BoundaryStyle::ALL {
            for floor in [None, Some((own.0, 0.3))] {
                let mut config =
                    BoundaryConfig { style, floor_color: floor.map(|f| f.0), floor_opacity: floor.map(|f| f.1), ..Default::default() };
                let walls = (config.color, config.opacity);
                config.set_main_color(own.1);
                config.set_main_opacity(0.55);
                assert_eq!((config.main_color(), config.main_opacity()), (own.1, 0.55), "{style:?}");
                if style.has_walls() {
                    assert_eq!((config.color, config.wall_opacity()), (own.1, 0.55));
                    assert_eq!((config.floor_color, config.floor_opacity), (floor.map(|f| f.0), floor.map(|f| f.1)), "the line keeps its own");
                } else {
                    assert_eq!((config.floor_line_color(), config.floor_line_opacity()), (own.1, 0.55), "the line is all there is");
                    assert_eq!((config.color, config.opacity) == walls, floor.is_some(), "the walls of another style keep theirs");
                }
            }
        }
    }

    #[test]
    fn the_warning_begins_no_farther_than_the_boundary_appears() {
        let stock = BoundaryConfig::default();
        assert_eq!(stock.warning_range(), 0.0..=0.7);
        assert_eq!(BoundaryConfig { controller_fade_distance: Some(0.9), ..stock.clone() }.warning_range(), 0.0..=0.9);
        assert_eq!(BoundaryConfig { controller_fade_distance: Some(0.1), headset: false, ..stock.clone() }.warning_range(), 0.0..=0.1);
        assert_eq!(BoundaryConfig { controller_fade_distance: Some(0.9), controllers: false, ..stock.clone() }.warning_range(), 0.0..=0.7);
        assert_eq!(BoundaryConfig { fade_distance: 3.0, ..stock }.warning_range(), 0.0..=1.0);
    }

    #[test]
    fn less_motion_is_read_from_the_app_s_settings() {
        assert!(wants_less_motion("mode = \"dark\"\nreduce_motion = true\n[skin]\nx = 1\n"));
        assert!(!wants_less_motion("mode = \"dark\"\n"));
        assert!(!wants_less_motion("this is no TOML"));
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
        assert!(bad(BoundaryConfig { top_fade: 0.6, ..Default::default() }), "nothing would be left in front of the eyes");
        assert!(bad(BoundaryConfig { fill: 0.9, ..Default::default() }));
        assert!(bad(BoundaryConfig { softness: -0.1, ..Default::default() }));
        assert!(bad(BoundaryConfig { pattern_speed: 2.0, ..Default::default() }));
        assert!(bad(BoundaryConfig { floor_glow: 1.5, ..Default::default() }));
        assert!(bad(BoundaryConfig { outside_fill: f32::NAN, ..Default::default() }));
        assert!(bad(BoundaryConfig { warning_distance: 1.5, ..Default::default() }));
        assert_eq!(BoundaryConfig { to_ceiling: true, ..Default::default() }.wall_height(), CEILING_HEIGHT);
    }
}
