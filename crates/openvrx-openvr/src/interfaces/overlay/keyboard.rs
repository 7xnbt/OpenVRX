//! The dashboard's keyboard, used by programs.

use std::ffi::c_char;

use glam::{Quat, Vec3};
use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse, KeyboardRequest};
use openvrx_ipc::shared::Placement;

use super::{own, placing, pointer, OverlayError};
use crate::abi::{In, Out, Text};
use crate::program::Program;
use crate::types::{Matrix34, Rect2};

/// `EKeyboardFlags`.
mod flag {
    pub const MINIMAL: u32 = 1;
    pub const MODAL: u32 = 2;
    pub const ARROW_KEYS: u32 = 4;
    pub const NO_DONE_KEY: u32 = 8;
}

/// `k_EGamepadTextInputModePassword`.
const PASSWORD: i32 = 1;
/// `k_EGamepadTextInputLineModeMultipleLines`.
const SEVERAL_LINES: i32 = 1;
/// From the edge of what the keyboard must not cover to its middle, in
/// metres: half of its height and a bit.
const BELOW_M: f32 = 0.25;
/// How far it is in front of the overlay.
const IN_FRONT_M: f32 = 0.05;

/// What the program wants typed.
struct Wanted<'a> {
    mode: i32,
    lines: i32,
    flags: u32,
    description: &'a Text,
    max_chars: u32,
    text: &'a Text,
    user_value: u64,
}

fn show(program: &Program, overlay: Option<u32>, wanted: &Wanted<'_>) -> OverlayError {
    let has = |flag: u32| wanted.flags & flag != 0;
    let request = KeyboardRequest {
        overlay,
        description: wanted.description.or_empty().to_owned(),
        text: wanted.text.or_empty().to_owned(),
        max_chars: wanted.max_chars,
        password: wanted.mode == PASSWORD,
        multiline: wanted.lines == SEVERAL_LINES,
        direct: has(flag::MINIMAL),
        arrow_keys: has(flag::ARROW_KEYS),
        no_done_key: has(flag::NO_DONE_KEY),
        modal: has(flag::MODAL),
        user_value: wanted.user_value,
        // Where the program has put it, if it has.
        transform: None,
    };
    // Only programs with a session that may draw can ask for it.
    let shown = program.drawing_session().and_then(|_| program.link().tell(AppRequest::ShowKeyboard(request)));
    let Err(error) = shown else { return OverlayError::NONE };
    tracing::warn!("the keyboard can't be shown: {error}");
    match error.code() {
        Some(AppErrorCode::AlreadyExists) => OverlayError::KEYBOARD_ALREADY_IN_USE,
        _ => OverlayError::REQUEST_FAILED,
    }
}

#[allow(clippy::too_many_arguments)] // as many as the method has
pub(super) fn show_keyboard(
    program: &Program,
    mode: i32,
    lines: i32,
    flags: u32,
    description: Text,
    max_chars: u32,
    text: Text,
    user_value: u64,
) -> OverlayError {
    show(program, None, &Wanted { mode, lines, flags, description: &description, max_chars, text: &text, user_value })
}

/// Up to version 023 the keyboard had no flags, and was always modal.
#[allow(clippy::too_many_arguments)]
pub(super) fn show_keyboard_until_23(
    program: &Program,
    mode: i32,
    lines: i32,
    description: Text,
    max_chars: u32,
    text: Text,
    minimal: bool,
    user_value: u64,
) -> OverlayError {
    show_keyboard(program, mode, lines, u32::from(minimal) | flag::MODAL, description, max_chars, text, user_value)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_keyboard_for_overlay(
    program: &Program,
    handle: u64,
    mode: i32,
    lines: i32,
    flags: u32,
    description: Text,
    max_chars: u32,
    text: Text,
    user_value: u64,
) -> OverlayError {
    match own::find(program, handle) {
        Ok(own) => {
            show(program, Some(own.id()), &Wanted { mode, lines, flags, description: &description, max_chars, text: &text, user_value })
        }
        Err(code) => code,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_keyboard_for_overlay_until_23(
    program: &Program,
    handle: u64,
    mode: i32,
    lines: i32,
    description: Text,
    max_chars: u32,
    text: Text,
    minimal: bool,
    user_value: u64,
) -> OverlayError {
    let flags = u32::from(minimal) | flag::MODAL;
    show_keyboard_for_overlay(program, handle, mode, lines, flags, description, max_chars, text, user_value)
}

/// Returns the length of the text, and 0 while there is none.
pub(super) fn get_keyboard_text(program: &Program, buffer: Out<c_char>, room: u32) -> u32 {
    let text = match program.link().app(AppRequest::GetKeyboardText) {
        Ok(AppResponse::Text { text }) => text,
        other => {
            tracing::debug!(?other, "there is no text from the keyboard");
            String::new()
        }
    };
    buffer.write_text_cut(&text, room) - 1
}

pub(super) fn hide_keyboard(program: &Program) {
    if let Err(error) = program.link().tell(AppRequest::HideKeyboard) {
        tracing::debug!("the keyboard can't be hidden: {error}");
    }
}

fn place(program: &Program, origin: i32, at: &Placement) {
    let place = pointer::standing_place(program, origin, at);
    let placed = program.drawing_session().and_then(|_| program.link().tell(AppRequest::PlaceKeyboard { transform: place.rows() }));
    if let Err(error) = placed {
        tracing::warn!("the keyboard can't be put there: {error}");
    }
}

pub(super) fn set_keyboard_transform_absolute(program: &Program, origin: i32, transform: In<Matrix34>) {
    if let Some(at) = transform.read().and_then(|transform| transform.placement()) {
        place(program, origin, &at);
    }
}

/// Below a part of an overlay.
pub(super) fn set_keyboard_position_for_overlay(program: &Program, handle: u64, avoid: Rect2) {
    /// `TrackingUniverseStanding`.
    const STANDING: i32 = 1;
    let Ok((surface, looks, _)) = placing::surface(program, handle, STANDING) else { return };
    let [width, height] = looks.mouse_scale.0;
    let [one, other] = avoid.0.map(|corner| corner.0);
    let uv = [(one[0] + other[0]) / 2.0 / width, one[1].min(other[1]) / height];
    if !uv.iter().all(|side| side.is_finite()) {
        return;
    }
    let scale = program.tracking().scale();
    let offset = Placement::new(Vec3::new(0.0, -BELOW_M, IN_FRONT_M) * scale, Quat::IDENTITY);
    place(program, STANDING, &surface.at(uv).then(&offset));
}
