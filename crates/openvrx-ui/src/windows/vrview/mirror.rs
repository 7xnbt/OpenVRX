//! The picture the compositor sends to the headset, copied for the desktop.

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use openvrx_ipc::shared::{MirrorBlock, MirrorRequest, SharedBlock, MIRROR_BOTH, MIRROR_LEFT, MIRROR_RIGHT};

use super::EyeMode;

/// Without a new image for this long the last one isn't what the headset
/// shows any more.
const STALE_S: f64 = 1.5;
/// How often to look for a compositor that isn't there.
const RETRY_S: f64 = 1.0;
/// Images per second that are asked for.
const FPS: u32 = 60;

/// The viewer's end of the compositor's mirror.
#[derive(Default)]
pub struct Mirror {
    block: Option<SharedBlock<MirrorBlock>>,
    looked: Option<f64>,
    seen: u64,
    /// When the newest image was shown.  A block that is opened again may
    /// still have the same one.
    newest_ns: u64,
    pixels: Vec<u8>,
    texture: Option<TextureHandle>,
    /// Which eyes the texture shows, and when it was new.
    shows: Option<(EyeMode, f64)>,
    /// Since when images are asked for.
    since: Option<f64>,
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

    /// Ask the mirror called `name` for images that fit into `size` pixels
    /// and take the newest.  `None` while there is none.
    pub fn update(&mut self, ctx: &Context, name: &str, mode: EyeMode, size: [u32; 2], now: f64) -> Option<&TextureHandle> {
        self.since.get_or_insert(now);
        let stale = self.shows.is_none_or(|(_, at)| now - at > STALE_S);
        // A compositor that was started again has another block.
        if stale && self.looked.is_none_or(|at| now - at >= RETRY_S) {
            self.looked = Some(now);
            self.seen = 0;
            self.block = match SharedBlock::open(name, true) {
                Ok(block) => Some(block),
                Err(e) => {
                    tracing::debug!(error = %e, "the compositor's mirror can't be opened");
                    None
                }
            };
        }
        if let Some(block) = &self.block {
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
        self.texture.as_ref().filter(|_| shown == mode && now - at <= STALE_S)
    }

    /// Images were asked for long enough to expect one.
    pub fn overdue(&self, now: f64) -> bool {
        self.since.is_some_and(|since| now - since > STALE_S)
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
        assert!(mirror.overdue(5.0));
    }

    #[test]
    fn without_a_compositor_there_is_no_picture() {
        let name = format!("Local\\OpenVRX.Test.NoMirror.{}", std::process::id());
        let mut mirror = Mirror::default();
        assert!(mirror.update(&Context::default(), &name, EyeMode::Both, [4, 2], 0.0).is_none());
        assert!(!mirror.overdue(1.0));
        mirror.close();
        assert!(!mirror.overdue(9.0));
    }
}
