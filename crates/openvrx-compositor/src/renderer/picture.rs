//! What one refresh shows, free of any bookkeeping.
//!
//! The frame loop decides who is shown and where ([`super::plan`]) and writes
//! it down as a [`Picture`]; the painter draws a picture without knowing about
//! sessions, tickets or settings.  Tests write pictures by hand.

use std::sync::Arc;

use glam::Vec3;
use openvrx_config::Dome;
use openvrx_core::camera::Lens;
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;

use super::backend::ImageView;
use super::paint::boundary::BoundaryMesh;
use super::paint::grade::Grade;
use super::paint::models::GpuModel;

/// One eye and what it sees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EyeView {
    /// Where the eye is, in the tracking space.
    pub pose: Placement,
    /// Its view through the lens.
    pub fov: Fov,
}

/// An image as the graphics card reads it.
///
/// The view keeps the texture alive, so whoever holds one of these can draw
/// it, even when the program it belongs to has thrown it away.
#[derive(Clone)]
pub struct Sampled {
    /// A view of one slice, as an array of one.
    pub view: ImageView,
    /// Width and height in pixels.
    pub size: [u32; 2],
    /// Smaller versions of the image that the view has, counting itself.
    pub mips: u32,
    /// The values are gamma-encoded, and the view doesn't undo that.
    pub encoded: bool,
}

/// How an image's values become light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Part of the image: u0, v0, u1, v1.  The first corner is the one that
    /// is shown at the upper left.
    pub bounds: [f32; 4],
    /// Multiplied with the values.
    pub scale: [f32; 4],
    /// Added to them.
    pub bias: [f32; 4],
    /// 0 to 1.
    pub opacity: f32,
    /// The image's alpha means nothing.
    pub opaque: bool,
    /// The colours are not yet multiplied by alpha.
    pub straight: bool,
    /// Its edges meet those of other images, so they aren't smoothed.
    pub hard: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            bounds: [0.0, 0.0, 1.0, 1.0],
            scale: [1.0; 4],
            bias: [0.0; 4],
            opacity: 1.0,
            opaque: false,
            straight: false,
            hard: false,
        }
    }
}

/// Where an image is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// All an eye sees, drawn with the view `fov` from the pose `drawn_for`.
    /// Where the eye has turned since, the image is turned back.
    View {
        /// Edges of the view it was drawn with.
        fov: Fov,
        /// The eye's pose it was drawn for.
        drawn_for: Placement,
    },
    /// A rectangle.  Its picture faces +z, x is to the right and y up.
    Panel {
        /// Its middle.
        placement: Placement,
        /// Width along the surface, and height.
        size: [f32; 2],
        /// One divided by the radius it is bent to; 0 for a flat one.  The
        /// left and the right edge come towards the viewer.
        bend: f32,
        /// Angle by which it is tilted around its x axis before it is bent.
        tilt: f32,
    },
    /// Part of a sphere seen from inside.
    Sphere {
        /// Its centre; the middle of the picture is at -z.
        placement: Placement,
        /// Radius in metres, 0 for one infinitely far away.
        radius: f32,
        /// Angle the picture covers horizontally.
        across: f32,
        /// Its upper edge, as an angle above the horizon.
        upper: f32,
        /// Its lower edge.
        lower: f32,
    },
}

/// An image in the picture.
#[derive(Clone)]
pub struct Drawn {
    /// The eye that sees it (0 left, 1 right), or both.
    pub eye: Option<usize>,
    /// The image.
    pub image: Sampled,
    /// How it looks.
    pub look: Look,
    /// Where it is.
    pub shape: Shape,
}

/// Which frame of its program the world is, for motion smoothing
/// ([`super::paint::motion`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// The program.
    pub session: u32,
    /// Another number for every frame of it.
    pub frame: u64,
    /// The moment it was drawn for.
    pub drawn_ns: u64,
    /// The poses its views were drawn for, left and right.  The user can have
    /// them shown elsewhere.
    pub drawn_for: [Placement; 2],
    /// The moment it is shown.
    pub lights_up_ns: u64,
    /// How much of the movement goes on until then, 0 to 1.
    pub strength: f32,
}

