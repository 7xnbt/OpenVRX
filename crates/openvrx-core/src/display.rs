//! What a headset's display looks like, and how a finished frame reaches it.
//!
//! The component that owns the hardware (a SteamVR driver, the simulator)
//! implements [`HeadsetDisplay`]; the compositor only ever sees that trait.
//! There are three ways a frame can reach a panel, all of which exist in
//! shipping headsets:
//!
//! * the panel is a display of this PC, and the compositor scans out to it
//!   itself ([`HeadsetOutput::Display`]),
//! * the driver takes the eye images and does everything else: Quest Link,
//!   streamers, PSVR2 ([`HeadsetOutput::DriverDirect`],
//!   `IVRDriverDirectModeComponent` in OpenVR), or
//! * the driver takes the finished, distorted image: wireless adapters
//!   ([`HeadsetOutput::Virtual`], `IVRVirtualDisplay`).
//!
//! Nothing here depends on a graphics API: textures are the shared handles
//! Windows passes between processes.

mod packed;

use std::sync::Arc;

use glam::Mat4;
use serde::{Deserialize, Serialize};

/// One of the two eyes, also usable as an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Eye {
    /// Left eye, index 0.
    Left = 0,
    /// Right eye, index 1.
    Right = 1,
}

impl Eye {
    /// Both eyes, left first.
    pub const BOTH: [Eye; 2] = [Eye::Left, Eye::Right];

    /// 0 for the left eye, 1 for the right one.
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// The edges of an eye's view, as tangents of the angles from straight ahead.
///
/// x grows to the right and y up, as in OpenXR: `left` and `down` are
/// negative for any ordinary lens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Fov {
    /// Tangent of the left edge (negative).
    pub left: f32,
    /// Tangent of the right edge.
    pub right: f32,
    /// Tangent of the upper edge.
    pub up: f32,
    /// Tangent of the lower edge (negative).
    pub down: f32,
}

impl Fov {
    /// The same angle to every side.
    pub fn symmetric(half_angle_degrees: f32) -> Self {
        let t = half_angle_degrees.to_radians().tan();
        Self { left: -t, right: t, up: t, down: -t }
    }

    /// From `IVRDisplayComponent::GetProjectionRaw`, whose names mislead:
    /// `top` is the tangent of the *lower* edge of the view, and `bottom`
    /// that of the upper one, both with y pointing up.  Valve's formula for
    /// the projection matrix treats them that way, and so do drivers.  Only
    /// headsets that show more below than above, as the Quest, tell the
    /// difference.
    pub fn from_openvr_raw(left: f32, right: f32, top: f32, bottom: f32) -> Self {
        Self { left, right, up: bottom, down: top }
    }

    /// As `GetProjectionRaw` returns it: left, right, top, bottom.
    pub fn to_openvr_raw(self) -> [f32; 4] {
        [self.left, self.right, self.down, self.up]
    }

    /// The view of an eye that looks straight ahead and sees what this eye
    /// does, which is turned in the head as `eye_to_head` says.
    ///
    /// Every edge moves by the angle of the turn, as SteamVR does it.  That
    /// is exact on the axes; the outer corners, which no lens shows, may end
    /// up a little short.
    pub fn straightened(self, eye_to_head: &[[f32; 4]; 3]) -> Self {
        // Where the eye looks is the opposite of its z axis.
        let [x, y, z] = [eye_to_head[0][2], eye_to_head[1][2], eye_to_head[2][2]];
        let (right, up) = ((-x).atan2(z), (-y).atan2(z));
        // An edge can't be beside or behind the eye.
        let turned = |edge: f32, by: f32| if by == 0.0 { edge } else { (edge.atan() + by).clamp(-1.5, 1.5).tan() };
        Self { left: turned(self.left, right), right: turned(self.right, right), up: turned(self.up, up), down: turned(self.down, up) }
    }

    /// From angles in radians, as in `XrFovf`.
    pub fn from_angles(left: f32, right: f32, up: f32, down: f32) -> Self {
        Self { left: left.tan(), right: right.tan(), up: up.tan(), down: down.tan() }
    }

    /// Angles in radians: left, right, up, down.
    pub fn to_angles(self) -> [f32; 4] {
        [self.left.atan(), self.right.atan(), self.up.atan(), self.down.atan()]
    }

    /// Width of the view on a plane one metre away.
    pub fn width(self) -> f32 {
        self.right - self.left
    }

