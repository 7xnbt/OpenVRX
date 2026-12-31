//! The parts of the compositor without a display that need the system: none of
//! them draws, and there are no textures yet.

use crate::api::ApiError;
use crate::gpu::{Gpu, SharedTexture};

/// Why it can't start.
pub type Failure = ApiError;

pub(super) fn no_thread(error: std::io::Error) -> Failure {
    ApiError::new(openvrx_ipc::session::AppErrorCode::Internal, format!("cannot start a thread: {error}"))
}

/// There is no card.
pub(super) fn card(_gpu: &Gpu) -> Option<u64> {
    None
}

/// There are no textures.
pub(super) fn read_pixel(_gpu: &Gpu, texture: &SharedTexture, _slice: u32, _x: u32, _y: u32) -> Option<Vec<u8>> {
    match *texture {}
}
