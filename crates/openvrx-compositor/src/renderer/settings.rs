//! The user's settings, as far as the picture depends on them.

use openvrx_assets::backgrounds::Picture;
use openvrx_config::headset::{
    BoundaryConfig, FloorLine, BOUNDARY_HEIGHT_RANGE, BRIGHTNESS_RANGE, FADE_DISTANCE_RANGE, FLOOR_LINE_WIDTH_RANGE, FULL_DISTANCE_RANGE,
    FILL_RANGE, GRID_SIZE_RANGE, LINE_WIDTH_RANGE, OPACITY_RANGE, PATTERN_SPEED_RANGE, POST_SPACING_RANGE, REACH_RANGE, TOP_FADE_RANGE, WARNING_DISTANCE_RANGE,
};
use openvrx_config::models::{MODEL_OPACITY_RANGE, MODEL_REFLECTIONS_RANGE, MODEL_TINT_RANGE};
use openvrx_config::camera as cam;
use openvrx_config::{
    BoundaryStyle, CameraConfig, CompositorConfig, DeviceModelsConfig, Dome, HexColor, OutputChoice, RuntimeConfig, SMOOTHING_STRENGTH_RANGE,
};

use super::paint::grade::Grade;
use super::picture::{FloorLineKind, ModelLook, PlaceColors, Walls};

/// How the boundary looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallSettings {
    /// Show it at all.
    pub enabled: bool,
    /// What the walls look like.
    pub walls: Walls,
    /// Colour of the walls in linear light, and opacity at their closest.
    pub color: [f32; 4],
    /// The same of the line on the floor.
    pub floor_color: [f32; 4],
    /// The same of the posts.
    pub post_color: [f32; 4],
    /// The same of the markers and the play area.
    pub marker_color: [f32; 4],
    /// Colour of the warning, in linear light.
    pub warning: [f32; 3],
    /// Everything has it while the headset is outside.
    pub warns_outside: bool,
    /// Distance from the edge at which it begins to have that colour around
    /// whoever is there, in metres; 0 is never.
    pub warning_distance: f32,
    /// Distance of the headset in metres at which it starts to appear.
    pub fade_distance: f32,
    /// Distance in metres at which it is fully there.
    pub full_distance: f32,
    /// Distance of a controller at which it starts to appear.
    pub controller_distance: f32,
    /// The headset makes it appear.
    pub headset: bool,
    /// Controllers make it appear.
    pub controllers: bool,
    /// How far along the edge it appears beyond somebody's distance.
    pub reach: f32,
    /// Height of the walls in metres.
    pub height: f32,
    /// The line on the floor always shows.
    pub outline: bool,
    /// The whole boundary shows while the dashboard is open.
    pub in_dashboard: bool,
    /// How the line on the floor is drawn.
    pub line: FloorLineKind,
    /// Size of a grid cell, distance between posts, width of the lines on
    /// the walls and of the line on the floor, in metres.
    pub sizes: [f32; 4],
    /// How much of the walls is filled between the lines of the pattern.
    pub fill: f32,
    /// The part of the walls' height over which they fade away at the top.
    pub top_fade: f32,
    /// A line along the top of the walls.
    pub top_line: bool,
    /// How much of the reach along the edge beyond somebody's own distance the
    /// walls take to fade away.
    pub softness: f32,
    /// How fast the pattern moves, in cells a second.
    pub speed: f32,
    /// Light beside the line on the floor, inside the room.
    pub floor_glow: f32,
    /// How much of the floor outside is filled.
    pub outside_fill: f32,
    /// A cross in the middle of the play area.
    pub center_marker: bool,
    /// An arrow to its front.
    pub forward_marker: bool,
    /// Its rectangle.
    pub play_area: bool,
}

/// Colour in linear light with an opacity, which is never so low that nobody
/// sees it.
fn rgba(color: HexColor, opacity: f32) -> [f32; 4] {
    let [red, green, blue] = color.linear();
    [red, green, blue, within(opacity, OPACITY_RANGE, 0.8)]
}