    /// Height of the view on a plane one metre away.
    pub fn height(self) -> f32 {
        self.up - self.down
    }

    /// True when the view has an area and every edge is a usable number.
    pub fn is_valid(self) -> bool {
        [self.left, self.right, self.up, self.down].iter().all(|v| v.is_finite()) && self.width() > 1e-3 && self.height() > 1e-3
    }

    /// A view of `fraction` of this one's angles, for the field-of-view
    /// limit: 0.8 turns 100 degrees into 80.
    pub fn narrowed(self, fraction: f32) -> Self {
        let fraction = fraction.clamp(0.05, 1.0);
        if fraction == 1.0 {
            return self;
        }
        let [left, right, up, down] = self.to_angles();
        Self::from_angles(left * fraction, right * fraction, up * fraction, down * fraction)
    }

    /// Where a direction lands in the image, u to the right and v down, both
    /// 0..1 inside the view.  `None` for directions behind the eye.
    pub fn project(self, direction: glam::Vec3) -> Option<[f32; 2]> {
        if direction.z >= -1e-6 {
            return None;
        }
        let (x, y) = (direction.x / -direction.z, direction.y / -direction.z);
        Some([(x - self.left) / self.width(), (self.up - y) / self.height()])
    }

    /// Right-handed projection matrix with depth 0 at `near` and 1 at `far`
    /// (Direct3D's and OpenVR's convention).
    pub fn projection(self, near: f32, far: f32) -> Mat4 {
        let (w, h) = (1.0 / self.width(), 1.0 / self.height());
        Mat4::from_cols_array_2d(&[
            [2.0 * w, 0.0, 0.0, 0.0],
            [0.0, 2.0 * h, 0.0, 0.0],
            [(self.right + self.left) * w, (self.up + self.down) * h, -far / (far - near), -1.0],
            [0.0, 0.0, -far * near / (far - near), 0.0],
        ])
    }
}

/// A rectangle in pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    /// Left edge.
    pub x: i32,
    /// Upper edge.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// Where the three colours of one point of the panel are found in the
/// rendered image of that eye (0,0 upper left to 1,1 lower right).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DistortionPoint {
    /// Where red is sampled.
    pub red: [f32; 2],
    /// Where green is sampled.
    pub green: [f32; 2],
    /// Where blue is sampled.
    pub blue: [f32; 2],
}

impl DistortionPoint {
    /// No distortion at `uv`.
    pub const fn identity(uv: [f32; 2]) -> Self {
        Self { red: uv, green: uv, blue: uv }
    }
}

/// The lens correction of one eye, sampled on a regular grid over the part
/// of the panel that eye sees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistortionGrid {
    /// Cells across.
    pub columns: u32,
    /// Cells down.
    pub rows: u32,
    /// `(columns + 1) * (rows + 1)` points, row by row from the top.
    #[serde(with = "packed")]
    pub points: Vec<DistortionPoint>,
}

impl DistortionGrid {
    /// Sample a distortion function on a grid.  `f` gets panel coordinates
    /// 0..1 from the upper left of the eye's viewport.
    pub fn sample(columns: u32, rows: u32, mut f: impl FnMut([f32; 2]) -> DistortionPoint) -> Self {
        let (columns, rows) = (columns.max(1), rows.max(1));
        let mut points = Vec::with_capacity(((columns + 1) * (rows + 1)) as usize);
        for row in 0..=rows {
            for column in 0..=columns {
                points.push(f([column as f32 / columns as f32, row as f32 / rows as f32]));
            }
        }
        Self { columns, rows, points }
    }

    /// A grid that changes nothing.
    pub fn identity() -> Self {
        Self::sample(1, 1, DistortionPoint::identity)
    }

    /// True when the number of points fits the grid's size and all of them
    /// are numbers.
    pub fn is_valid(&self) -> bool {
        self.columns > 0
            && self.rows > 0
            && self.points.len() == ((self.columns + 1) * (self.rows + 1)) as usize
            && self.points.iter().all(|p| [p.red, p.green, p.blue].iter().flatten().all(|v| v.is_finite()))
    }