/// One camera of the headset in the picture.
#[derive(Clone)]
pub struct CameraPicture {
    /// The eye that sees it (0 left, 1 right), or both.
    pub eye: Option<usize>,
    /// A picture of all cameras.
    pub image: Sampled,
    /// This camera's part of it: u0, v0, u1, v1.
    pub part: [f32; 4],
    /// How it looks.
    pub tone: CameraTone,
    /// Where it is.
    pub place: CameraPlace,
}

/// How the light of a camera's picture is changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTone {
    /// Multiplied with it.
    pub gain: f32,
    /// Added to it.
    pub lift: f32,
    /// 0 is black and white, 1 as it is.
    pub saturation: f32,
    /// 0 to 1.
    pub opacity: f32,
}

/// Where a camera's picture is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CameraPlace {
    /// All around, everything in the direction it really is.
    Around {
        /// The camera's lens.
        lens: Lens,
        /// Where the camera was when it took the first and the last row of
        /// the picture.
        taken_at: [Placement; 2],
        /// Where the things are that it saw.  Without it they are infinitely
        /// far away, and only how the camera was turned matters.
        room: Option<RoomShape>,
    },
    /// On a flat screen that faces +z.
    Screen {
        /// Its middle.
        placement: Placement,
        /// Width and height in metres.
        size: [f32; 2],
        /// The lens and the view the screen shows.  Without them it shows
        /// the picture as it is.
        lens: Option<(Lens, Fov)>,
    },
}

/// The room around the head, as simple as it gets: a round wall that stands on
/// the floor, and above the head goes over into a dome.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomShape {
    /// The middle of the wall, at the height of the head.
    pub middle: Vec3,
    /// How far away the wall is, in metres.
    pub distance: f32,
    /// Height of the floor in the tracking space.  Without one the dome goes
    /// all around.
    pub floor: Option<f32>,
}

/// Colours of the surroundings without a picture, in linear light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceColors {
    /// Above the horizon.
    pub horizon: [f32; 3],
    /// The ground.
    pub ground: [f32; 3],
    /// Lines on the ground.
    pub grid: [f32; 3],
}

/// What is around the user where no application draws.
#[derive(Clone)]
pub enum Backdrop {
    /// A plain ground below a plain colour, where there is no picture.
    Floor {
        /// Their colours.
        colors: PlaceColors,
        /// With a grid on the ground.
        grid: bool,
    },
    /// Nothing but one colour, in linear light.
    Plain([f32; 3]),
    /// A picture of all directions for each eye, by longitude and latitude.
    Panorama([Sampled; 2]),
    /// One for both eyes that has a size, around the origin and on its floor.
    Dome(Sampled, Dome),
    /// Six squares: front, back, left, right, top, bottom.
    Cube([Sampled; 6]),
}

/// The surroundings.
#[derive(Clone)]
pub struct Surroundings {
    /// What they are.
    pub backdrop: Backdrop,
    /// Their origin: the floor, where the user stands.
    pub origin: Placement,
    /// 1 is normal.
    pub brightness: f32,
}

/// How every device model is drawn, on top of what its driver gave it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelLook {
    /// Linear colour the model's light is multiplied with; white leaves it.
    pub tint: [f32; 3],
    /// Opacity, 1 is as the driver made it.
    pub opacity: f32,
    /// How strongly it reflects the light that falls on it, on shiny parts
    /// and on all others.  1 is all of it; at 0 a little of the light from
    /// around is left.
    pub reflections: f32,
}

impl Default for ModelLook {
    fn default() -> Self {
        Self { tint: [1.0; 3], opacity: 1.0, reflections: 1.0 }
    }
}

