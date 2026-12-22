//! Methods of older versions that OpenVR has given up.  Most did nothing
//! useful for years before they were removed, and SteamVR answers them with
//! an error or not at all.

use std::ffi::c_char;
use std::sync::atomic::Ordering;

use super::{own, OverlayError};
use crate::abi::{In, Out, Text};
use crate::handles;
use crate::program::Program;
use crate::types::{Color, Matrix34, Vector2};

fn refused(program: &Program, handle: u64, code: OverlayError) -> OverlayError {
    own::look(program, handle, |_| code)
}

/// One overlay used to be drawn better than the others.  Here all of them
/// are drawn as well as they can be, so it is only remembered which it is.
pub(super) fn set_high_quality_overlay(program: &Program, handle: u64) -> OverlayError {
    match own::find(program, handle) {
        Ok(own) => {
            program.states.overlay.high_quality.store(own.id(), Ordering::Relaxed);
            OverlayError::NONE
        }
        Err(code) => code,
    }
}

pub(super) fn get_high_quality_overlay(program: &Program) -> u64 {
    let id = program.states.overlay.high_quality.load(Ordering::Relaxed);
    program.states.overlay.own(id).map_or(0, |own| handles::overlay(own.id()))
}

pub(super) fn set_overlay_auto_curve_distance_range_in_meters(program: &Program, handle: u64, _min: f32, _max: f32) -> OverlayError {
    refused(program, handle, OverlayError::REQUEST_FAILED)
}

pub(super) fn get_overlay_auto_curve_distance_range_in_meters(
    program: &Program,
    handle: u64,
    _min: Out<f32>,
    _max: Out<f32>,
) -> OverlayError {
    refused(program, handle, OverlayError::REQUEST_FAILED)
}

pub(super) fn get_overlay_render_model(
    program: &Program,
    handle: u64,
    _name: Out<c_char>,
    _room: u32,
    _color: Out<Color>,
    error: Out<OverlayError>,
) -> u32 {
    error.write(refused(program, handle, OverlayError::PERMISSION_DENIED));
    0
}

pub(super) fn set_overlay_render_model(program: &Program, handle: u64, _name: Text, _color: In<Color>) -> OverlayError {
    refused(program, handle, OverlayError::PERMISSION_DENIED)
}

pub(super) fn set_overlay_dual_analog_transform(
    program: &Program,
    handle: u64,
    _which: i32,
    _center: In<Vector2>,
    _radius: f32,
) -> OverlayError {
    refused(program, handle, OverlayError::PERMISSION_DENIED)
}

pub(super) fn get_overlay_dual_analog_transform(
    program: &Program,
    handle: u64,
    _which: i32,
    _center: Out<Vector2>,
    _radius: Out<f32>,
) -> OverlayError {
    refused(program, handle, OverlayError::PERMISSION_DENIED)
}

pub(super) fn get_overlay_transform_overlay_relative(
    program: &Program,
    handle: u64,
    _parent: Out<u64>,
    _transform: Out<Matrix34>,
) -> OverlayError {
    refused(program, handle, OverlayError::WRONG_TRANSFORM_TYPE)
}

pub(super) fn set_overlay_transform_overlay_relative(program: &Program, handle: u64, _parent: u64, _transform: In<Matrix34>) -> OverlayError {
    tracing::warn!("overlays can't be placed on other overlays since version 027 of IVROverlay, and SteamVR doesn't do it either");
    refused(program, handle, OverlayError::REQUEST_FAILED)
}

/// A method of version 029 that is in no header.  It writes a handle of the
/// overlay's texture that other processes of SteamVR can open; textures of
/// OpenVRX have none of that kind.
pub(super) fn unnamed_getter(program: &Program, handle: u64, shared: Out<u64>) -> OverlayError {
    if !shared.is_wanted() {
        return OverlayError::INVALID_PARAMETER;
    }
    // The same error for an overlay without a texture and for a bad handle.
    own::look(program, handle, |looks| looks.picture.map_or(OverlayError::INVALID_HANDLE, |_| OverlayError::REQUEST_FAILED))
}