    /// The correction at any place, in the panel coordinates of
    /// [`DistortionGrid::sample`]: between the points of the grid by the four
    /// around it, and beyond its edge by how the outermost cell goes on.
    pub fn at(&self, uv: [f32; 2]) -> DistortionPoint {
        let along = |place: f32, cells: u32| {
            let place = if place.is_finite() { place * cells as f32 } else { 0.0 };
            let cell = place.floor().clamp(0.0, cells.saturating_sub(1) as f32);
            (cell as usize, place - cell)
        };
        let ((column, x), (row, y)) = (along(uv[0], self.columns), along(uv[1], self.rows));
        let mut result = DistortionPoint { red: [0.0; 2], green: [0.0; 2], blue: [0.0; 2] };
        let weights = [(0, 0, (1.0 - x) * (1.0 - y)), (1, 0, x * (1.0 - y)), (0, 1, (1.0 - x) * y), (1, 1, x * y)];
        for (right, down, weight) in weights {
            let Some(point) = self.points.get((row + down) * (self.columns as usize + 1) + column + right) else {
                return DistortionPoint::identity(uv);
            };
            for (sum, value) in [(&mut result.red, point.red), (&mut result.green, point.green), (&mut result.blue, point.blue)] {
                sum[0] += value[0] * weight;
                sum[1] += value[1] * weight;
            }
        }
        result
    }
}

/// One eye's half of the display.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EyeGeometry {
    /// The part of the panel this eye sees.
    pub viewport: PixelRect,
    /// The view through the lens.
    pub fov: Fov,
    /// Where the eye is in the head: row-major 3x4, head from eye.
    pub eye_to_head: [[f32; 4]; 3],
    /// Lens correction.
    pub distortion: DistortionGrid,
    /// Triangles of the part of the rendered image the lens never shows,
    /// three points each in 0..1 image coordinates (empty: unknown).
    #[serde(default)]
    pub hidden_area: Vec<[f32; 2]>,
}

/// How a program draws the view of one eye; see [`DisplayGeometry::camera`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EyeCamera {
    /// Its view.
    pub fov: Fov,
    /// Where it is in the head: row-major 3x4, head from eye.
    pub eye_to_head: [[f32; 4]; 3],
}

/// Identifies a monitor model: the manufacturer and product numbers of its
/// EDID, in the byte order OpenVR's properties use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EdidId {
    /// Manufacturer (three packed letters).
    pub vendor: u16,
    /// Product code.
    pub product: u16,
}

impl EdidId {
    /// The manufacturer's three letters, e.g. `HVR`.
    pub fn vendor_letters(self) -> String {
        // EDID stores the number big endian; OpenVR reads it little endian.
        let v = self.vendor.swap_bytes();
        [(v >> 10) & 31, (v >> 5) & 31, v & 31]
            .iter()
            .map(|n| char::from(b'@' + *n as u8))
            .collect()
    }
}

impl std::fmt::Display for EdidId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{:04X}", self.vendor_letters(), self.product)
    }
}

/// How the picture is compressed on the cable to the panel (VESA Display
/// Stream Compression), as the headset's driver asks for it.  A panel that
/// expects it stays dark when it gets the picture uncompressed; the PS VR2
/// is one.  The numbers are those of OpenVR's `Prop_DSCVersion_Int32`,
/// `Prop_DSCSliceCount_Int32` and `Prop_DSCBPPx16_Int32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StreamCompression {
    /// The version of DSC, as two hex digits: `0x11` is 1.1, `0x12` 1.2.
    pub version: u32,
    /// How many slices each line is cut into.
    pub slices: u32,
    /// Bits per pixel after compression, times 16.
    pub bits_per_pixel_x16: u32,
}

/// How long after a refresh the panel lights up, from what its driver says.
///
/// Many drivers don't say it, as that of the first Vive, or say 0, as ALVR's.
/// That doesn't mean "at once": SteamVR takes the time of one refresh then,
/// which is how long the picture is on its way to the panel.  Without it
/// every pose would be predicted for a moment that is a whole refresh too
/// early, and the world would drag behind the head.
///
/// `lit`: how long the panel takes from its first line to its last, for the
/// few drivers that say so.  The middle of the picture counts.
pub fn photon_delay_secs(said: Option<f32>, lit: Option<f32>, refresh_hz: f32) -> f32 {
    let usual = || if refresh_hz.is_finite() && refresh_hz > 0.0 { 1.0 / refresh_hz } else { 0.0 };
    let usable = |secs: &f32| secs.is_finite() && *secs > 0.0;
    said.filter(usable).unwrap_or_else(usual) + lit.filter(usable).map_or(0.0, |secs| secs.min(usual()) / 2.0)
}

