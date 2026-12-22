//! What can be set about an overlay besides its place and its picture.

use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::sync::Mutex;

use super::looks::{flag as flags, order, Looks};
use super::{own, OverlayError};
use crate::abi::{In, Name, Out, Text};
use crate::names;
use crate::program::{lock, Program};
use crate::types::TextureBounds;

/// Different numbers that get a name of their own.
const MOST_UNKNOWN: usize = 64;

/// Numbers without a name are part of the text, as with SteamVR.
pub(super) fn get_overlay_error_name_from_enum(_: &Program, error: i32) -> Name {
    static UNKNOWN: Mutex<Option<HashMap<i32, &'static CStr>>> = Mutex::new(None);
    if let Some(name) = names::find("EVROverlayError", error) {
        return Name(name);
    }
    let mut unknown = lock(&UNKNOWN);
    let unknown = unknown.get_or_insert_default();
    if let Some(name) = unknown.get(&error) {
        return Name(name);
    }
    if unknown.len() >= MOST_UNKNOWN {
        return Name(c"Unknown EVROverlayError");
    }
    // Programs keep the addresses, so the names stay for good.
    let name: &CStr = Box::leak(CString::new(format!("Unknown EVROverlayError ({error})")).unwrap_or_default().into_boxed_c_str());
    unknown.insert(error, name);
    Name(name)
}

/// Text of an overlay for a buffer of `room` bytes.
fn text(program: &Program, handle: u64, value: Out<c_char>, room: u32, error: Out<OverlayError>, ask: fn(&Looks) -> &str) -> u32 {
    let mut needed = 0;
    error.write(own::look(program, handle, |looks| {
        needed = value.write_text(ask(looks), room);
        OverlayError::NONE
    }));
    needed
}

pub(super) fn get_overlay_key(program: &Program, handle: u64, value: Out<c_char>, room: u32, error: Out<OverlayError>) -> u32 {
    text(program, handle, value, room, error, |looks| &looks.key)
}

pub(super) fn get_overlay_name(program: &Program, handle: u64, value: Out<c_char>, room: u32, error: Out<OverlayError>) -> u32 {
    text(program, handle, value, room, error, |looks| &looks.name)
}

pub(super) fn set_overlay_name(program: &Program, handle: u64, name: Text) -> OverlayError {
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let name = match own::checked(&name, OverlayError::NAME_TOO_LONG) {
        Ok(name) => name,
        Err(code) => return code,
    };
    match own.client().rename(name) {
        Ok(()) => {
            own.with_looks(|looks| name.clone_into(&mut looks.name));
            OverlayError::NONE
        }
        Err(error) => own::code_of(&error),
    }
}

/// Only the program itself may draw on its overlays, so letting another one
/// do it is refused.
pub(super) fn set_overlay_rendering_pid(program: &Program, handle: u64, process: u32) -> OverlayError {
    match own::find(program, handle) {
        Ok(_) if process == std::process::id() => OverlayError::NONE,
        Ok(own) => {
            tracing::warn!(overlay = own.id(), process, "another program can't draw on this one's overlays");
            OverlayError::REQUEST_FAILED
        }
        Err(code) => code,
    }
}

/// 0 for the overlays of other programs: the runtime doesn't tell.
pub(super) fn get_overlay_rendering_pid(program: &Program, handle: u64) -> u32 {
    own::find(program, handle).map_or(0, |_| std::process::id())
}

/// With the number of the flag's bit, as it was before version 021.
pub(super) fn set_overlay_flag_by_number(program: &Program, handle: u64, flag: u32, on: bool) -> OverlayError {
    match 1u32.checked_shl(flag) {
        Some(mask) => set_overlay_flag(program, handle, mask, on),
        None => OverlayError::INVALID_PARAMETER,
    }
}

pub(super) fn get_overlay_flag_by_number(program: &Program, handle: u64, flag: u32, on: Out<bool>) -> OverlayError {
    match 1u32.checked_shl(flag) {
        Some(mask) => get_overlay_flag(program, handle, mask, on),
        None => OverlayError::INVALID_PARAMETER,
    }
}

pub(super) fn set_overlay_flag(program: &Program, handle: u64, flag: u32, on: bool) -> OverlayError {
    if on && flag & flags::PANORAMAS != 0 {
        tracing::warn!("overlays can't be panoramas; the picture is shown as it is");
    }
    own::change(program, handle, |looks| {
        looks.flags = if on { looks.flags | flag } else { looks.flags & !flag };
        OverlayError::NONE
    })
}

pub(super) fn get_overlay_flag(program: &Program, handle: u64, flag: u32, on: Out<bool>) -> OverlayError {
    own::read(program, handle, on, |looks| Ok(looks.has(flag)))
}

pub(super) fn get_overlay_flags(program: &Program, handle: u64, flags: Out<u32>) -> OverlayError {
    own::read(program, handle, flags, |looks| Ok(looks.flags))
}

pub(super) fn set_overlay_color(program: &Program, handle: u64, red: f32, green: f32, blue: f32) -> OverlayError {
    set(program, handle, |looks| looks.color = [red, green, blue])
}

