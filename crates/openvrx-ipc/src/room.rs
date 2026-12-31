//! The room and what a program sees of it: origins, boundary and the
//! surroundings behind everything.

use openvrx_core::events::SetupPlace;
use serde::{Deserialize, Serialize};

/// What there is to know about the room besides the room itself, for the
/// apps that set it up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomStatus {
    /// Where it is being set up at the moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_up_by: Option<SetupPlace>,
    /// The user has left a setup in the headset and can still go on with it.
    #[serde(default)]
    pub left: bool,
    /// The tracking space the room belongs to, once that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// The dashboard is open in the headset.
    #[serde(default)]
    pub dashboard: bool,
}

/// A place in the tracking space to count from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RoomOrigin {
    /// Position in metres.
    pub position: [f32; 3],
    /// Heading: rotation about the y axis in radians.
    pub yaw: f32,
}

/// The room, as programs read it and tools for its calibration change it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RoomDetail {
    /// The user or a tool has set it up; otherwise these are guesses.
    pub calibrated: bool,
    /// The standing origin: on the floor, in the middle of the play area.
    pub standing: RoomOrigin,
    /// The seated origin: at the user's eyes.
    pub seated: RoomOrigin,
    /// Width and depth of the play area, which is turned like the standing
    /// origin; 0 without one.
    pub play_area: [f32; 2],
    /// Corners of the boundary as x and z from the standing origin,
    /// counter-clockwise; empty when none was drawn.
    pub boundary: Vec<[f32; 2]>,
}

/// How the images of a [`Sky`] cover it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyLayout {
    /// One image with all directions, by longitude and latitude.
    Panorama,
    /// Two of them, for the left and the right eye.
    StereoPanorama,
    /// Six squares: front, back, left, right, top, bottom.
    Cube,
}

impl SkyLayout {
    /// Number of images.
    pub fn images(self) -> usize {
        match self {
            SkyLayout::Panorama => 1,
            SkyLayout::StereoPanorama => 2,
            SkyLayout::Cube => 6,
        }
    }
}

/// An image of a [`Sky`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyImage {
    /// Swapchain of the session.
    pub swapchain: u32,
    /// Image number.
    pub image: u32,
    /// Array slice.
    pub slice: u32,
}

/// Surroundings a program brings along, for the time it loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sky {
    /// How the images cover the sky.
    pub layout: SkyLayout,
    /// As many as the layout needs.
    pub images: Vec<SkyImage>,
    /// Value the session's fence reaches when they are drawn; 0 when they
    /// are.
    pub fence_value: u64,
}