/// Everything static about a headset's display.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayGeometry {
    /// Size of the panel, and where it lies on the desktop when it extends
    /// the desktop.
    pub window: PixelRect,
    /// The panel shows up as an ordinary monitor.
    pub on_desktop: bool,
    /// There is a panel at all (false: a driver for testing).
    pub real: bool,
    /// Suggested size of each eye's rendered image at 100 % resolution.
    pub recommended_size: [u32; 2],
    /// Left and right eye.
    pub eyes: [EyeGeometry; 2],
    /// Refresh rate, as the headset's driver says.  Once the panel runs, the
    /// one it really has ([`HeadsetDisplay::runs_at`]).
    pub refresh_hz: f32,
    /// The refresh rate the user wants, if they have chosen one.  Counts
    /// where OpenVRX opens the panel itself; see
    /// [`mode_hz`](Self::mode_hz).
    #[serde(default)]
    pub wanted_hz: Option<f32>,
    /// Time from vsync until the panel lights up
    /// ([`photon_delay_secs`]).
    pub vsync_to_photons_secs: f32,
    /// Monitor model, to find the panel among the PC's displays.
    #[serde(default)]
    pub edid: Option<EdidId>,
    /// The picture has to be compressed on the cable (`None`: it isn't).
    #[serde(default)]
    pub dsc: Option<StreamCompression>,
    /// Programs draw with eyes that look straight ahead, although the
    /// panels are turned in the headset (`false`: with the eyes as they
    /// are).  The Valve Index wants that: many programs can't draw with
    /// turned eyes.
    #[serde(default)]
    pub straight_cameras: bool,
}

impl DisplayGeometry {
    /// What programs draw an eye's view with.  `eyes` always describes the
    /// headset as it is, for the compositor: it turns the pictures of
    /// [`straight_cameras`](Self::straight_cameras) back for the panels.
    pub fn camera(&self, eye: usize) -> EyeCamera {
        let EyeGeometry { fov, eye_to_head, .. } = &self.eyes[eye];
        if !self.straight_cameras {
            return EyeCamera { fov: *fov, eye_to_head: *eye_to_head };
        }
        let mut straight = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        for (row, real) in straight.iter_mut().zip(eye_to_head) {
            row[3] = real[3];
        }
        EyeCamera { fov: fov.straightened(eye_to_head), eye_to_head: straight }
    }

    /// The refresh rate to look for among the panel's modes.
    pub fn mode_hz(&self) -> f32 {
        self.wanted_hz.unwrap_or(self.refresh_hz)
    }

    /// Time between two refreshes.
    pub fn frame_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f64(1.0 / (self.refresh_hz.clamp(10.0, 1000.0) as f64))
    }

    /// Distance between the eyes in metres.
    pub fn ipd(&self) -> f32 {
        (self.eyes[1].eye_to_head[0][3] - self.eyes[0].eye_to_head[0][3]).abs()
    }

    /// Whether nothing differs but where the eyes are in the head, as when
    /// somebody turns the headset's IPD knob: images, meshes and all that was
    /// found out about the lenses go on being right.  How the eyes are turned
    /// is part of that.
    pub fn is_same_but_for_places(&self, other: &Self) -> bool {
        // Every field by its name, so that a new one can't be forgotten here.
        let Self {
            window,
            on_desktop,
            real,
            recommended_size,
            eyes,
            refresh_hz,
            wanted_hz,
            vsync_to_photons_secs,
            edid,
            dsc,
            straight_cameras,
        } = self;
        (window, on_desktop, real, recommended_size) == (&other.window, &other.on_desktop, &other.real, &other.recommended_size)
            && (refresh_hz, wanted_hz, vsync_to_photons_secs) == (&other.refresh_hz, &other.wanted_hz, &other.vsync_to_photons_secs)
            && (edid, dsc, straight_cameras) == (&other.edid, &other.dsc, &other.straight_cameras)
            && eyes.iter().zip(&other.eyes).all(|(eye, others)| {
                let EyeGeometry { viewport, fov, eye_to_head, distortion, hidden_area } = eye;
                let turned_alike = eye_to_head.iter().zip(&others.eye_to_head).all(|(row, theirs)| row[..3] == theirs[..3]);
                turned_alike
                    && (viewport, fov, hidden_area) == (&others.viewport, &others.fov, &others.hidden_area)
                    && *distortion == others.distortion
            })
    }

    /// Check what a driver reported before anything is built on it.
    pub fn validate(&self) -> Result<(), String> {
        if self.window.width == 0 || self.window.height == 0 {
            return Err(format!("the display is {}x{} pixels", self.window.width, self.window.height));
        }
        if !self.refresh_hz.is_finite() || !(10.0..=1000.0).contains(&self.refresh_hz) {
            return Err(format!("a refresh rate of {} Hz", self.refresh_hz));
        }
        if self.recommended_size.iter().any(|s| !(16..=16384).contains(s)) {
            return Err(format!("a render size of {}x{}", self.recommended_size[0], self.recommended_size[1]));
        }
        for (eye, name) in self.eyes.iter().zip(["left", "right"]) {
            if !eye.fov.is_valid() {
                return Err(format!("an unusable view for the {name} eye: {:?}", eye.fov));
            }
            if !eye.distortion.is_valid() {
                return Err(format!("an unusable lens correction for the {name} eye"));
            }
            if eye.viewport.width == 0 || eye.viewport.height == 0 {
                return Err(format!("an empty viewport for the {name} eye"));
            }
        }
        Ok(())
    }
}