impl From<&BoundaryConfig> for WallSettings {
    fn from(boundary: &BoundaryConfig) -> Self {
        let stock = BoundaryConfig::default();
        let fade_distance = within(boundary.fade_distance, FADE_DISTANCE_RANGE, stock.fade_distance);
        let floor_opacity = boundary.floor_line_opacity();
        let grid_size = within(boundary.grid_size, GRID_SIZE_RANGE, stock.grid_size);
        let post_spacing = within(boundary.post_spacing, POST_SPACING_RANGE, stock.post_spacing);
        let cell = boundary.style.cell(grid_size, post_spacing);
        let sizes = [
            grid_size,
            post_spacing,
            boundary.style.drawn_line_width(within(boundary.line_width, LINE_WIDTH_RANGE, stock.line_width), cell),
            within(boundary.floor_line_width, FLOOR_LINE_WIDTH_RANGE, stock.floor_line_width),
        ];
        Self {
            enabled: boundary.enabled,
            walls: match boundary.style {
                BoundaryStyle::Grid => Walls::Grid,
                BoundaryStyle::Posts => Walls::Posts,
                BoundaryStyle::Floor => Walls::None,
                BoundaryStyle::Squares => Walls::Squares,
                BoundaryStyle::Wall => Walls::Plain,
                BoundaryStyle::Dots => Walls::Dots,
                BoundaryStyle::Hexagons => Walls::Hexagons,
                BoundaryStyle::Lines => Walls::Lines,
                BoundaryStyle::Diagonal => Walls::Diagonal,
            },
            color: rgba(boundary.color, boundary.opacity),
            floor_color: rgba(boundary.floor_line_color(), floor_opacity),
            post_color: rgba(boundary.posts_color(), boundary.opacity),
            // Markers are as opaque as the line on the floor, but always
            // somewhat there.
            marker_color: rgba(boundary.markers_color(), floor_opacity.max(0.3)),
            warning: boundary.outside.color.linear(),
            warns_outside: boundary.outside.recolor,
            warning_distance: within(boundary.warning_distance, WARNING_DISTANCE_RANGE, stock.warning_distance),
            fade_distance,
            // Fully there no farther than where it starts to appear.
            full_distance: within(boundary.full_distance, FULL_DISTANCE_RANGE, 0.0).min(fade_distance * 0.95),
            controller_distance: within(boundary.controller_distance(), FADE_DISTANCE_RANGE, fade_distance),
            headset: boundary.headset,
            controllers: boundary.controllers,
            reach: within(boundary.reach, REACH_RANGE, stock.reach),
            height: if boundary.to_ceiling { boundary.wall_height() } else { within(boundary.height, BOUNDARY_HEIGHT_RANGE, stock.height) },
            outline: boundary.floor_outline,
            in_dashboard: boundary.in_dashboard,
            line: match boundary.floor_line {
                FloorLine::Solid => FloorLineKind::Solid,
                FloorLine::Dashed => FloorLineKind::Dashed,
                FloorLine::Dotted => FloorLineKind::Dotted,
            },
            sizes,
            fill: within(boundary.fill, FILL_RANGE, stock.fill),
            top_fade: within(boundary.top_fade, TOP_FADE_RANGE, stock.top_fade),
            top_line: boundary.top_line,
            softness: within(boundary.softness, 0.0..=1.0, stock.softness),
            speed: within(boundary.pattern_speed, PATTERN_SPEED_RANGE, 0.0) / cell,
            floor_glow: within(boundary.floor_glow, 0.0..=1.0, stock.floor_glow),
            outside_fill: within(boundary.outside_fill, 0.0..=1.0, stock.outside_fill),
            center_marker: boundary.center_marker,
            forward_marker: boundary.forward_marker,
            play_area: boundary.play_area,
        }
    }
}

/// Which kinds of device models are drawn, and how they look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelSettings {
    /// Controllers.
    pub controllers: bool,
    /// Trackers.
    pub trackers: bool,
    /// Base stations.
    pub base_stations: bool,
    /// Everything else but the headset being worn.
    pub other: bool,
    /// Tint, opacity and reflections.
    pub look: ModelLook,
}