/// A device's render model.
#[derive(Clone)]
pub struct ModelInstance {
    /// The model.
    pub model: Arc<GpuModel>,
    /// Where it is, in the tracking space.
    pub placement: Placement,
}

/// How the boundary looks at the moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundaryLook {
    /// Colour of the walls in linear light, and their opacity.
    pub wall: [f32; 4],
    /// Colour and opacity of the line on the floor.
    pub floor_line: [f32; 4],
    /// Colour and opacity of the posts.
    pub posts: [f32; 4],
    /// Colour and opacity of the markers and the play area.
    pub marker_color: [f32; 4],
    /// Colour of the warning, and how much of it everything has, 0 to 1.
    pub warning: [f32; 4],
    /// Height of the floor.
    pub floor: f32,
    /// Height of the walls.
    pub height: f32,
    /// What the walls look like.
    pub walls: Walls,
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
    /// How much of the reach along the edge the walls take to fade away,
    /// beyond the distance of whoever makes them appear.
    pub softness: f32,
    /// How many cells the pattern has moved.
    pub moved: f32,
    /// Light beside the line on the floor, inside the room.
    pub floor_glow: f32,
    /// How much of the floor outside is filled.
    pub outside_fill: f32,
    /// The line on the floor shows everywhere, also far from everybody.
    pub outline: bool,
    /// How strongly the walls show everywhere, 0 to 1: 1 while the
    /// dashboard shows the whole boundary.
    pub everywhere: f32,
    /// Headset and controllers: x and z, how strongly the edge shows at
    /// them (0 to 1), and how far along the edge that reaches in metres.
    pub devices: [[f32; 4]; MAX_BOUNDARY_DEVICES],
    /// The same ones: height, how much of the warning colour the edge has at
    /// them (0 to 1), how far around them that reaches, and how far they are
    /// from the edge themselves, in metres.
    pub touches: [[f32; 4]; MAX_BOUNDARY_DEVICES],
    /// The middle and the front of the play area.
    pub markers: Markers,
}

impl Default for BoundaryLook {
    /// Nothing to be seen.
    fn default() -> Self {
        Self {
            wall: [0.0; 4],
            floor_line: [0.0; 4],
            posts: [0.0; 4],
            marker_color: [0.0; 4],
            warning: [0.0; 4],
            floor: 0.0,
            height: 2.0,
            walls: Walls::Grid,
            line: FloorLineKind::Solid,
            sizes: [0.34, 0.5, 0.01, 0.0225],
            fill: 0.0,
            top_fade: 0.0,
            top_line: false,
            softness: 0.65,
            moved: 0.0,
            floor_glow: 0.0,
            outside_fill: 0.0,
            outline: false,
            everywhere: 0.0,
            devices: [[0.0; 4]; MAX_BOUNDARY_DEVICES],
            touches: [[0.0; 4]; MAX_BOUNDARY_DEVICES],
            markers: Markers::default(),
        }
    }
}

/// Lines on the floor that are always there.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Markers {
    /// Middle of the play area, x and z.
    pub origin: [f32; 2],
    /// Its heading: rotation about the y axis in radians.
    pub yaw: f32,
    /// Width and depth of the play area.
    pub play_area: [f32; 2],
    /// A cross in the middle.
    pub center: bool,
    /// An arrow to the front.
    pub forward: bool,
    /// The play area's rectangle.
    pub show_play_area: bool,
}

/// Devices that can make the boundary appear.
pub const MAX_BOUNDARY_DEVICES: usize = 8;

/// What the walls of the boundary look like.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Walls {
    /// A grid.
    #[default]
    Grid,
    /// Posts.
    Posts,
    /// There are none.
    None,
    /// Squares with gaps between them.
    Squares,
    /// A plain see-through surface.
    Plain,
    /// Round dots.
    Dots,
    /// The edges of hexagons.
    Hexagons,
    /// Lines from side to side.
    Lines,
    /// Slanted lines.
    Diagonal,
}

