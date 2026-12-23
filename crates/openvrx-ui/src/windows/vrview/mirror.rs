//! The picture the compositor sends to the headset, copied for the desktop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use openvrx_ipc::shared::{MirrorBlock, MirrorRequest, SharedBlock, MIRROR_BOTH, MIRROR_LEFT, MIRROR_RIGHT};

use super::EyeMode;

/// Without a new image for this long the last one isn't what the headset
/// shows any more, and one that was asked for is overdue.
pub const PATIENCE_S: f64 = 1.5;
/// How often to look for a compositor that isn't there.
const RETRY_S: f64 = 1.0;
/// Images per second that are asked for: every other one of a headset with
/// 90 Hz.  At 60 the compositor would have to make one at every refresh, or
/// the picture would judder.
const FPS: u32 = 45;
/// How often the thread that waits for a new image looks for it, and how soon
/// after the last one it begins to.
const LOOK: Duration = Duration::from_millis(3);
const REST: Duration = Duration::from_millis(15);
/// egui draws twice when it is asked to draw at once, and once when it is
/// asked to draw soon.
const ONCE: Duration = Duration::from_millis(1);

/// Has the windows drawn again when the compositor has supplied another image,
/// and only then: drawing them takes the card's time, which a game needs.
struct Herald {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Herald {
    fn start(block: Arc<SharedBlock<MirrorBlock>>, new: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let wait = move || {
            let mut seen = 0;
            while !stopped.load(Ordering::Acquire) {
                let newest = block.newest_number();
                let another = newest != seen;
                if another {
                    seen = newest;
                    new();
                }
                std::thread::sleep(if another { REST } else { LOOK });
            }
        };
        let thread = std::thread::Builder::new().name("vr view".into()).spawn(wait)?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for Herald {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.thread.take().is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("the thread that waits for the headset's picture has panicked");
        }
    }
}

/// The viewer's end of the compositor's mirror.
#[derive(Default)]
pub struct Mirror {
    block: Option<Arc<SharedBlock<MirrorBlock>>>,
    herald: Option<Herald>,
    /// Nobody can see the window for now.
    paused: bool,
    looked: Option<f64>,
    seen: u64,
    /// When the newest image was shown.  A block that is opened again may
    /// still have the same one.
    newest_ns: u64,
    pixels: Vec<u8>,
    texture: Option<TextureHandle>,
    /// Which eyes the texture shows, and when it was new.
    shows: Option<(EyeMode, f64)>,
    /// Which eyes images are asked for, and since when.
    since: Option<(EyeMode, f64)>,
}

/// The compositor's number for a view.
fn view_of(mode: EyeMode) -> u32 {
    match mode {
        EyeMode::Left => MIRROR_LEFT,
        EyeMode::Right => MIRROR_RIGHT,
        _ => MIRROR_BOTH,
    }
}

impl Mirror {
    /// Let go of it: nobody looks.
    pub fn close(&mut self) {
        *self = Mirror::default();
    }

    /// Nobody can see it for now: ask for no more images, which the compositor
    /// notices after half a second, and keep the last one.
    pub fn pause(&mut self) {
        self.paused = true;
        self.herald = None;
        self.since = None;
    }

    /// Ask the mirror called `name` for images that fit into `size` pixels
    /// and take the newest.  `None` while there is none.
    pub fn update(&mut self, ctx: &Context, name: &str, mode: EyeMode, size: [u32; 2], now: f64) -> Option<&TextureHandle> {
        if self.since.is_none_or(|(eyes, _)| eyes != mode) {
            self.since = Some((mode, now));
        }
        if std::mem::take(&mut self.paused) {
            // The last one stays until the next arrives.
            if let Some((_, at)) = &mut self.shows {
                *at = now;
            }
        }
        let stale = self.shows.is_none_or(|(_, at)| now - at > PATIENCE_S);
        // A compositor that was started again has another block.
        if stale && self.looked.is_none_or(|at| now - at >= RETRY_S) {
            self.looked = Some(now);
            self.seen = 0;
            self.herald = None;
            self.block = match SharedBlock::open(name, true) {
                Ok(block) => Some(Arc::new(block)),
                Err(e) => {
                    tracing::debug!(error = %e, "the compositor's mirror can't be opened");
                    None
                }
            };
        }
        if let Some(block) = &self.block {
            if self.herald.is_none() {
                let ctx = ctx.clone();
                match Herald::start(Arc::clone(block), move || ctx.request_repaint_after_for(ONCE, egui::ViewportId::ROOT)) {
                    Ok(herald) => self.herald = Some(herald),
                    Err(error) => tracing::warn!(%error, "the headset's picture will be shown irregularly"),
                }
            }
            let time = openvrx_core::time::shared_now_ns();
            block.watch(MirrorRequest { view: view_of(mode), width: size[0], height: size[1], fps: FPS }, time);
            let read = block.read(self.seen, time, &mut self.pixels);
            if let Some(info) = read {
                self.seen = info.number;
            }
            if let Some(info) = read.filter(|info| info.at_ns != self.newest_ns) {
                self.newest_ns = info.at_ns;
                // The alpha channel says nothing here.
                let pixels = self.pixels.chunks_exact(4).map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect();
                let image = ColorImage { size: [info.width as usize, info.height as usize], pixels };
                match &mut self.texture {
                    Some(texture) => texture.set(image, TextureOptions::LINEAR),
                    None => self.texture = Some(ctx.load_texture("headset-mirror", image, TextureOptions::LINEAR)),
                }
                self.shows = Some((mode, now));
            }
        }
        // Images that were made for another choice of eyes can't be told
        // apart, so the first one after a switch may still be of that kind.
        let (shown, at) = self.shows?;
        self.texture.as_ref().filter(|_| shown == mode && now - at <= PATIENCE_S)
    }

