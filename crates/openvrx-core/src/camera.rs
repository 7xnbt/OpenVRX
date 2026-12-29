//! The headset's camera, as SteamVR shows it in its "room view": pictures
//! that the headset's driver delivers, for the compositor to show.
//!
//! The driver host streams from the driver's camera while somebody wants
//! the pictures ([`CameraFeed::wanted`]) and puts each one here; the
//! compositor shows the newest while the user has the camera on
//! ([`CameraFeed::shown`]).  Nothing is made up: without a driver that has
//! a camera there are no pictures, and [`CameraState`] says why.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use glam::Affine3A;

mod lens;
mod path;

pub use lens::{Bend, Lens};
pub use path::HeadPath;

use crate::pose::Pose;

/// How the pictures of several cameras share one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrameLayout {
    /// One camera.
    #[default]
    Mono,
    /// Two cameras side by side, the left one first.
    LeftRight,
    /// Two cameras one above the other, the left one on top.
    TopBottom,
}

impl FrameLayout {
    /// From `Prop_CameraFrameLayout_Int32` (`EVRTrackedCameraFrameLayout`).
    pub fn from_openvr(bits: i32) -> Self {
        const STEREO: i32 = 0x2;
        const VERTICAL: i32 = 0x10;
        match (bits & STEREO != 0, bits & VERTICAL != 0) {
            (false, _) => FrameLayout::Mono,
            (true, true) => FrameLayout::TopBottom,
            (true, false) => FrameLayout::LeftRight,
        }
    }

    /// How many cameras are in a frame.
    pub fn cameras(self) -> usize {
        match self {
            FrameLayout::Mono => 1,
            FrameLayout::LeftRight | FrameLayout::TopBottom => 2,
        }
    }

    /// The part of a frame (u0, v0, u1, v1) that camera `index` fills.
    pub fn part(self, index: usize) -> [f32; 4] {
        let second = index.min(self.cameras() - 1) as f32;
        match self {
            FrameLayout::Mono => [0.0, 0.0, 1.0, 1.0],
            FrameLayout::LeftRight => [second * 0.5, 0.0, second * 0.5 + 0.5, 1.0],
            FrameLayout::TopBottom => [0.0, second * 0.5, 1.0, second * 0.5 + 0.5],
        }
    }
}

/// What is known about the cameras of the headset.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraInfo {
    /// How a frame holds the cameras' pictures.
    pub layout: FrameLayout,
    /// What the lens of each camera does, if the driver says.
    pub lens: [Option<Lens>; 2],
    /// Where each camera is on the headset, if the driver says: from the
    /// camera's space (x right, y up, looking along -z) to the head's.
    pub to_head: [Option<Affine3A>; 2],
}

/// One picture of the camera.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraFrame {
    /// Width and height in pixels.
    pub size: [u32; 2],
    /// Red, green, blue and alpha of each pixel, row after row from the top,
    /// gamma-encoded like a photo.
    pub rgba: Vec<u8>,
    /// Counts the pictures of one stream.
    pub sequence: u32,
    /// When it arrived, on the shared clock, in nanoseconds.
    pub received_ns: u64,
    /// When it was taken (the middle of its exposure and of its rows), as
    /// well as that is known, on the same clock.
    pub taken_ns: u64,
    /// Where the head was when its first and its last row were taken; twice
    /// the same for a camera that takes all of them at once, or doesn't tell.
    /// `None` when the head's poses don't go back that far.
    pub heads: Option<[Pose; 2]>,
    /// How far away what the cameras see usually is, in metres.  `None` when
    /// that isn't known, as with a single camera.
    pub distance: Option<f32>,
}

/// Whether there are pictures, and why not.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum CameraState {
    /// The headset's driver has no camera, or there is no headset.
    #[default]
    Missing,
    /// There is a camera, and nobody wants its pictures.
    Idle,
    /// The stream is being started.
    Starting,
    /// Pictures come.
    Streaming {
        /// The driver's own name of the format, such as "YUYV16".
        format: String,
        /// Pictures a second, measured.
        rate: f32,
    },
    /// The camera can't be used.  In words for the user.
    Failed(String),
}

/// What the stream should be like; from the settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamRequest {
    /// Pictures a second the camera is asked for; 0 leaves the driver's.
    pub frame_rate: u32,
    /// Let the camera choose its exposure.
    pub auto_exposure: bool,
}

impl Default for StreamRequest {
    fn default() -> Self {
        Self { frame_rate: 0, auto_exposure: true }
    }
}

#[derive(Default)]
struct Inner {
    frame: Option<Arc<CameraFrame>>,
    info: Option<CameraInfo>,
    state: CameraState,
    request: StreamRequest,
    /// Why the headset has no camera, when that is known.
    absent: Option<String>,
    /// Milliseconds from taking to lighting up, for each picture shown since
    /// somebody asked.
    lit: Vec<f32>,
}

/// So many pictures are remembered for [`CameraFeed::take_lit`].
const MOST_LIT: usize = 8192;

