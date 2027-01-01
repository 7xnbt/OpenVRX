//! The parts of the compositor without a display that need Vulkan.

use openvrx_vulkan::formats::bytes;
use openvrx_vulkan::{Error, Place};

use crate::gpu::{Gpu, SharedTexture};

/// Why it can't start.
pub type Failure = Error;

pub(super) fn no_thread(error: std::io::Error) -> Failure {
    Error::refused(format!("cannot start a thread: {error}"))
}

/// Number of its card.
pub(super) fn card(gpu: &Gpu) -> Option<u64> {
    Some(gpu.luid)
}

/// Copy one pixel to the CPU.  Needs the context, so the caller holds the
/// state's lock, as the thread does while it works.
pub(super) fn read_pixel(gpu: &Gpu, texture: &SharedTexture, slice: u32, x: u32, y: u32) -> Option<Vec<u8>> {
    bytes(texture.image.request().format)?;
    gpu.context.read(&texture.image, Place { layer: slice, mip: 0, at: [x, y] }, [1, 1]).inspect_err(|e| tracing::warn!("no pixel: {e}")).ok()
}
