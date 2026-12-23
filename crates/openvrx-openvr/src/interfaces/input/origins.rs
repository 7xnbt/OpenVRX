//! What an action is bound to, and what that is called.

use std::ffi::c_char;

use openvrx_core::properties::id as prop;

use super::{action_of, answer, devices, with_actions, write_name, InputError};
use crate::abi::{In, Out, Text};
use crate::interfaces::render_models::{self, ComponentState};
use crate::paths;
use crate::program::Program;
use crate::types::input::{fixed, unfixed, ActiveActionSet, InputBinding, InputOrigin};

/// `EVRInputStringBits`.
mod section {
    pub const HAND: i32 = 1;
    pub const CONTROLLER: i32 = 2;
    pub const PART: i32 = 4;
    pub const ALL: i32 = -1;
}

pub fn get_action_origins(program: &Program, set: u64, action: u64, out: Out<u64>, count: u32) -> InputError {
    answer(with_actions(program, |actions| {
        let manifest = actions.engine.manifest();
        paths::name(set).and_then(|name| manifest.set(&name)).ok_or(InputError::INVALID_HANDLE)?;
        let action = action_of(actions, action, |_| true)?;
        if !out.is_wanted() {
            return Err(InputError::INVALID_PARAM);
        }
        let origins = actions.engine.origins(action);
        let handles = origins.iter().map(|origin| paths::handle(actions.engine.origin_path(*origin)));
        // Programs stop at the first 0.
        out.write_all(handles.chain(std::iter::repeat(0)), count as usize);
        if origins.len() > count as usize {
            return Err(InputError::BUFFER_TOO_SMALL);
        }
        Ok(())
    }))
}

/// The device an origin is on, and which part of it the origin is.
fn find(program: &Program, origin: u64) -> Result<(u32, String, String, std::sync::Arc<openvrx_ipc::session::DeviceDetail>), InputError> {
    with_actions(program, |_| Ok(()))?;
    let path = paths::name(origin).ok_or(InputError::INVALID_HANDLE)?;
    let (device, detail) = devices::device_at(program, &path).ok_or(InputError::INVALID_HANDLE)?;
    let place = devices::place_of(program, device, &detail).ok_or(InputError::INVALID_HANDLE)?;
    let part = path.strip_prefix(place.as_str()).unwrap_or_default().to_owned();
    Ok((device, place, part, detail))
}

/// Names a part can have in the model of a controller.
fn model_names(part: &str) -> &'static [&'static str] {
    match part.strip_prefix("/input/").unwrap_or_default() {
        "a" => &["button_a", "a_button", "a"],
        "b" => &["button_b", "b_button", "b"],
        "x" => &["x_button", "button_x", "x"],
        "y" => &["y_button", "button_y", "y"],
        "trigger" => &["trigger"],
        "grip" => &["squeeze", "grip_button", "lgrip"],
        "thumbstick" | "joystick" => &["thumbstick", "thumb_stick", "joystick"],
        "trackpad" => &["trackpad", "touchpad"],
        "system" => &["sys_button", "system_button", "home_button"],
        "application_menu" => &["button", "menu_button", "enter_button"],
        _ => &[],
    }
}

pub fn get_origin_tracked_device_info(program: &Program, origin: u64, out: Out<InputOrigin>, size: u32) -> InputError {
    if !out.is_wanted() || size as usize != size_of::<InputOrigin>() {
        return InputError::INVALID_PARAM;
    }
    answer(find(program, origin).map(|(device, place, part, detail)| {
        let model = detail.properties.string(prop::RENDER_MODEL_NAME).unwrap_or_default();
        let name = model_names(&part).iter().find(|name| render_models::has_part(program, model, name));
        out.write(InputOrigin { place: paths::handle(&place), device, part: fixed(name.copied().unwrap_or_default()) });
    }))
}

/// Words out of the last part of a path: `left_foot` is `Left Foot`.
fn words(name: &str) -> String {
    let capital = |word: &str| {
        let mut letters = word.chars();
        letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
    };
    name.split(['_', '/', ' ']).filter(|word| !word.is_empty()).map(capital).collect::<Vec<_>>().join(" ")
}

fn name_of_place(place: &str) -> String {
    let parts: Vec<&str> = place.trim_start_matches("/user/").split('/').collect();
    match parts[..] {
        [what, side] => words(&format!("{side}_{what}")),
        _ => words(&parts.join("_")),
    }
}

fn name_of_controller(kind: &str) -> String {
    match kind {
        "knuckles" => "Index Controller".to_owned(),
        "vive_controller" => "Vive Controller".to_owned(),
        "oculus_touch" => "Touch Controller".to_owned(),
        "holographic_controller" | "hpmotioncontroller" => "Motion Controller".to_owned(),
        "generic" => "Controller".to_owned(),
        _ => words(kind),
    }
}

