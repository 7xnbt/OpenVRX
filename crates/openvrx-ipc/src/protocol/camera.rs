//! What the runtime says about the headset's camera.  Its pictures don't go
//! through the pipe: the headset shows them, and for a window on the desktop
//! they are in shared memory ([`crate::shared::camera_block_name`]).

use openvrx_core::camera::{Bend, CameraFeed, CameraInfo, CameraState, Lens};
use serde::{Deserialize, Serialize};

/// The headset's camera.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraStatus {
    /// The headset's driver has a camera.
    pub present: bool,
    /// The settings let it be used.
    pub allowed: bool,
    /// The user has it on in the headset.
    pub shown: bool,
    /// Pictures come.
    pub streaming: bool,
    /// The format they come in, in the driver's words.
    pub format: Option<String>,
    /// Pictures a second.
    pub rate: f32,
    /// Size of a picture in pixels.
    pub size: Option<[u32; 2]>,
    /// Cameras in a picture.
    pub cameras: u32,
    /// The driver says what each camera sees, so it can be shown all around.
    pub knows_view: bool,
    /// Why the camera can't be used, in words for the user.
    pub problem: Option<String>,
    /// Each camera of a picture, the left one first.
    #[serde(default)]
    pub views: Vec<CameraPart>,
}

/// One camera of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraPart {
    /// Its part of the picture: u0, v0, u1, v1.
    pub part: [f32; 4],
    /// Its lens, if the driver tells.
    pub lens: Option<CameraLens>,
}

/// A camera's lens, as [`Lens`] describes it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraLens {
    /// Focal length, as parts of the camera's own picture.
    pub focal: [f32; 2],
    /// Where the camera looks straight ahead.
    pub center: [f32; 2],
    /// The numbers of a fisheye lens; none when it shows straight lines
    /// straight.
    pub fisheye: Option<[f32; 4]>,
}

impl From<Lens> for CameraLens {
    fn from(lens: Lens) -> Self {
        let fisheye = match lens.bend {
            Bend::Straight => None,
            Bend::Fisheye(numbers) => Some(numbers),
        };
        Self { focal: lens.focal, center: lens.center, fisheye }
    }
}

impl From<CameraLens> for Lens {
    fn from(lens: CameraLens) -> Self {
        Self { focal: lens.focal, center: lens.center, bend: lens.fisheye.map_or(Bend::Straight, Bend::Fisheye) }
    }
}

fn views(info: &CameraInfo) -> Vec<CameraPart> {
    (0..info.layout.cameras()).map(|i| CameraPart { part: info.layout.part(i), lens: info.lens[i].map(CameraLens::from) }).collect()
}

impl CameraStatus {
    /// The state of a feed.
    pub fn of(feed: &CameraFeed) -> Self {
        let state = feed.state();
        let views = feed.info().map(|info| views(&info)).unwrap_or_default();
        let (streaming, format, rate) = match &state {
            CameraState::Streaming { format, rate } => (true, Some(format.clone()), *rate),
            _ => (false, None, 0.0),
        };
        Self {
            present: state != CameraState::Missing,
            allowed: feed.allowed(),
            shown: feed.shown(),
            streaming,
            format,
            rate,
            size: feed.latest().map(|frame| frame.size),
            cameras: views.len() as u32,
            knows_view: !views.is_empty() && views.iter().all(|view| view.lens.is_some()),
            problem: match state {
                CameraState::Failed(why) => Some(why),
                // Why the headset's driver offers none.
                CameraState::Missing => feed.absent_reason(),
                _ => None,
            },
            views,
        }
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::camera::FrameLayout;

    use super::*;

    #[test]
    fn the_lenses_arrive_as_they_are() {
        let lens = Lens { focal: [0.43, 0.44], center: [0.49, 0.51], bend: Bend::Fisheye([0.2, 0.03, -0.2, 0.08]) };
        let feed = CameraFeed::default();
        feed.set_info(Some(CameraInfo { layout: FrameLayout::LeftRight, lens: [Some(lens), None], to_head: [None; 2] }));
        let status = CameraStatus::of(&feed);
        assert_eq!((status.cameras, status.knows_view), (2, false), "one of them isn't known");
        let sent = serde_json::to_string(&status).unwrap();
        let read: CameraStatus = serde_json::from_str(&sent).unwrap();
        assert_eq!(read, status);
        assert_eq!(read.views[0].lens.map(Lens::from), Some(lens));
        assert_eq!((read.views[1].part, read.views[1].lens), ([0.5, 0.0, 1.0, 1.0], None));
        // A runtime from before this says nothing about them.
        let mut old: serde_json::Value = serde_json::from_str(&sent).unwrap();
        old.as_object_mut().unwrap().remove("views");
        assert!(serde_json::from_value::<CameraStatus>(old).unwrap().views.is_empty());
    }
}
