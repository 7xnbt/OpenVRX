//! On Linux programs can't look at what is on overlays yet.

use std::ffi::c_void;

use super::super::{own, OverlayError};
use crate::abi::{In, Out};
use crate::program::Program;
use crate::types::overlay::{NativeDevice, OverlayView};

/// Always refused.
pub fn acquire_overlay_view(program: &Program, handle: u64, _device: In<NativeDevice>, view: Out<OverlayView>, size: u32) -> OverlayError {
    if !view.is_wanted() || size as usize != size_of::<OverlayView>() {
        return OverlayError::INVALID_PARAMETER;
    }
    if let Err(code) = own::find(program, handle) {
        return code;
    }
    tracing::warn!("views of overlays are only made for Direct3D 11, which Linux doesn't have");
    OverlayError::REQUEST_FAILED
}

/// None was handed out.
pub(super) fn let_go(_: &Program, _texture: *mut c_void) -> bool {
    false
}
