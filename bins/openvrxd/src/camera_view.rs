//! The headset's camera for a window on the desktop.
//!
//! Its pictures are put into shared memory, like the picture of the headset
//! for the VR View, but without the compositor: the window works without
//! anything being drawn.  The camera runs for it only while somebody looks.
//! A window that is closed says so, and one whose program is gone is noticed
//! after half a second.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use openvrx_core::camera::{CameraFeed, CameraFrame, Watching};
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::{camera_block_name, MirrorBlock, SharedBlock, MIRROR_MAX_HEIGHT, MIRROR_MAX_WIDTH};

/// How often to look whether somebody wants the camera.
const ASLEEP: Duration = Duration::from_millis(100);
/// How often to look for a new picture.  Cameras make up to 60 a second.
const AWAKE: Duration = Duration::from_millis(5);

/// Passes the camera's pictures on, until it is dropped.
pub struct CameraView {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CameraView {
    /// Start with the runtime's own shared memory.
    pub fn start(feed: Arc<CameraFeed>) -> std::io::Result<Self> {
        let block = SharedBlock::<MirrorBlock>::create_or_take_over(&camera_block_name())?;
        block.publish();
        Self::through(feed, block)
    }

    fn through(feed: Arc<CameraFeed>, block: SharedBlock<MirrorBlock>) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let run = move || {
            let mut passing = Passing::default();
            while !stopped.load(Ordering::Acquire) {
                passing.turn(&feed, &block, shared_now_ns());
                std::thread::park_timeout(if passing.watching.is_some() { AWAKE } else { ASLEEP });
            }
            // A window may keep the memory open after the runtime has ended.
            block.clear(u64::MAX);
        };
        let thread = std::thread::Builder::new().name("camera view".into()).spawn(run)?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for CameraView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else { return };
        thread.thread().unpark();
        if thread.join().is_err() {
            tracing::error!("the thread that passes the camera's pictures on has panicked");
        }
    }
}

/// What the thread remembers.
#[derive(Default)]
struct Passing {
    /// Keeps the camera on while somebody looks.
    watching: Option<Watching>,
    /// The picture that was passed on last.
    last: Option<Arc<CameraFrame>>,
    /// Pictures are still in the shared memory, where any program of the user
    /// can read them.
    left: bool,
}

impl Passing {
    fn turn(&mut self, feed: &Arc<CameraFeed>, block: &MirrorBlock, now_ns: u64) {
        if block.wanted(now_ns).is_none() {
            if self.watching.take().is_some() {
                tracing::info!("the window with the headset's camera is closed");
            }
            self.last = None;
            // Whoever is still copying one is done with the next turn.
            self.left = self.left && !block.clear(now_ns);
            return;
        }
        if self.watching.is_none() {
            tracing::info!("a window shows the headset's camera");
            self.watching = Some(feed.watch());
        }
        let Some(frame) = feed.latest() else { return };
        if self.last.as_ref().is_some_and(|last| Arc::ptr_eq(last, &frame)) {
            return;
        }
        // When every place is being read this one comes with the next turn.
        if pass_on(&frame, block, now_ns) {
            self.last = Some(frame);
            self.left = true;
        }
    }
}