/// Textures a driver allocated for the compositor to draw into.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SwapTextureSet {
    /// Shared handles; unused ones are 0.
    pub handles: [u64; 3],
    /// `VRSwapTextureFlag`: bit 0 set when they are NT handles.
    pub flags: u32,
}

/// Size and format of the textures asked of a driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapTextureDesc {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `DXGI_FORMAT` number.
    pub format: u32,
    /// Samples per pixel.
    pub sample_count: u32,
}

/// One eye of a layer handed to a driver that presents by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriverLayerEye {
    /// Texture made by [`DriverDirectMode::create_textures`].
    pub texture: u64,
    /// Depth texture, or 0.
    pub depth: u64,
    /// Used part of the texture: u0, v0, u1, v1.
    pub bounds: [f32; 4],
    /// Projection the depth buffer was drawn with (row major).
    pub projection: [[f32; 4]; 4],
    /// Head pose the image was drawn for (row-major 3x4).
    pub head_pose: [[f32; 4]; 3],
    /// How far ahead that pose was predicted, in seconds from now.
    pub prediction_secs: f32,
}

/// Frame timing a driver that presents by itself reports back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DriverFrameTiming {
    /// Times the frame was shown.
    pub presents: u32,
    /// Times it was shown later than intended.
    pub mispresented: u32,
    /// Frames dropped.
    pub dropped: u32,
    /// Reprojection flags.
    pub reprojection_flags: u32,
}

/// A driver that shows the eye images by itself.
pub trait DriverDirectMode: Send + Sync {
    /// Allocate textures for the process `pid` to draw into.
    fn create_textures(&self, pid: u32, desc: SwapTextureDesc) -> Option<SwapTextureSet>;
    /// Free the set that `handle` belongs to.
    fn destroy_textures(&self, handle: u64);
    /// Free everything allocated for `pid`.
    fn destroy_all_textures(&self, pid: u32);
    /// Which texture of each eye's set to draw into next.
    fn next_texture(&self, sets: [u64; 2]) -> [u32; 2];
    /// Add a layer to the coming frame.
    fn submit_layer(&self, eyes: [DriverLayerEye; 2]);
    /// Show the submitted layers.  `sync` is a shared texture whose keyed
    /// mutex the driver waits for before it reads them, or 0.
    fn present(&self, sync: u64);
    /// Called after `present`; `frames_to_throttle` refreshes are skipped.
    fn post_present(&self, frames_to_throttle: u32, additional_frames_to_predict: u32);
    /// What became of the last frame.
    fn frame_timing(&self) -> DriverFrameTiming;
}

/// A driver that shows the finished image, such as a wireless adapter's.
pub trait VirtualDisplay: Send + Sync {
    /// Show the shared texture `image`.
    fn present(&self, image: u64, frame_id: u64, vsync_time_secs: f64);
    /// Wait until the last image starts scanning out.
    fn wait_for_present(&self);
    /// Seconds since the last vsync, and its number.
    fn time_since_last_vsync(&self) -> Option<(f32, u64)>;
}

/// The way frames reach the panel.
#[derive(Clone)]
pub enum HeadsetOutput {
    /// The compositor scans out to the panel itself.
    Display,
    /// The driver takes the eye images.
    DriverDirect(Arc<dyn DriverDirectMode>),
    /// The driver takes the finished image.
    Virtual(Arc<dyn VirtualDisplay>),
}

impl std::fmt::Debug for HeadsetOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HeadsetOutput::Display => "Display",
            HeadsetOutput::DriverDirect(_) => "DriverDirect",
            HeadsetOutput::Virtual(_) => "Virtual",
        })
    }
}