/// The pictures of the headset's camera and who wants them.
#[derive(Default)]
pub struct CameraFeed {
    /// The settings allow the camera.
    allowed: AtomicBool,
    /// The user has it on.
    shown: AtomicBool,
    /// Others who want the pictures, such as a test in the settings.
    watchers: AtomicU32,
    inner: Mutex<Inner>,
    /// Where the head was while pictures are wanted.  By itself, because the
    /// headset's poses come up to a thousand times a second.
    path: Mutex<path::HeadPath>,
    /// The height of the room's floor in the tracking space.
    floor: Mutex<Option<f32>>,
}

impl std::fmt::Debug for CameraFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraFeed").field("shown", &self.shown()).field("state", &self.state()).finish()
    }
}

impl CameraFeed {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The settings allow the camera, or don't.  Not allowed, it is off.
    pub fn set_allowed(&self, allowed: bool, request: StreamRequest) {
        self.allowed.store(allowed, Ordering::Release);
        if !allowed {
            self.shown.store(false, Ordering::Release);
        }
        self.inner().request = request;
    }

    /// The settings allow it.
    pub fn allowed(&self) -> bool {
        self.allowed.load(Ordering::Acquire)
    }

    /// How the stream should be.
    pub fn request(&self) -> StreamRequest {
        self.inner().request
    }

    /// The user wants to see the camera, or not.  Returns whether it is on
    /// now: never while the settings don't allow it.
    pub fn set_shown(&self, shown: bool) -> bool {
        let shown = shown && self.allowed();
        self.shown.store(shown, Ordering::Release);
        shown
    }

    /// On if off, off if on.  Returns whether it is on now.
    pub fn toggle(&self) -> bool {
        self.set_shown(!self.shown())
    }

    /// The user has the camera on.
    pub fn shown(&self) -> bool {
        self.shown.load(Ordering::Acquire) && self.allowed()
    }

    /// Somebody other than the user's view wants pictures, until the
    /// returned guard is dropped.
    pub fn watch(self: &Arc<Self>) -> Watching {
        self.watchers.fetch_add(1, Ordering::AcqRel);
        Watching(Arc::clone(self))
    }

    /// Pictures should come.
    pub fn wanted(&self) -> bool {
        self.allowed() && (self.shown() || self.watchers.load(Ordering::Acquire) > 0)
    }

    /// The newest picture.
    pub fn latest(&self) -> Option<Arc<CameraFrame>> {
        self.inner().frame.clone()
    }

    /// For whoever has the headset's poses: the head is there at `at_ns` on
    /// the shared clock.  Nothing is kept while nobody wants pictures.
    pub fn head_moved(&self, at_ns: u64, pose: &Pose) {
        if self.wanted() {
            self.path.lock().unwrap_or_else(PoisonError::into_inner).record(at_ns, *pose);
        }
    }

    /// Where the head was at a moment of the last half second.
    pub fn head_at(&self, at_ns: u64) -> Option<Pose> {
        self.path.lock().unwrap_or_else(PoisonError::into_inner).at(at_ns)
    }

    /// Where the head was between two moments of the last half second, to be
    /// asked as often as one likes without holding up who has the poses.
    pub fn head_between(&self, from_ns: u64, to_ns: u64) -> HeadPath {
        self.path.lock().unwrap_or_else(PoisonError::into_inner).between(from_ns, to_ns)
    }

    /// For the compositor, which knows the room: how high its floor is in the
    /// tracking space, or `None` before the room was set up.
    pub fn set_floor(&self, height: Option<f32>) {
        *self.floor.lock().unwrap_or_else(PoisonError::into_inner) = height;
    }

