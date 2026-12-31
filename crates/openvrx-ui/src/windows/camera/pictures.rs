//! The camera's pictures, as they come from the runtime.

use std::sync::Arc;

use egui::{ColorImage, Context, TextureFilter, TextureHandle, TextureOptions};
use openvrx_ipc::shared::{MirrorBlock, MirrorRequest, SharedBlock, MIRROR_MAX_HEIGHT, MIRROR_MAX_WIDTH};

use crate::windows::herald::Herald;

/// Without a new picture for this long, the last one isn't live any more.
const PATIENCE_S: f64 = 1.5;
/// How often to look for a runtime that isn't there.
const RETRY_S: f64 = 1.0;
/// Pictures are often shown much smaller than they are.
const FILTER: TextureOptions = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));

/// The window's end of the shared memory.  While it is asked for pictures the
/// camera is on.
#[derive(Default)]
pub struct Pictures {
    block: Option<Arc<SharedBlock<MirrorBlock>>>,
    herald: Option<Herald>,
    /// Since when nobody can see the window, while that is so.
    paused: Option<f64>,
    looked: Option<f64>,
    seen: u64,
    pixels: Vec<u8>,
    texture: Option<TextureHandle>,
    /// When the newest picture came.
    newest: Option<f64>,
    /// Since when pictures are asked for.
    since: Option<f64>,
}

impl Pictures {
    /// Stop asking.  The camera goes off right away, and nothing of what it
    /// saw is kept.
    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Nobody can see the window for now: ask for no more pictures, so that
    /// the camera goes off after half a second, and keep the last one.
    pub fn pause(&mut self, now: f64) {
        self.paused.get_or_insert(now);
        self.herald = None;
    }

    /// Ask for pictures and take the newest.
    pub fn update(&mut self, ctx: &Context, name: &str, now: f64) {
        if let Some(at) = self.paused.take() {
            // As if no time had passed: the last one stays until the next
            // arrives.
            [&mut self.newest, &mut self.since].into_iter().flatten().for_each(|time| *time += now - at);
        }
        self.since.get_or_insert(now);
        // A runtime that was started again may have another block.
        if self.stale(now) && self.looked.is_none_or(|at| now - at >= RETRY_S) {
            self.looked = Some(now);
            self.seen = 0;
            self.herald = None;
            self.block = SharedBlock::open(name, true)
                .inspect_err(|error| tracing::debug!(%error, "the runtime's memory for the camera can't be opened"))
                .ok()
                .map(Arc::new);
        }
        let Some(block) = &self.block else { return };
        if self.herald.is_none() {
            match Herald::of(block, ctx) {
                Ok(herald) => self.herald = Some(herald),
                Err(error) => tracing::warn!(%error, "the camera's picture will be shown irregularly"),
            }
        }
        let time = openvrx_core::time::shared_now_ns();
        let request = MirrorRequest { view: 0, width: MIRROR_MAX_WIDTH as u32, height: MIRROR_MAX_HEIGHT as u32, ..MirrorRequest::default() };
        block.watch(request, time);
        let Some(info) = block.read(self.seen, time, &mut self.pixels) else { return };
        self.seen = info.number;
        // The block may still hold what was seen when a window was open last.
        if time.saturating_sub(info.at_ns) as f64 > PATIENCE_S * 1e9 {
            return;
        }
        // The pictures are opaque.
        let image = ColorImage::from_rgba_premultiplied([info.width as usize, info.height as usize], &self.pixels);
        match &mut self.texture {
            Some(texture) => texture.set(image, FILTER),
            None => self.texture = Some(ctx.load_texture("headset-camera", image, FILTER)),
        }
        self.newest = Some(now);
    }

    fn stale(&self, now: f64) -> bool {
        self.newest.is_none_or(|at| now - at > PATIENCE_S)
    }

    /// The newest picture, while it is live.
    pub fn newest(&self, now: f64) -> Option<&TextureHandle> {
        self.texture.as_ref().filter(|_| !self.stale(now))
    }

    /// The runtime has memory for them.
    pub fn connected(&self) -> bool {
        self.block.is_some()
    }

    /// For how many seconds no picture came though they are asked for.
    pub fn waited(&self, now: f64) -> f64 {
        self.newest.or(self.since).map_or(0.0, |since| now - since)
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        if let Some(block) = &self.block {
            // As if nobody had ever looked.
            block.watch(MirrorRequest::default(), 0);
        }
    }
}
