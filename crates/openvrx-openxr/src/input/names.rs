//! Names of inputs for people, such as "Left hand Index controller Trigger".
//!
//! They describe the controller that is really there: a program that asks
//! about the `x` button of a Touch controller learns that it is the `A`
//! button of the Index controller the user holds.

use super::actions::is_user;
use super::paths::{Paths, LEFT, RIGHT};
use super::sources::{Source, Zone};
use super::sync::Attached;
use crate::error::{Failure, Outcome};
use crate::sys::*;

/// Which parts of a name a program wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    user: bool,
    controller: bool,
    input: bool,
}

impl Parts {
    /// From the program's flags.
    pub fn new(flags: XrInputSourceLocalizedNameFlags) -> Outcome<Self> {
        let has = |flag| flags & flag != 0;
        let parts = Self {
            user: has(XR_INPUT_SOURCE_LOCALIZED_NAME_USER_PATH_BIT),
            controller: has(XR_INPUT_SOURCE_LOCALIZED_NAME_INTERACTION_PROFILE_BIT),
            input: has(XR_INPUT_SOURCE_LOCALIZED_NAME_COMPONENT_BIT),
        };
        if !parts.user && !parts.controller && !parts.input {
            return Err(Failure::invalid(format!("whichComponents is {flags:#x}, which is nothing to tell")));
        }
        Ok(parts)
    }
}

/// `left_foot` becomes `Left foot`.
fn plain(name: &str) -> String {
    let name = name.replace('_', " ");
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// What to call somebody (or something) with a controller.
fn user_name(user: &str) -> String {
    match user {
        LEFT => "Left hand".into(),
        RIGHT => "Right hand".into(),
        "/user/head" => "Headset".into(),
        _ if user.starts_with("/devices/") => "Tracker".into(),
        _ => plain(user.rsplit('/').next().unwrap_or(user)),
    }
}

/// What to call an input of a profile, or the same thing on a real
/// controller.
fn input_name(identifier: &str) -> String {
    match identifier {
        "trigger" | "trigger_sensor" => "Trigger".into(),
        "squeeze" | "grip_sensor" => "Grip".into(),
        "thumbstick" | "joystick" => "Thumbstick".into(),
        "trackpad" | "touchpad" => "Trackpad".into(),
        "menu" | "application_menu" | "options" | "create" => "Menu button".into(),
        "shoulder" | "bumper" => "Shoulder button".into(),
        "thumbrest" => "Thumb rest".into(),
        "grip" => "Grip pose".into(),
        "aim" => "Aim pose".into(),
        "grip_surface" | "palm_ext" => "Palm pose".into(),
        "haptic" => "Vibration".into(),
        "a" | "b" | "x" | "y" | "cross" | "circle" | "square" | "triangle" | "system" | "select" | "home" | "view" | "back" => {
            format!("{} button", plain(identifier))
        }
        other => plain(other),
    }
}

/// The name of `path`, which is `text`.
pub fn source(attached: &Attached, path: XrPath, text: &str, which: Parts, paths: &Paths) -> Outcome<String> {
    let end = ["/input/", "/output/"].iter().find_map(|part| text.find(part));
    let (user, identifier) = match end {
        Some(end) => (&text[..end], text[end + 1..].split('/').nth(1)),
        None => (text, None),
    };
    if !is_user(user) {
        return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, format!("{text} is not an input")));
    }
    let binding = attached.binding(path);
    let holder = binding.map(|(_, holder)| holder).or_else(|| attached.holder_of(paths.find(user)?));
    let mut name = Vec::new();
    if which.user {
        name.push(user_name(user));
    }
    if which.controller {
        name.push(holder.map_or_else(|| "Controller".to_owned(), |holder| holder.name()));
    }
    if let Some(identifier) = identifier.filter(|_| which.input) {
        // What is really used, if it has a name.
        let real = binding.and_then(|(binding, holder)| {
            let component = &holder.detail.components.get(binding.source.component()?)?.path;
            let identifier = component.strip_prefix("/input/")?.split('/').next()?;
            let name = input_name(if identifier == "grip" { "squeeze" } else { identifier });
            Some(match binding.source {
                Source::Zone { zone: Zone::Lower, .. } => format!("{name} (lower edge)"),
                Source::Zone { zone: Zone::Upper, .. } => format!("{name} (upper edge)"),
                _ => name,
            })
        });
        name.push(real.unwrap_or_else(|| input_name(identifier)));
    }
    Ok(name.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_have_names_for_people() {
        assert_eq!(user_name(LEFT), "Left hand");
        assert_eq!(user_name("/user/vive_tracker_htcx/role/left_foot"), "Left foot");
        assert_eq!(user_name("/devices/htc/vive_trackerlhr-1"), "Tracker");
        assert_eq!(input_name("a"), "A button");
        assert_eq!(input_name("squeeze"), "Grip");
        assert_eq!(input_name("dpad_up"), "Dpad up");
    }

    #[test]
    fn a_name_needs_at_least_one_part() {
        assert_eq!(Parts::new(0).unwrap_err().code, XrResult::ERROR_VALIDATION_FAILURE);
        let parts = Parts::new(XR_INPUT_SOURCE_LOCALIZED_NAME_USER_PATH_BIT | XR_INPUT_SOURCE_LOCALIZED_NAME_COMPONENT_BIT);
        assert_eq!(parts, Ok(Parts { user: true, controller: false, input: true }));
    }

    #[test]
    fn what_isnt_an_input_has_no_name() {
        let (attached, paths) = (Attached::new(Vec::new(), Vec::new(), Default::default()), Paths::default());
        let all = Parts { user: true, controller: true, input: true };
        let name = |path: &str| source(&attached, paths.number(path).unwrap(), path, all, &paths);
        assert_eq!(name("/user/hand/left/input/trigger/click").unwrap(), "Left hand Controller Trigger");
        assert_eq!(name("/user/hand/right").unwrap(), "Right hand Controller");
        assert_eq!(name("/interaction_profiles/khr/simple_controller").unwrap_err().code, XrResult::ERROR_PATH_UNSUPPORTED);
    }
}