/// Copy a picture into the shared memory, smaller by a whole number when it
/// has no room.  False when it can't be passed on now.
fn pass_on(frame: &CameraFrame, block: &MirrorBlock, now_ns: u64) -> bool {
    let [width, height] = frame.size.map(|side| side as usize);
    if width == 0 || height == 0 || frame.rgba.len() != width * height * 4 {
        // Nothing to show, now or later.
        return true;
    }
    let by = width.div_ceil(MIRROR_MAX_WIDTH).max(height.div_ceil(MIRROR_MAX_HEIGHT));
    let (across, down) = ((width / by).max(1), (height / by).max(1));
    block.publish(across as u32, down as u32, now_ns, |pixels| {
        if by == 1 {
            pixels.copy_from_slice(&frame.rgba);
            return;
        }
        for (at, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = (at % across * by, at / across * by);
            for (channel, value) in pixel.iter_mut().enumerate() {
                let texels = (y..(y + by).min(height)).flat_map(|y| (x..(x + by).min(width)).map(move |x| (y * width + x) * 4));
                let (sum, count) = texels.fold((0u32, 0u32), |(sum, count), at| (sum + u32::from(frame.rgba[at + channel]), count + 1));
                *value = (sum / count.max(1)) as u8;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use openvrx_core::camera::{CameraInfo, CameraState, StreamRequest};
    use openvrx_ipc::shared::MirrorRequest;

    use super::*;

    fn block(name: &str) -> SharedBlock<MirrorBlock> {
        let block = SharedBlock::<MirrorBlock>::create(&format!("Local\\OpenVRX.Test.{name}.{}", std::process::id())).unwrap();
        block.publish();
        block
    }

    fn streaming() -> Arc<CameraFeed> {
        let feed = Arc::new(CameraFeed::default());
        feed.set_allowed(true, StreamRequest::default());
        feed.set_info(Some(CameraInfo::default()));
        feed
    }

    fn frame(size: [u32; 2], shade: u8) -> CameraFrame {
        CameraFrame { size, rgba: vec![shade; (size[0] * size[1] * 4) as usize], sequence: 1, received_ns: 1, taken_ns: 1, heads: None, distance: None }
    }

    #[test]
    fn the_camera_is_on_only_while_somebody_looks() {
        let (feed, block) = (streaming(), block("CameraView"));
        let mut passing = Passing::default();
        let now = 10_000_000_000;
        passing.turn(&feed, &block, now);
        assert!(!feed.wanted(), "nobody looks");

        block.watch(MirrorRequest::default(), now);
        passing.turn(&feed, &block, now);
        assert!(feed.wanted() && !feed.shown(), "on for the window, not in the headset");
        feed.set_state(CameraState::Streaming { format: "RGB24".into(), rate: 30.0 });
        feed.publish(frame([4, 2], 77));
        passing.turn(&feed, &block, now + 1);
        let mut pixels = Vec::new();
        let info = block.read(0, now + 2, &mut pixels).expect("a picture");
        assert_eq!((info.width, info.height, info.at_ns, &pixels), (4, 2, now + 1, &vec![77; 32]));
        passing.turn(&feed, &block, now + 3);
        assert!(block.read(info.number, now + 4, &mut pixels).is_none(), "the same picture isn't passed on twice");

        // The window's program is gone without a word.
        passing.turn(&feed, &block, now + 600_000_000);
        assert!(!feed.wanted());
        // It is back, and closes its window properly.
        block.watch(MirrorRequest::default(), now + 700_000_000);
        passing.turn(&feed, &block, now + 700_000_001);
        assert!(feed.wanted());
        block.watch(MirrorRequest::default(), 0);
        passing.turn(&feed, &block, now + 700_000_002);
        assert!(!feed.wanted(), "at once");
        assert!(block.read(0, now + 700_000_003, &mut pixels).is_none(), "nothing of what the camera saw is kept");
    }

    #[test]
    fn a_camera_that_isnt_allowed_stays_off() {
        let (feed, block) = (streaming(), block("CameraViewForbidden"));
        feed.set_allowed(false, StreamRequest::default());
        block.watch(MirrorRequest::default(), 5);
        Passing::default().turn(&feed, &block, 6);
        assert!(!feed.wanted());
    }

    #[test]
    fn pictures_without_room_are_made_smaller_in_their_shape() {
        let block = block("CameraViewLarge");
        let large = [2 * MIRROR_MAX_WIDTH as u32, MIRROR_MAX_HEIGHT as u32];
        assert!(pass_on(&frame(large, 9), &block, 1));
        let mut pixels = Vec::new();
        let info = block.read(0, 2, &mut pixels).unwrap();
        assert_eq!([info.width, info.height], large.map(|side| side / 2));
        assert!(pixels.iter().all(|value| *value == 9));
    }

    #[test]
    fn it_ends_with_the_runtime() {
        let feed = streaming();
        let name = format!("Local\\OpenVRX.Test.CameraViewThread.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let window = SharedBlock::<MirrorBlock>::open(&name, true).unwrap();
        let view = CameraView::through(Arc::clone(&feed), block).unwrap();
        let start = Instant::now();
        while !feed.wanted() && start.elapsed() < Duration::from_secs(5) {
            window.watch(MirrorRequest::default(), shared_now_ns());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(feed.wanted());
        drop(view);
        assert!(!feed.wanted(), "the camera goes off with it");
    }
}
