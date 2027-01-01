//! On Linux OpenVRX has no mirror textures for programs yet: Direct3D isn't
//! there, and textures of OpenGL can't be passed on.

use std::ffi::c_void;

use super::CompositorError;
use crate::abi::Out;
use crate::program::Program;

fn refuse(kind: &str) -> CompositorError {
    tracing::warn!("the program wants to see what the eyes see as a texture of {kind}, which OpenVRX doesn't have on Linux");
    CompositorError::REQUEST_FAILED
}

pub(super) fn get_mirror_texture_d3d11(_: &Program, _eye: i32, _object: *mut c_void, out: Out<*mut c_void>) -> CompositorError {
    out.write(std::ptr::null_mut());
    refuse("Direct3D 11")
}

pub(super) fn release_mirror_texture_d3d11(_: &Program, _view: *mut c_void) {}

pub(super) fn get_mirror_texture_gl(_: &Program, _eye: i32, name: Out<u32>, handle: Out<*mut c_void>) -> CompositorError {
    name.write(0);
    handle.write(std::ptr::null_mut());
    refuse("OpenGL")
}

pub(super) fn release_shared_gl_texture(_: &Program, _name: u32, _handle: *mut c_void) -> bool {
    false
}

pub(super) fn lock_gl_shared_texture_for_access(_: &Program, _handle: *mut c_void) {}

pub(super) fn unlock_gl_shared_texture_for_access(_: &Program, _handle: *mut c_void) {}
