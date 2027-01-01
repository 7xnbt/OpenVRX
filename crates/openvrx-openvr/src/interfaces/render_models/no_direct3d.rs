//! Without Direct3D programs take the pixels of a picture and make a texture
//! themselves.

use std::ffi::c_void;

use super::ModelError;
use crate::abi::Out;
use crate::program::Program;

fn refuse() -> ModelError {
    tracing::warn!("the program wants the picture of a model as a Direct3D 11 texture, and there is no Direct3D on Linux");
    ModelError::INVALID_TEXTURE
}

pub(super) fn load_texture_d3d11(_: &Program, _id: i32, _device: *mut c_void, texture: Out<*mut c_void>) -> ModelError {
    texture.write(std::ptr::null_mut());
    refuse()
}

pub(super) fn load_into_texture_d3d11(_: &Program, _id: i32, _texture: *mut c_void) -> ModelError {
    refuse()
}

/// None was given out.
pub(super) fn free_texture_d3d11(_: &Program, _texture: *mut c_void) {}