/// How the line on the floor is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FloorLineKind {
    /// Unbroken.
    #[default]
    Solid,
    /// Dashes.
    Dashed,
    /// Dots.
    Dotted,
}

impl BoundaryLook {
    /// Whether anything of the walls and the line on the floor can be seen.
    pub fn shows(&self) -> bool {
        (self.wall[3] > 0.0 || self.floor_line[3] > 0.0 || self.posts[3] > 0.0)
            && (self.outline || self.everywhere > 0.0 || self.devices.iter().any(|d| d[2] > 0.0))
    }

    /// How many of the places for devices are in use, counted from the first.
    /// Who only warns counts too: a line that always shows takes the colour.
    pub fn devices_used(&self) -> usize {
        self.devices.iter().zip(&self.touches).rposition(|(device, touch)| device[2] > 0.0 || touch[1] > 0.0).map_or(0, |last| last + 1)
    }

    /// Whether the walls can be seen where somebody is close.
    pub fn wall_shows(&self) -> bool {
        self.wall[3] > 0.0 || (self.walls == Walls::Posts && self.posts[3] > 0.0)
    }
}

/// Everything one refresh shows, in the order it is drawn.
#[derive(Default)]
pub struct Picture {
    /// The eyes; without them nothing can be drawn.
    pub eyes: Option<[EyeView; 2]>,
    /// What is around the world.  Only drawn while the world doesn't hide it.
    pub surroundings: Option<Surroundings>,
    /// What the scene application drew, on black, lowest first.
    pub world: Vec<Drawn>,
    /// What moves in its lowest layer moves on.
    pub motion: Option<Motion>,
    /// How much of the world is seen instead of the surroundings, 0 to 1.
    pub world_weight: f32,
    /// Colours over the world, each multiplied by its alpha.
    pub fades: Vec<[f32; 4]>,
    /// Pictures of other programs, lowest first.
    pub overlays: Vec<Drawn>,
    /// How much everything so far is darkened, 0 to 1.
    pub dim: f32,
    /// The headset's camera, over everything so far.
    pub camera: Vec<CameraPicture>,
    /// The edge of the play area.
    pub boundary: Option<(Arc<BoundaryMesh>, BoundaryLook)>,
    /// The line of somebody who is drawing a new one, over it.
    pub new_line: Option<(Arc<BoundaryMesh>, BoundaryLook)>,
    /// The dashboard, lowest first.
    pub dashboard: Vec<Drawn>,
    /// Controllers and such.
    pub models: Vec<ModelInstance>,
    /// How they look.
    pub model_look: ModelLook,
    /// The colours all of it is shown in, if they aren't its own.
    pub grade: Option<Grade>,
}

impl Picture {
    /// Leave out the boundary, and the line of somebody who draws a new one.
    /// Returns whether any of it was to be seen.
    pub fn without_boundary(&mut self) -> bool {
        let line = self.new_line.take().is_some();
        self.boundary.take().is_some_and(|(_, look)| look.shows()) || line
    }

    /// Leave out the dashboard, and what comes and goes with it.  Returns
    /// whether any of it was to be seen.
    pub fn without_dashboard(&mut self) -> bool {
        if self.dashboard.is_empty() && self.dim <= 0.0 {
            return false;
        }
        self.dashboard.clear();
        self.dim = 0.0;
        if self.world_weight >= 0.5 {
            // A program that is seen draws the controllers itself.
            self.models.clear();
        }
        true
    }

    /// Begin a new one, with the memory of the last.
    pub fn clear(&mut self) {
        self.eyes = None;
        self.surroundings = None;
        self.world.clear();
        self.motion = None;
        self.world_weight = 0.0;
        self.fades.clear();
        self.overlays.clear();
        self.dim = 0.0;
        self.camera.clear();
        self.boundary = None;
        self.new_line = None;
        self.dashboard.clear();
        self.models.clear();
        self.grade = None;
    }
}
