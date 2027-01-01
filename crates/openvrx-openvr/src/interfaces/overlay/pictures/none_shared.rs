//! On Linux programs can't share a texture with an overlay yet, neither one of
//! their own nor the overlay's: they hand over every picture.

use std::ffi::c_void;

use super::super::own::{self, Own};
use super::super::OverlayError;
use super::Picture;
use crate::abi::Out;
use crate::program::{lock, Program};
use crate::types::{color_space, Texture, TextureBounds};

/// There is no such texture.
pub(super) enum Live {}

/// Without such textures there is nothing to do.
pub(super) fn keep_fresh(_: &Program) {}

impl Picture {
    /// Always refused.
    pub(super) fn show_shared(&mut self, _: &Program, own: &Own, _texture: &Texture) -> Result<(), OverlayError> {
        tracing::warn!(overlay = own.id(), "there are no textures of DXGI on Linux");
        Err(OverlayError::INVALID_TEXTURE)
    }
}

/// What is known about the overlay's texture.  Whoever wants the texture
/// itself is refused: OpenVR passes it on as a view of Direct3D.
#[allow(clippy::too_many_arguments)] // as many as the method has
pub(in crate::interfaces::overlay) fn get_overlay_texture(
    program: &Program,
    handle: u64,
    view: Out<*mut c_void>,
    _object: *mut c_void,
    width: Out<u32>,
    height: Out<u32>,
    format: Out<u32>,
    api: Out<i32>,
    space: Out<i32>,
    bounds: Out<TextureBounds>,
) -> OverlayError {
    if view.is_wanted() {
        view.write(std::ptr::null_mut());
        tracing::warn!("the program wants the texture of an overlay, which OpenVRX can't hand out on Linux");
        return OverlayError::REQUEST_FAILED;
    }
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let (looks, picture) = (own.looks(), lock(&own.picture));
    let (Some(shown), Some((kind, given_space))) = (looks.picture, picture.given) else { return OverlayError::INVALID_TEXTURE };
    if let Some(painted) = &picture.painted {
        format.write(painted.swapchain.request().format);
    }
    width.write(shown.size[0]);
    height.write(shown.size[1]);
    api.write(kind);
    space.write(if given_space == color_space::AUTO { looks.color_space } else { given_space });
    bounds.write(looks.bounds);
    OverlayError::NONE
}

/// None was handed out.
pub(in crate::interfaces::overlay) fn release_native_overlay_handle(program: &Program, handle: u64, _view: *mut c_void) -> OverlayError {
    own::find(program, handle).err().unwrap_or(OverlayError::INVALID_PARAMETER)
}