fn name_of_part(part: &str) -> String {
    let name = part.trim_start_matches('/');
    let name = name.strip_prefix("input/").unwrap_or(name);
    match name {
        "a" | "b" | "x" | "y" => format!("{} Button", name.to_uppercase()),
        "application_menu" => "Menu Button".to_owned(),
        "system" => "System Button".to_owned(),
        "thumbstick" | "joystick" => "Thumb Stick".to_owned(),
        "trackpad" => "Track Pad".to_owned(),
        _ => words(name),
    }
}

pub fn get_origin_localized_name(program: &Program, origin: u64, out: Out<c_char>, room: u32, sections: i32) -> InputError {
    if !out.is_wanted() {
        return InputError::INVALID_PARAM;
    }
    out.write_text("", room);
    answer(find(program, origin).and_then(|(_, place, part, detail)| {
        let kind = if devices::is_nameless(&detail) { "generic".to_owned() } else { devices::controller_type(&detail) };
        let names = [
            (section::HAND, name_of_place(&place)),
            (section::CONTROLLER, name_of_controller(&kind)),
            (section::PART, name_of_part(&part)),
        ];
        let wanted: Vec<String> = names.into_iter().filter(|(bit, name)| sections & bit != 0 && !name.is_empty()).map(|(_, name)| name).collect();
        write_name(&out, &wanted.join(" "), room)
    }))
}

pub fn get_origin_localized_name_until_4(program: &Program, origin: u64, out: Out<c_char>, room: u32) -> InputError {
    get_origin_localized_name(program, origin, out, room, section::ALL)
}

pub fn get_action_binding_info(program: &Program, action: u64, out: Out<InputBinding>, size: u32, count: u32, returned: Out<u32>) -> InputError {
    returned.write(0);
    let result = with_actions(program, |actions| {
        if !out.is_wanted() || size as usize != size_of::<InputBinding>() {
            return Err(InputError::INVALID_PARAM);
        }
        let action = action_of(actions, action, |_| true)?;
        let infos = actions.engine.binding_info(action);
        let infos = infos.iter().map(|info| InputBinding {
            place: fixed(&info.place),
            part: fixed(&info.part),
            mode: fixed(info.mode),
            slot: fixed(&info.slot),
            source_type: fixed(info.source_type),
        });
        returned.write(out.write_all(infos, count as usize) as u32);
        Ok(())
    });
    // SteamVR has nothing against programs without actions here.
    if result == Err(InputError::NO_DATA) { InputError::NONE } else { answer(result) }
}

pub fn get_binding_variant(program: &Program, place: u64, out: Out<c_char>, room: u32) -> InputError {
    answer(find(program, place).and_then(|(device, ..)| {
        let variant = with_actions(program, |actions| {
            actions.refresh(program);
            Ok(actions.variant(program, device))
        })?;
        write_name(&out, &variant.unwrap_or_default(), room)
    }))
}

/// The part of a controller's model, moved the way the user moves it.
pub fn get_component_state_for_binding(
    program: &Program,
    model: Text,
    component: Text,
    bindings: In<InputBinding>,
    size: u32,
    count: u32,
    out: Out<ComponentState>,
) -> InputError {
    if !out.is_wanted() || size as usize != size_of::<InputBinding>() || model.get().is_none() || component.get().is_none() {
        return InputError::INVALID_PARAM;
    }
    let place = bindings.read_all(count.min(1) as usize).first().map_or(0, |binding| paths::handle(&unfixed(&binding.place)));
    if render_models::write_state_at(program, &model, &component, place, &out) {
        InputError::NONE
    } else {
        InputError::INVALID_RENDER_MODEL
    }
}

/// OpenVRX has no page for bindings that a program could open.  This is the
/// error for a SteamVR that has none either, because Steam isn't there.
fn no_page(what: &str) -> InputError {
    tracing::info!("the program wants to show {what}, but there is no page for that");
    InputError::NO_STEAM
}

pub fn show_action_origins(_: &Program, _set: u64, _action: u64) -> InputError {
    no_page("what an action is bound to")
}

pub fn show_bindings_for_action_set(_: &Program, _sets: In<ActiveActionSet>, _size: u32, _count: u32, _origin: u64) -> InputError {
    no_page("the bindings of its actions")
}

pub fn open_binding_ui(_: &Program, _app: Text, _set: u64, _device: u64, _on_desktop: bool) -> InputError {
    no_page("its bindings")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_for_people() {
        assert_eq!(name_of_place("/user/hand/left"), "Left Hand");
        assert_eq!((name_of_place("/user/head"), name_of_place("/user/foot/right")), ("Head".to_owned(), "Right Foot".to_owned()));
        assert_eq!((name_of_part("/input/a"), name_of_part("/input/trigger")), ("A Button".to_owned(), "Trigger".to_owned()));
        assert_eq!((name_of_part(""), name_of_controller("pico_controller")), (String::new(), "Pico Controller".to_owned()));
    }
}