    /// For how many seconds images of these eyes have been asked for.
    pub fn waited(&self, now: f64) -> f64 {
        self.since.map_or(0.0, |(_, since)| now - since)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_compositors_picture_arrives_and_goes_stale() {
        let name = format!("Local\\OpenVRX.Test.Mirror.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let ctx = Context::default();
        let mut mirror = Mirror::default();
        assert!(mirror.update(&ctx, &name, EyeMode::Both, [4, 2], 0.0).is_none());
        let time = openvrx_core::time::shared_now_ns();
        assert_eq!(block.wanted(time).map(|r| (r.view, r.width, r.height)), Some((MIRROR_BOTH, 4, 2)));
        assert!(MirrorBlock::publish(&block, 4, 2, time, |pixels| pixels.fill(90)));
        assert_eq!(mirror.update(&ctx, &name, EyeMode::Both, [4, 2], 0.1).map(|t| t.size()), Some([4, 2]));
        assert!(mirror.update(&ctx, &name, EyeMode::Left, [4, 2], 0.2).is_none(), "that was both eyes");
        assert!(mirror.update(&ctx, &name, EyeMode::Both, [4, 2], 5.0).is_none(), "nothing new for seconds");
        assert_eq!(mirror.waited(5.5), 0.5, "these eyes are asked for since 5.0");
    }

    #[test]
    fn the_windows_are_drawn_again_for_a_new_image_and_not_without() {
        let name = format!("Local\\OpenVRX.Test.Herald.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let told = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let teller = Arc::clone(&told);
        let view = Arc::new(SharedBlock::open(&name, true).unwrap());
        let herald = Herald::start(view, move || _ = teller.fetch_add(1, Ordering::AcqRel)).unwrap();
        for number in 1..=3 {
            let time = openvrx_core::time::shared_now_ns();
            assert!(MirrorBlock::publish(&block, 4, 2, time, |pixels| pixels.fill(90)));
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while told.load(Ordering::Acquire) < number {
                assert!(std::time::Instant::now() < deadline, "image {number} isn't told");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        std::thread::sleep(Duration::from_millis(100));
        drop(herald);
        assert_eq!(told.load(Ordering::Acquire), 3, "once for each");
    }

    #[test]
    fn a_window_that_nobody_sees_asks_for_nothing_and_keeps_its_picture() {
        let name = format!("Local\\OpenVRX.Test.Paused.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let (ctx, mut mirror) = (Context::default(), Mirror::default());
        let time = openvrx_core::time::shared_now_ns();
        assert!(mirror.update(&ctx, &name, EyeMode::Both, [4, 2], 0.0).is_none());
        assert!(MirrorBlock::publish(&block, 4, 2, time, |pixels| pixels.fill(90)));
        assert!(mirror.update(&ctx, &name, EyeMode::Both, [4, 2], 0.1).is_some());
        mirror.pause();
        assert!(mirror.herald.is_none());
        let later = openvrx_core::time::shared_now_ns() + 600_000_000;
        assert_eq!(block.wanted(later), None, "the compositor stops copying");
        assert!(mirror.update(&ctx, &name, EyeMode::Both, [4, 2], 60.0).is_some(), "the last one until there is another");
        assert!(mirror.herald.is_some());
    }

    #[test]
    fn without_a_compositor_there_is_no_picture() {
        let name = format!("Local\\OpenVRX.Test.NoMirror.{}", std::process::id());
        let mut mirror = Mirror::default();
        assert!(mirror.update(&Context::default(), &name, EyeMode::Both, [4, 2], 0.0).is_none());
        assert_eq!(mirror.waited(1.0), 1.0);
        mirror.close();
        assert_eq!(mirror.waited(9.0), 0.0);
    }
}