impl From<&DeviceModelsConfig> for ModelSettings {
    fn from(models: &DeviceModelsConfig) -> Self {
        let strength = within(models.tint_strength, MODEL_TINT_RANGE, 0.0);
        // Multiplying with white leaves the drivers' colours as they are.
        let tint = models.tint.linear().map(|c| 1.0 + (c - 1.0) * strength);
        Self {
            controllers: models.controllers,
            trackers: models.trackers,
            base_stations: models.base_stations,
            other: models.other,
            look: ModelLook {
                tint,
                opacity: within(models.opacity, MODEL_OPACITY_RANGE, 1.0),
                reflections: within(models.reflections, MODEL_REFLECTIONS_RANGE, 0.5),
            },
        }
    }
}

/// The settings, checked and ready to use.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Show the surroundings; otherwise there is nothing but their horizon's
    /// colour.
    pub place: bool,
    /// Their colours where there is no picture.
    pub colors: PlaceColors,
    /// With a grid on the ground, there too.
    pub grid: bool,
    /// Brightness of the surroundings, 1 is normal.
    pub brightness: f32,
    /// The picture all around: the user's own, or one of OpenVRX's.
    pub panorama: Option<Picture>,
    /// The size it has; without one it is endlessly far away.
    pub dome: Option<Dome>,
    /// The boundary.
    pub walls: WallSettings,
    /// Which device models are drawn, and how.
    pub models: ModelSettings,
    /// How dark the world gets behind the dashboard, 0 to 1.
    pub dim: f32,
    /// A program that stops drawing fades out.
    pub fade_on_hang: bool,
    /// How much of a movement motion smoothing makes up for, 0 to 1.  Which
    /// programs have it is among their limits.
    pub smoothing: f32,
    /// Where the picture goes.
    pub output: OutputChoice,
    /// How the headset's camera is shown.
    pub camera: CameraConfig,
    /// The colours of the whole picture, unless they stay as they are.
    pub grade: Option<Grade>,
    /// Settings this version can't follow, in words for the log.
    pub unsupported: Vec<&'static str>,
}

/// A number from the settings file, or the stock one when it isn't usable.
fn within(value: f32, range: std::ops::RangeInclusive<f32>, stock: f32) -> f32 {
    if value.is_finite() {
        value.clamp(*range.start(), *range.end())
    } else {
        stock
    }
}

impl From<&RuntimeConfig> for Settings {
    fn from(config: &RuntimeConfig) -> Self {
        let place = &config.environment;
        let mut unsupported = Vec::new();
        // Fixed foveated rendering isn't the compositor's: each program's
        // own process does it while it draws, and says in its log whether
        // it can (see `openvrx_client::foveation`).
        if config.compositor.reprojection_threshold_frames != CompositorConfig::default().reprojection_threshold_frames {
            unsupported.push("the reprojection threshold changes nothing; every picture is turned to the newest head pose at every refresh");
        }
        Self {
            place: place.enabled,
            colors: PlaceColors { horizon: place.horizon.linear(), ground: place.ground.linear(), grid: place.grid.linear() },
            grid: place.floor_grid,
            brightness: within(place.brightness, BRIGHTNESS_RANGE, 1.0),
            panorama: place.picture(Picture::included),
            dome: place.dome.dome(),
            walls: WallSettings::from(&config.boundary),
            models: ModelSettings::from(&config.device_models),
            dim: within(config.dashboard.dim, 0.0..=1.0, 0.35),
            fade_on_hang: config.compositor.fade_on_hang,
            smoothing: within(config.compositor.motion_smoothing_strength, SMOOTHING_STRENGTH_RANGE, 1.0),
            output: config.output.clone(),
            camera: camera(&config.camera),
            grade: Grade::of(&config.compositor.color),
            unsupported,
        }
    }
}