pub(super) fn get_overlay_color(program: &Program, handle: u64, red: Out<f32>, green: Out<f32>, blue: Out<f32>) -> OverlayError {
    own::look(program, handle, |looks| {
        red.write(looks.color[0]);
        green.write(looks.color[1]);
        blue.write(looks.color[2]);
        OverlayError::NONE
    })
}

fn set(program: &Program, handle: u64, change: impl FnOnce(&mut Looks)) -> OverlayError {
    own::change(program, handle, |looks| {
        change(looks);
        OverlayError::NONE
    })
}

pub(super) fn set_overlay_alpha(program: &Program, handle: u64, alpha: f32) -> OverlayError {
    set(program, handle, |looks| looks.alpha = alpha)
}

pub(super) fn get_overlay_alpha(program: &Program, handle: u64, alpha: Out<f32>) -> OverlayError {
    own::read(program, handle, alpha, |looks| Ok(looks.alpha))
}

pub(super) fn set_overlay_texel_aspect(program: &Program, handle: u64, aspect: f32) -> OverlayError {
    own::change(program, handle, |looks| {
        if !(aspect > 0.0 && aspect.is_finite()) {
            return OverlayError::INVALID_PARAMETER;
        }
        looks.texel_aspect = aspect;
        OverlayError::NONE
    })
}

pub(super) fn get_overlay_texel_aspect(program: &Program, handle: u64, aspect: Out<f32>) -> OverlayError {
    own::read(program, handle, aspect, |looks| Ok(looks.texel_aspect))
}

/// The runtime tells numbers above [`order::HIGHEST`] apart no more.
pub(super) fn set_overlay_sort_order(program: &Program, handle: u64, order: u32) -> OverlayError {
    if order > order::HIGHEST {
        tracing::debug!(order, "a very high sort order counts as the highest there is");
    }
    set(program, handle, |looks| looks.sort_order = order)
}

pub(super) fn get_overlay_sort_order(program: &Program, handle: u64, order: Out<u32>) -> OverlayError {
    own::read(program, handle, order, |looks| Ok(looks.sort_order))
}

pub(super) fn set_overlay_width_in_meters(program: &Program, handle: u64, width: f32) -> OverlayError {
    set(program, handle, |looks| looks.width_m = width)
}

pub(super) fn get_overlay_width_in_meters(program: &Program, handle: u64, width: Out<f32>) -> OverlayError {
    own::read(program, handle, width, |looks| Ok(looks.width_m))
}

pub(super) fn set_overlay_curvature(program: &Program, handle: u64, curvature: f32) -> OverlayError {
    set(program, handle, |looks| looks.curvature = curvature)
}

pub(super) fn get_overlay_curvature(program: &Program, handle: u64, curvature: Out<f32>) -> OverlayError {
    own::read(program, handle, curvature, |looks| Ok(looks.curvature))
}

pub(super) fn set_overlay_pre_curve_pitch(program: &Program, handle: u64, radians: f32) -> OverlayError {
    set(program, handle, |looks| looks.pre_curve_pitch = radians)
}

pub(super) fn get_overlay_pre_curve_pitch(program: &Program, handle: u64, radians: Out<f32>) -> OverlayError {
    own::read(program, handle, radians, |looks| Ok(looks.pre_curve_pitch))
}

pub(super) fn set_overlay_texture_color_space(program: &Program, handle: u64, color_space: i32) -> OverlayError {
    own::change(program, handle, |looks| {
        if !(0..=2).contains(&color_space) {
            return OverlayError::INVALID_PARAMETER;
        }
        looks.color_space = color_space;
        OverlayError::NONE
    })
}

pub(super) fn get_overlay_texture_color_space(program: &Program, handle: u64, color_space: Out<i32>) -> OverlayError {
    own::read(program, handle, color_space, |looks| Ok(looks.color_space))
}

pub(super) fn set_overlay_texture_bounds(program: &Program, handle: u64, bounds: In<TextureBounds>) -> OverlayError {
    let Some(bounds) = bounds.read() else { return OverlayError::INVALID_PARAMETER };
    set(program, handle, |looks| looks.bounds = bounds)
}

pub(super) fn get_overlay_texture_bounds(program: &Program, handle: u64, bounds: Out<TextureBounds>) -> OverlayError {
    own::read(program, handle, bounds, |looks| Ok(looks.bounds))
}

/// Pages of the dashboard are shown by the user.
fn show(program: &Program, handle: u64, shown: bool) -> OverlayError {
    own::change(program, handle, |looks| {
        if looks.in_dashboard() {
            return OverlayError::WRONG_VISIBILITY_TYPE;
        }
        looks.shown = shown;
        OverlayError::NONE
    })
}

pub(super) fn show_overlay(program: &Program, handle: u64) -> OverlayError {
    show(program, handle, true)
}

pub(super) fn hide_overlay(program: &Program, handle: u64) -> OverlayError {
    show(program, handle, false)
}

pub(super) fn is_overlay_visible(program: &Program, handle: u64) -> bool {
    match own::looks_of(program, handle) {
        Ok(looks) if looks.in_dashboard() => own::drawn(program, handle).is_ok_and(|(state, _)| state.visible),
        Ok(looks) => looks.shown,
        Err(_) => false,
    }
}
