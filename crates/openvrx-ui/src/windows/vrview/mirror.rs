//! The picture the compositor sends to the headset, copied for the desktop.

use std::sync::Arc;

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use openvrx_ipc::shared::{MirrorBlock, MirrorRequest, SharedBlock};

use crate::windows::herald::Herald;

/// Without a new image for this long the last one isn't what the headset
/// shows any more.
const PATIENCE_S: f64 = 1.5;
/// How often to look for a compositor that isn't there.
const RETRY_S: f64 = 1.0;

/// The viewer's end of the compositor's mirror.
#[derive(Default)]
pub struct Mirror {
    block: Option<Arc<SharedBlock<MirrorBlock>>>,
    herald: Option<Herald>,
    /// Nobody can see the window for now.
    paused: bool,
    looked: Option<f64>,
    /// The block couldn't be opened, which has been logged.
    refused: bool,
    seen: u64,
    /// When the newest image was shown.  A block that is opened again may
    /// still have the same one.
    newest_ns: u64,
    texture: Option<TextureHandle>,
    /// Which view the texture shows, and when it was new.
    shows: Option<(u32, f64)>,
    /// The next image is to be kept.
    keep: bool,
    kept: Option<ColorImage>,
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
    }

    /// Keep the next image, for [`Self::kept`].
    pub fn keep_next(&mut self) {
        (self.keep, self.kept) = (true, None);
    }

    /// The image that was to be kept, once.
    pub fn kept(&mut self) -> Option<ColorImage> {
        self.kept.take()
    }

    /// Ask the mirror called `name` for images like this and take the newest.
    /// `None` while there is none.
    pub fn update(&mut self, ctx: &Context, name: &str, request: MirrorRequest, now: f64) -> Option<&TextureHandle> {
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
                Err(error) => {
                    if !self.refused {
                        tracing::warn!(%error, "the VR View stays black: the compositor's mirror can't be opened");
                    }
                    None
                }
            };
            self.refused = self.block.is_none();
        }
        if let Some(block) = &self.block {
            if self.herald.is_none() {
                match Herald::of(block, ctx) {
                    Ok(herald) => self.herald = Some(herald),
                    Err(error) => tracing::warn!(%error, "the headset's picture will be shown irregularly"),
                }
            }
            if let Some(herald) = &self.herald {
                herald.set_rate(request.fps);
            }
            let time = openvrx_core::time::shared_now_ns();
            block.watch(request, time);
            let (newest_ns, mut image) = (self.newest_ns, None);
            let read = block.look(self.seen, time, |info, rgba| {
                if info.at_ns != newest_ns {
                    // The alpha channel says nothing here.  Copied right from
                    // the shared memory: a large one is many megabytes.
                    let pixels = rgba.chunks_exact(4).map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect();
                    image = Some(ColorImage { size: [info.width as usize, info.height as usize], pixels });
                }
            });
            if let Some(info) = read {
                (self.seen, self.newest_ns) = (info.number, info.at_ns);
            }
            if let Some(image) = image {
                if std::mem::take(&mut self.keep) {
                    self.kept = Some(image.clone());
                }
                match &mut self.texture {
                    Some(texture) => texture.set(image, TextureOptions::LINEAR),
                    None => self.texture = Some(ctx.load_texture("headset-mirror", image, TextureOptions::LINEAR)),
                }
                self.shows = Some((request.view, now));
            }
        }
        // Images that were made for another choice of eyes can't be told
        // apart, so the first one after a switch may still be of that kind.
        let (shown, at) = self.shows?;
        self.texture.as_ref().filter(|_| shown == request.view && now - at <= PATIENCE_S)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use openvrx_ipc::shared::{MIRROR_BOTH, MIRROR_LEFT};

    use super::*;

    fn ask(view: u32) -> MirrorRequest {
        MirrorRequest { view, width: 4, height: 2, fps: 60, ..MirrorRequest::default() }
    }

    #[test]
    fn the_compositors_picture_arrives_and_goes_stale() {
        let name = format!("Local\\OpenVRX.Test.Mirror.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let ctx = Context::default();
        let mut mirror = Mirror::default();
        assert!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 0.0).is_none());
        let time = openvrx_core::time::shared_now_ns();
        assert_eq!(block.wanted(time).map(|r| (r.view, r.width, r.height)), Some((MIRROR_BOTH, 4, 2)));
        assert!(MirrorBlock::publish(&block, 4, 2, time, |pixels| pixels.fill(90)));
        assert_eq!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 0.1).map(|t| t.size()), Some([4, 2]));
        assert!(mirror.kept().is_none());
        mirror.keep_next();
        assert!(MirrorBlock::publish(&block, 4, 2, time + 1, |pixels| pixels.fill(70)));
        assert!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 0.15).is_some());
        assert_eq!(mirror.kept().map(|image| (image.size, image.pixels[7])), Some(([4, 2], Color32::from_rgb(70, 70, 70))));
        assert!(mirror.kept().is_none(), "once");
        assert!(mirror.update(&ctx, &name, ask(MIRROR_LEFT), 0.2).is_none(), "that was both eyes");
        assert!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 5.0).is_none(), "nothing new for seconds");
    }

    #[test]
    fn a_window_that_nobody_sees_asks_for_nothing_and_keeps_its_picture() {
        let name = format!("Local\\OpenVRX.Test.Paused.{}", std::process::id());
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        let (ctx, mut mirror) = (Context::default(), Mirror::default());
        let time = openvrx_core::time::shared_now_ns();
        assert!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 0.0).is_none());
        assert!(MirrorBlock::publish(&block, 4, 2, time, |pixels| pixels.fill(90)));
        assert!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 0.1).is_some());
        mirror.pause();
        assert!(mirror.herald.is_none());
        let later = openvrx_core::time::shared_now_ns() + 600_000_000;
        assert_eq!(block.wanted(later), None, "the compositor stops copying");
        assert!(mirror.update(&ctx, &name, ask(MIRROR_BOTH), 60.0).is_some(), "the last one until there is another");
        assert!(mirror.herald.is_some());
    }

    #[test]
    fn without_a_compositor_there_is_no_picture() {
        let name = format!("Local\\OpenVRX.Test.NoMirror.{}", std::process::id());
        let mut mirror = Mirror::default();
        assert!(mirror.update(&Context::default(), &name, ask(MIRROR_BOTH), 0.0).is_none());
        assert!(mirror.block.is_none() && mirror.herald.is_none());
    }

    /// Counts the warnings in the log of this thread.
    struct Warnings(Arc<AtomicU32>);

    impl tracing::Subscriber for Warnings {
        fn enabled(&self, about: &tracing::Metadata<'_>) -> bool {
            *about.level() == tracing::Level::WARN
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn a_mirror_that_cant_be_opened_is_logged_once() {
        let [missing, there] = ["Missing", "There"].map(|test| format!("Local\\OpenVRX.Test.{test}.{}", std::process::id()));
        let block = SharedBlock::<MirrorBlock>::create(&there).unwrap();
        block.publish();
        let warnings = Arc::new(AtomicU32::new(0));
        // With a single listener `tracing` asks only the thread that logs a
        // line first whether anybody wants it, which may be another test's.
        let _second_listener = tracing::Dispatch::new(Warnings(Arc::default()));
        let (ctx, mut mirror) = (Context::default(), Mirror::default());
        tracing::subscriber::with_default(Warnings(Arc::clone(&warnings)), || {
            for (name, seconds, logged) in [(&missing, 0..20, 1), (&there, 20..22, 1), (&missing, 22..40, 2)] {
                seconds.for_each(|now| _ = mirror.update(&ctx, name, ask(MIRROR_BOTH), f64::from(now)));
                assert_eq!((mirror.block.is_some(), warnings.load(Ordering::Relaxed)), (*name == there, logged));
            }
        });
    }
}