/// The display of a connected headset.
pub trait HeadsetDisplay: Send + Sync {
    /// Current geometry.  Cheap: returns a shared copy that is replaced when
    /// the driver reports a change (IPD, refresh rate, ...).
    fn geometry(&self) -> Arc<DisplayGeometry>;

    /// How frames reach the panel.
    fn output(&self) -> HeadsetOutput;

    /// Time of the last vsync the driver reported, on the runtime's clock.
    fn last_vsync(&self) -> Option<crate::time::Timestamp> {
        None
    }

    /// The LUID of the graphics card on which its driver wants to be given
    /// pictures, when it says so.  Counts for [`HeadsetOutput::Virtual`] only:
    /// one that shows them itself makes the textures for them, on its card.
    fn graphics_card(&self) -> Option<u64> {
        None
    }

    /// The compositor has opened the panel, which refreshes at `hz` now and
    /// can do so at `rates`.  Whoever asks the headset gets to hear these
    /// from then on, as from SteamVR; a driver often knows only one rate.
    fn runs_at(&self, hz: f32, rates: &[f32]) {
        let _ = (hz, rates);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    const IDENTITY: [[f32; 4]; 3] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

    fn geometry() -> DisplayGeometry {
        let eye = |x: i32, offset: f32| EyeGeometry {
            viewport: PixelRect { x, y: 0, width: 1080, height: 1200 },
            fov: Fov::symmetric(50.0),
            eye_to_head: {
                let mut m = IDENTITY;
                m[0][3] = offset;
                m
            },
            distortion: DistortionGrid::identity(),
            hidden_area: Vec::new(),
        };
        DisplayGeometry {
            window: PixelRect { x: 0, y: 0, width: 2160, height: 1200 },
            on_desktop: false,
            real: true,
            recommended_size: [1512, 1680],
            eyes: [eye(0, -0.0315), eye(1080, 0.0315)],
            refresh_hz: 90.0,
            wanted_hz: None,
            vsync_to_photons_secs: 0.011,
            edid: None,
            dsc: None,
            straight_cameras: false,
        }
    }

    #[test]
    fn openvr_fov_round_trips() {
        // Values of a Vive: top is negative there.
        let [left, right, top, bottom] = [-1.39, 1.25, -1.47, 1.46];
        let fov = Fov::from_openvr_raw(left, right, top, bottom);
        assert!(fov.is_valid());
        assert_eq!((fov.up, fov.down), (1.46, -1.47));
        assert_eq!(fov.to_openvr_raw(), [left, right, top, bottom]);
        // Valve's formula for the matrix that belongs to these values.
        let matrix = fov.projection(0.1, 100.0).transpose().to_cols_array_2d();
        assert!((matrix[0][2] - (right + left) / (right - left)).abs() < 1e-6);
        assert!((matrix[1][2] - (bottom + top) / (bottom - top)).abs() < 1e-6);
    }

    /// Eye geometry as of a headset whose panels are turned outwards and a
    /// little down.
    fn canted() -> DisplayGeometry {
        let mut geometry = geometry();
        for (eye, side) in geometry.eyes.iter_mut().zip([1.0f32, -1.0]) {
            let turn = glam::Mat3::from_rotation_y(side * 5f32.to_radians()) * glam::Mat3::from_rotation_x(-2f32.to_radians());
            for (row, turned) in eye.eye_to_head.iter_mut().zip(turn.transpose().to_cols_array_2d()) {
                row[..3].copy_from_slice(&turned);
            }
            eye.fov = Fov { left: -1.2, right: 1.0, up: 1.1, down: -1.3 };
        }
        geometry
    }

    #[test]
    fn a_straight_camera_sees_what_the_turned_eye_does() {
        let mut geometry = canted();
        assert_eq!(geometry.camera(0), EyeCamera { fov: geometry.eyes[0].fov, eye_to_head: geometry.eyes[0].eye_to_head });
        geometry.straight_cameras = true;
        for (index, eye) in geometry.eyes.iter().enumerate() {
            let camera = geometry.camera(index);
            assert_eq!(camera.eye_to_head.map(|row| row[3]), eye.eye_to_head.map(|row| row[3]), "it stays where it is");
            assert_eq!(camera.eye_to_head.map(|row| [row[0], row[1], row[2]]), IDENTITY.map(|row| [row[0], row[1], row[2]]));
            // Directions of the turned eye at the middles of its edges are
            // at the edges of the straight one.
            let seen = |x: f32, y: f32| {
                let direction = Vec3::new(x, y, -1.0);
                let head = Vec3::from_array(eye.eye_to_head.map(|row| Vec3::new(row[0], row[1], row[2]).dot(direction)));
                camera.fov.project(head).unwrap()
            };
            // An eye that is turned both ways sees a slanted rectangle, of
            // which the straight one misses up to three thousandths.  What
            // is drawn stays in its place: only the outermost edge is lost.
            let near = |found: f32, wanted: f32| assert!((found - wanted).abs() < 3e-3, "{found} instead of {wanted}");
            near(seen(eye.fov.left, 0.0)[0], 0.0);
            near(seen(eye.fov.right, 0.0)[0], 1.0);
            near(seen(0.0, eye.fov.up)[1], 0.0);
            near(seen(0.0, eye.fov.down)[1], 1.0);
        }
        let [left, right] = [0, 1].map(|eye| geometry.camera(eye).fov);
        assert!(left.left < -1.2 && left.right < 1.0 && right.left > -1.2 && right.right > 1.0, "each sees more to its own side");

        // Panels that are only turned to the sides, as the Valve Index has
        // them: the sides are exact.
        let (sin, cos) = 5f32.to_radians().sin_cos();
        let sideways = [[cos, 0.0, sin, 0.0], [0.0, 1.0, 0.0, 0.0], [-sin, 0.0, cos, 0.0]];
        let turned = geometry.eyes[0].fov.straightened(&sideways);
        for (edge, found) in [(-1.2f32, turned.left), (1.0, turned.right)] {
            let wanted = (edge * cos - sin) / (edge * sin + cos);
            assert!((found - wanted).abs() < 1e-5, "{found} instead of {wanted}");
        }
        assert_eq!((turned.up, turned.down), (1.1, -1.3));
    }

    #[test]
    fn projection_puts_the_edges_at_the_edges() {
        let fov = Fov { left: -1.39, right: 1.25, up: 1.47, down: -1.46 };
        let m = fov.projection(0.1, 100.0);
        let ndc = |x: f32, y: f32, z: f32| m.project_point3(Vec3::new(x, y, z));
        // On the plane one metre ahead the tangents are positions.
        let upper_left = ndc(fov.left, fov.up, -1.0);
        assert!((upper_left.x + 1.0).abs() < 1e-5 && (upper_left.y - 1.0).abs() < 1e-5, "{upper_left}");
        let lower_right = ndc(fov.right, fov.down, -1.0);
        assert!((lower_right.x - 1.0).abs() < 1e-5 && (lower_right.y + 1.0).abs() < 1e-5, "{lower_right}");
        assert!(ndc(0.0, 0.0, -0.1).z.abs() < 1e-5);
        assert!((ndc(0.0, 0.0, -100.0).z - 1.0).abs() < 1e-5);
    }

    #[test]
    fn project_agrees_with_the_matrix() {
        let fov = Fov { left: -1.2, right: 1.0, up: 1.1, down: -1.3 };
        let point = Vec3::new(0.4, -0.3, -2.0);
        let uv = fov.project(point).unwrap();
        let ndc = fov.projection(0.1, 10.0).project_point3(point);
        assert!((uv[0] - (ndc.x * 0.5 + 0.5)).abs() < 1e-5);
        assert!((uv[1] - (0.5 - ndc.y * 0.5)).abs() < 1e-5);
        assert!(fov.project(Vec3::Z).is_none());
    }

    #[test]
    fn a_panel_whose_delay_is_not_said_lights_up_a_refresh_later() {
        assert_eq!(photon_delay_secs(Some(0.004), None, 90.0), 0.004);
        assert!((photon_delay_secs(Some(0.004), Some(0.002), 90.0) - 0.005).abs() < 1e-6, "the middle of the picture");
        assert_eq!(photon_delay_secs(Some(0.004), Some(f32::NAN), 90.0), 0.004);
        for unsaid in [None, Some(0.0), Some(-1.0), Some(f32::NAN), Some(f32::INFINITY)] {
            assert_eq!(photon_delay_secs(unsaid, None, 90.0), 1.0 / 90.0, "{unsaid:?}");
        }
        assert_eq!(photon_delay_secs(None, None, 0.0), 0.0);
    }

    #[test]
    fn narrowing_scales_the_angles() {
        let half = Fov::symmetric(50.0).narrowed(0.5);
        assert!((half.right - 25f32.to_radians().tan()).abs() < 1e-6);
        let full = Fov { left: -1.39, right: 1.25, up: 1.47, down: -1.46 };
        assert_eq!(full.narrowed(1.0), full);
        assert!(full.narrowed(0.3).is_valid());
    }

    #[test]
    fn distortion_grids_cover_the_viewport() {
        let grid = DistortionGrid::sample(4, 3, DistortionPoint::identity);
        assert!(grid.is_valid());
        assert_eq!(grid.points.len(), 20);
        assert_eq!(grid.points[0].green, [0.0, 0.0]);
        assert_eq!(grid.points[19].green, [1.0, 1.0]);
        assert_eq!(grid.points[4].green, [1.0, 0.0]);
        let mut broken = grid;
        broken.points[3].blue[0] = f32::NAN;
        assert!(!broken.is_valid());
    }

    #[test]
    fn the_correction_is_known_between_and_beyond_the_points() {
        // A function that is straight inside of every cell.
        let straight = |uv: [f32; 2]| DistortionPoint {
            red: [2.0 * uv[0] - 0.5, uv[1]],
            green: uv,
            blue: [uv[0], 3.0 * uv[1] + uv[0]],
        };
        let grid = DistortionGrid::sample(8, 5, straight);
        for uv in [[0.0, 0.0], [1.0, 1.0], [0.37, 0.81], [1.5, 0.5], [-0.2, 0.3]] {
            let (found, expected) = (grid.at(uv), straight(uv));
            for (a, b) in [(found.red, expected.red), (found.green, expected.green), (found.blue, expected.blue)] {
                assert!((a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5, "{uv:?}: {found:?} instead of {expected:?}");
            }
        }
        assert!(grid.at([f32::NAN, f32::INFINITY]).green.iter().all(|v| v.is_finite()));
        let empty = DistortionGrid { columns: 4, rows: 4, points: Vec::new() };
        assert_eq!(empty.at([0.25, 0.5]), DistortionPoint::identity([0.25, 0.5]));
    }

    #[test]
    fn edid_vendors_are_readable() {
        // HTC Vive: HVR, stored big endian as 0x22D2, read as 0xD222.
        let vive = EdidId { vendor: 0xD222, product: 0xAA01 };
        assert_eq!(vive.vendor_letters(), "HVR");
        assert_eq!(vive.to_string(), "HVR:AA01");
    }

    #[test]
    fn eyes_that_only_move_leave_the_rest_as_it_is() {
        let before = geometry();
        let changed = |change: fn(&mut DisplayGeometry)| {
            let mut after = before.clone();
            change(&mut after);
            assert_ne!(after, before);
            after.is_same_but_for_places(&before)
        };
        assert!(before.is_same_but_for_places(&before.clone()));
        assert!(changed(|g| g.eyes[1].eye_to_head[0][3] += 0.001) && changed(|g| g.eyes[0].eye_to_head[2][3] -= 0.01));
        assert!(!changed(|g| g.eyes[1].eye_to_head[0][2] += 0.1), "turned");
        assert!(!changed(|g| g.eyes[0].fov.left -= 0.1) && !changed(|g| g.eyes[0].viewport.x += 1));
        assert!(!changed(|g| g.eyes[1].distortion.points[0].red[0] += 0.1) && !changed(|g| g.eyes[1].hidden_area.push([0.0; 2])));
        assert!(!changed(|g| g.recommended_size[0] += 1) && !changed(|g| g.refresh_hz += 1.0) && !changed(|g| g.wanted_hz = Some(1.0)));
        assert!(!changed(|g| g.straight_cameras = !g.straight_cameras) && !changed(|g| g.on_desktop = !g.on_desktop));
    }

    #[test]
    fn geometry_is_checked_before_use() {
        let good = geometry();
        assert_eq!(good.validate(), Ok(()));
        assert!((good.ipd() - 0.063).abs() < 1e-6);
        let mut bad = good.clone();
        bad.refresh_hz = 0.0;
        assert!(bad.validate().unwrap_err().contains("refresh"));
        let mut bad = good.clone();
        bad.eyes[1].fov.right = f32::INFINITY;
        assert!(bad.validate().unwrap_err().contains("right eye"));
        let mut bad = good;
        bad.eyes[0].distortion.points.pop();
        assert!(bad.validate().unwrap_err().contains("lens correction"));
    }
}