    /// How high the floor is in the tracking space, if that is known.
    pub fn floor(&self) -> Option<f32> {
        *self.floor.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the compositor: this picture lights up for the first time at
    /// `lights_up_ns`.
    pub fn lit(&self, frame: &CameraFrame, lights_up_ns: u64) {
        let mut inner = self.inner();
        if inner.lit.len() < MOST_LIT {
            inner.lit.push(lights_up_ns.saturating_sub(frame.taken_ns) as f32 / 1e6);
        }
    }

    /// For the driver host's log: milliseconds from taking to lighting up of
    /// every picture shown since the last call.
    pub fn take_lit(&self) -> Vec<f32> {
        std::mem::take(&mut self.inner().lit)
    }

    /// What is known about the cameras.
    pub fn info(&self) -> Option<CameraInfo> {
        self.inner().info.clone()
    }

    /// Whether there are pictures.
    pub fn state(&self) -> CameraState {
        self.inner().state.clone()
    }

    /// For the driver host: a new picture.  Returns it as others see it.
    pub fn publish(&self, frame: CameraFrame) -> Arc<CameraFrame> {
        let frame = Arc::new(frame);
        self.inner().frame = Some(Arc::clone(&frame));
        frame
    }

    /// For the driver host: how things are.  Without a stream the last
    /// picture is forgotten, so that an old one is never shown.
    pub fn set_state(&self, state: CameraState) {
        let mut inner = self.inner();
        if !matches!(state, CameraState::Streaming { .. }) {
            inner.frame = None;
        }
        if state == CameraState::Idle {
            // The headset may be put on somewhere else before the next start.
            self.path.lock().unwrap_or_else(PoisonError::into_inner).clear();
        }
        inner.state = state;
    }

    /// For the driver host: the headset's cameras, or `None` without.
    pub fn set_info(&self, info: Option<CameraInfo>) {
        let mut inner = self.inner();
        if info.is_none() {
            inner.frame = None;
            inner.state = CameraState::Missing;
        } else {
            inner.absent = None;
            if inner.state == CameraState::Missing {
                inner.state = CameraState::Idle;
            }
        }
        inner.info = info;
    }

    /// For the driver host: the headset is there, and its driver offers no
    /// camera, for this reason in words for the user; `None` when no headset
    /// is there.
    pub fn set_absent(&self, reason: Option<String>) {
        let mut inner = self.inner();
        inner.frame = None;
        inner.info = None;
        inner.state = CameraState::Missing;
        inner.absent = reason;
    }

    /// Why there is no camera, if a headset is there whose driver offers
    /// none.
    pub fn absent_reason(&self) -> Option<String> {
        let inner = self.inner();
        (inner.state == CameraState::Missing).then(|| inner.absent.clone()).flatten()
    }
}

/// Wants pictures while it lives.  See [`CameraFeed::watch`].
pub struct Watching(Arc<CameraFeed>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.watchers.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_split_the_frame_between_the_cameras() {
        assert_eq!(FrameLayout::from_openvr(0x1), FrameLayout::Mono);
        assert_eq!(FrameLayout::from_openvr(0x2 | 0x20), FrameLayout::LeftRight);
        assert_eq!(FrameLayout::from_openvr(0x2 | 0x10), FrameLayout::TopBottom);
        assert_eq!(FrameLayout::Mono.part(1), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(FrameLayout::LeftRight.part(1), [0.5, 0.0, 1.0, 1.0]);
        assert_eq!(FrameLayout::TopBottom.part(0), [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn the_camera_is_only_on_while_the_settings_allow_it() {
        let feed = Arc::new(CameraFeed::default());
        assert!(!feed.toggle() && !feed.wanted(), "not allowed yet");
        feed.set_allowed(true, StreamRequest::default());
        assert!(feed.toggle() && feed.wanted());
        feed.set_allowed(false, StreamRequest::default());
        assert!(!feed.shown() && !feed.wanted());
        feed.set_allowed(true, StreamRequest::default());
        assert!(!feed.shown(), "it stays off after being forbidden");
        let watching = feed.watch();
        assert!(feed.wanted() && !feed.shown());
        drop(watching);
        assert!(!feed.wanted());
    }

    #[test]
    fn an_old_picture_is_never_shown_after_the_stream_ends() {
        let feed = CameraFeed::default();
        feed.set_info(Some(CameraInfo::default()));
        assert_eq!(feed.state(), CameraState::Idle);
        feed.set_state(CameraState::Streaming { format: "RGB24".into(), rate: 30.0 });
        feed.publish(CameraFrame { size: [1, 1], rgba: vec![0; 4], sequence: 1, received_ns: 0, taken_ns: 0, heads: None, distance: None });
        assert!(feed.latest().is_some());
        feed.set_state(CameraState::Idle);
        assert!(feed.latest().is_none());
    }

    #[test]
    fn the_head_is_followed_only_while_pictures_are_wanted() {
        let feed = CameraFeed::default();
        feed.head_moved(1000, &Pose::identity_valid());
        assert_eq!(feed.head_at(1000), None, "nobody wants them");
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        feed.head_moved(1000, &Pose::identity_valid());
        assert_eq!(feed.head_at(1000), Some(Pose::identity_valid()));
        feed.set_state(CameraState::Idle);
        assert_eq!(feed.head_at(1000), None, "an old path is forgotten");
    }

    #[test]
    fn the_time_from_taking_to_light_is_told_once() {
        let feed = CameraFeed::default();
        let frame = CameraFrame { size: [1, 1], rgba: vec![0; 4], sequence: 1, received_ns: 0, taken_ns: 5_000_000, heads: None, distance: None };
        feed.lit(&frame, 45_000_000);
        assert_eq!((feed.take_lit(), feed.take_lit()), (vec![40.0], vec![]));
    }

    #[test]
    fn why_there_is_no_camera_is_kept_until_there_is_one() {
        let feed = CameraFeed::default();
        assert_eq!(feed.absent_reason(), None);
        feed.set_absent(Some("its driver offers none".into()));
        assert_eq!((feed.state(), feed.absent_reason().as_deref()), (CameraState::Missing, Some("its driver offers none")));
        feed.set_info(Some(CameraInfo::default()));
        assert_eq!((feed.state(), feed.absent_reason()), (CameraState::Idle, None));
        feed.set_info(None);
        assert_eq!(feed.absent_reason(), None, "a camera that is gone again says nothing about the next headset");
    }
}