/// The camera's settings with usable numbers.
fn camera(config: &CameraConfig) -> CameraConfig {
    let stock = CameraConfig::default();
    CameraConfig {
        opacity: within(config.opacity, cam::OPACITY_RANGE, stock.opacity),
        brightness: within(config.brightness, cam::BRIGHTNESS_RANGE, stock.brightness),
        contrast: within(config.contrast, cam::CONTRAST_RANGE, stock.contrast),
        saturation: within(config.saturation, cam::SATURATION_RANGE, stock.saturation),
        // 0 leaves it to the pictures.
        room_distance: if config.room_distance == 0.0 { 0.0 } else { within(config.room_distance, cam::ROOM_DISTANCE_RANGE, 0.0) },
        panel_distance: within(config.panel_distance, cam::PANEL_DISTANCE_RANGE, stock.panel_distance),
        panel_width: within(config.panel_width, cam::PANEL_WIDTH_RANGE, stock.panel_width),
        ..config.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wild_numbers_become_harmless() {
        let mut config = RuntimeConfig::default();
        config.environment.brightness = f32::NAN;
        config.boundary.fade_distance = -4.0;
        config.boundary.opacity = 17.0;
        config.dashboard.dim = f32::INFINITY;
        let settings = Settings::from(&config);
        assert_eq!((settings.brightness, settings.dim), (1.0, 0.35));
        assert_eq!((settings.walls.fade_distance, settings.walls.color[3]), (0.1, 1.0));
        config.boundary.full_distance = 2.0;
        config.boundary.grid_size = f32::NAN;
        let walls = Settings::from(&config).walls;
        assert!(walls.full_distance < walls.fade_distance, "{walls:?}");
        assert_eq!(walls.sizes[0], 0.34);
        let boundary = &mut config.boundary;
        (boundary.top_fade, boundary.pattern_speed, boundary.softness, boundary.fill) = (9.0, f32::INFINITY, f32::NAN, -1.0);
        (boundary.warning_distance, boundary.floor_glow, boundary.outside_fill) = (50.0, f32::NAN, 7.0);
        let walls = Settings::from(&config).walls;
        assert_eq!((walls.top_fade, walls.speed, walls.softness, walls.fill), (0.5, 0.0, 0.8, 0.0));
        assert_eq!((walls.warning_distance, walls.floor_glow, walls.outside_fill), (1.0, 0.35, 1.0));
    }

    #[test]
    fn device_models_look_as_their_drivers_made_them_but_in_less_light_until_changed() {
        let mut config = RuntimeConfig::default();
        let models = Settings::from(&config).models;
        assert_eq!(models.look, ModelLook { reflections: 0.5, ..ModelLook::default() });
        assert!(models.controllers && models.trackers && models.base_stations && models.other);
        config.device_models.tint = HexColor([0, 0, 0]);
        config.device_models.tint_strength = 0.5;
        config.device_models.opacity = f32::NAN;
        config.device_models.reflections = 9.0;
        config.device_models.trackers = false;
        let models = Settings::from(&config).models;
        assert_eq!(models.look, ModelLook { tint: [0.5; 3], opacity: 1.0, reflections: 1.0 });
        assert!(!models.trackers && models.controllers);
    }

    #[test]
    fn the_stock_boundary_is_calm() {
        let walls = Settings::from(&RuntimeConfig::default()).walls;
        let color = HexColor([0xAC, 0xD1, 0xE9]).linear();
        assert_eq!(walls.color, [color[0], color[1], color[2], 0.8]);
        assert_eq!((walls.floor_color, walls.post_color), (walls.color, walls.color));
        let shown = (walls.walls, walls.line, walls.height, walls.fade_distance, walls.full_distance);
        assert_eq!(shown, (Walls::Grid, FloorLineKind::Solid, 2.0, 0.7, 0.0));
        assert_eq!((walls.controller_distance, walls.reach, walls.sizes), (0.7, 1.3, [0.34, 0.5, 0.01, 0.0225]));
        assert_eq!((walls.fill, walls.top_fade, walls.softness, walls.floor_glow), (0.05, 0.12, 0.8, 0.35));
        assert_eq!((walls.speed, walls.outside_fill, walls.warning_distance), (0.0, 0.0, 0.15), "nothing moves, and only a touch warns");
        assert!(walls.headset && walls.controllers && !walls.in_dashboard && !walls.warns_outside);
        assert!(!walls.center_marker && !walls.forward_marker && !walls.play_area);
    }

    #[test]
    fn a_boundary_that_is_switched_on_can_be_seen() {
        let mut config = RuntimeConfig::default();
        (config.boundary.opacity, config.boundary.floor_opacity) = (0.0, Some(0.0));
        let walls = Settings::from(&config).walls;
        assert_eq!((walls.color[3], walls.floor_color[3], walls.post_color[3]), (0.1, 0.1, 0.1));
        // Cells that are smaller than the space between them.
        config.boundary = BoundaryConfig { style: BoundaryStyle::Squares, grid_size: 0.1, line_width: 0.1, ..Default::default() };
        assert!((Settings::from(&config).walls.sizes[2] * 5.0 - 0.05).abs() < 1e-6, "half of a cell");
        // Posts that would touch each other.
        config.boundary = BoundaryConfig { style: BoundaryStyle::Posts, post_spacing: 0.1, line_width: 0.1, ..Default::default() };
        assert!((Settings::from(&config).walls.sizes[2] * 1.8 - 0.05).abs() < 1e-6, "half of the distance between them");
    }

    #[test]
    fn the_pattern_moves_by_its_own_cells() {
        let mut config = RuntimeConfig::default();
        config.boundary.pattern_speed = 0.05;
        config.boundary.grid_size = 0.2;
        assert!((Settings::from(&config).walls.speed - 0.25).abs() < 1e-6);
        config.boundary.style = BoundaryStyle::Posts;
        assert!((Settings::from(&config).walls.speed - 0.1).abs() < 1e-6, "from post to post");
    }

    #[test]
    fn walls_to_the_ceiling_are_higher_than_any_height() {
        let mut config = RuntimeConfig::default();
        config.boundary.to_ceiling = true;
        assert!(Settings::from(&config).walls.height > *BOUNDARY_HEIGHT_RANGE.end());
    }

    #[test]
    fn what_cannot_be_done_is_said() {
        let mut config = RuntimeConfig::default();
        config.compositor.fixed_foveated = 0.0;
        assert!(Settings::from(&config).unsupported.is_empty());
        config.compositor.motion_smoothing = true;
        config.compositor.fixed_foveated = 0.5;
        config.compositor.reprojection_threshold_frames = 0.25;
        assert_eq!(Settings::from(&config).unsupported.len(), 1, "foveation is done by the programs");
    }

    #[test]
    fn a_panorama_of_a_switched_off_place_is_not_shown() {
        let mut config = RuntimeConfig::default();
        config.environment.panorama = Some("sky.jpg".into());
        assert!(Settings::from(&config).panorama.is_some());
        config.environment.enabled = false;
        assert!(Settings::from(&config).panorama.is_none());
    }

    #[test]
    fn the_picture_has_a_size_only_when_the_user_wants_one() {
        let mut config = RuntimeConfig::default();
        assert_eq!(Settings::from(&config).dome, None);
        let dome = &mut config.environment.dome;
        (dome.enabled, dome.size, dome.camera_height) = (true, 8.0, 1.2);
        assert_eq!(Settings::from(&config).dome, Some(Dome { radius: 8.0, camera_height: 1.2 }));
        config.environment.dome.size = f32::NAN;
        assert_eq!(Settings::from(&config).dome, Some(Dome { radius: 10.0, camera_height: 1.2 }));
    }

    #[test]
    fn every_background_in_the_settings_has_a_picture() {
        let mut config = RuntimeConfig::default();
        assert_eq!(openvrx_assets::backgrounds::BACKGROUNDS.each_ref().map(|b| b.name), openvrx_config::headset::BACKGROUNDS);
        assert_eq!(Settings::from(&config).panorama, Picture::included("aurora"));
        for name in openvrx_config::headset::BACKGROUNDS {
            config.environment.background = name.to_owned();
            assert!(matches!(Settings::from(&config).panorama, Some(Picture::Included(b)) if b.name == name), "{name}");
        }
        config.environment.background.clear();
        assert_eq!(Settings::from(&config).panorama, None, "plain colours");
    }
}
