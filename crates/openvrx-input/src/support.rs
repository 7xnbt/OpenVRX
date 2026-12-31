//! What a binding file asks for that OpenVRX doesn't do.  [`Binding::parse`]
//! leaves such things out without a word; whoever takes over a file from
//! somewhere else can tell the user.

use serde_json::Value;

use crate::binding::{Mode, Parameters};
use crate::modes::Evaluator;
use crate::parts::Sample;
use crate::{json, FileError};

#[cfg(doc)]
use crate::Binding;

/// The parameters that [`Evaluator`] looks at.
const PARAMETERS: [&str; 28] = [
    "click_activate_threshold",
    "click_deactivate_threshold",
    "deadzone_pct",
    "discrete_scroll_trackpad_accumthreshold_onmove",
    "force_hold_threshold",
    "force_input",
    "force_release_threshold",
    "invert",
    "long_press_delay",
    "long_press_expiry",
    "maxzone_pct",
    "off/x",
    "off/y",
    "on/x",
    "on/y",
    "overlap_pct",
    "scroll_mode",
    "smooth_scroll_joystick_min_input_magnitude",
    "smooth_scroll_multiplier",
    "sticky",
    "sticky_activate_threshold",
    "sticky_click",
    "sticky_deactivate_threshold",
    "sub_mode",
    "touch_activate_threshold",
    "touch_deactivate_threshold",
    "value_hold_threshold",
    "value_release_threshold",
];
/// How strongly the controller vibrates when a button is pressed.  OpenVRX
/// never does that by itself, which is what 0 asks for.
const VIBRATION: &str = "haptic_amplitude";

/// Everything in a file that has no effect, each thing once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unsupported {
    /// Modes that OpenVRX doesn't know: what is bound there does nothing.
    pub modes: Vec<String>,
    /// Inputs that a mode doesn't have here: the mode and the input.
    pub inputs: Vec<(String, String)>,
    /// Parameters without effect: the rest works all the same.
    pub parameters: Vec<String>,
}

/// Look for them in the text of a binding file.
pub fn unsupported(content: &str) -> Result<Unsupported, FileError> {
    let root = json::parse(content)?;
    let sets = root.get("bindings").and_then(Value::as_object).ok_or(FileError::Missing("bindings"))?;
    let mut found = Unsupported::default();
    let sources = sets.values().filter_map(|set| set.get("sources")?.as_array()).flatten();
    for source in sources {
        let Some(name) = source.get("mode").and_then(Value::as_str).map(|name| name.trim().to_lowercase()) else { continue };
        let Some((mode, _)) = Mode::parse(&name) else {
            add(&mut found.modes, name);
            continue;
        };
        for (input, target) in source.get("inputs").and_then(Value::as_object).into_iter().flatten() {
            let input = input.to_lowercase();
            if target.get("output").is_some() && !has_input(mode, &input) {
                add(&mut found.inputs, (name.clone(), input));
            }
        }
        for (parameter, value) in source.get("parameters").and_then(Value::as_object).into_iter().flatten() {
            let parameter = parameter.to_lowercase();
            let number = value.as_f64().or_else(|| value.as_str()?.trim().parse().ok());
            let is_known = PARAMETERS.contains(&parameter.as_str());
            if !is_known && !(parameter == VIBRATION && number == Some(0.0)) {
                add(&mut found.parameters, parameter);
            }
        }
    }
    Ok(found)
}

fn add<T: PartialEq>(list: &mut Vec<T>, thing: T) {
    if !list.contains(&thing) {
        list.push(thing);
    }
}

/// Whether a mode gives anything for an input, on a part that measures all
/// there is.
fn has_input(mode: Mode, input: &str) -> bool {
    let everything = Sample { value: Some(0.0), force: Some(0.0), click: Some(false), touch: Some(false), position: Some([0.0; 2]), changed_ns: 0 };
    // What is bound to nothing does nothing, as it should.
    mode == Mode::None || Evaluator::new(mode, &Parameters::default(), "").output(input, &everything).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_no_effect_is_named_once() {
        let file = r#"{"bindings": {"/actions/main": {"sources": [
            {"path": "/user/hand/left/input/a", "mode": "button", "inputs": {"click": {"output": "/actions/main/in/a"}, "wave": {"output": "/actions/main/in/b"}, "shake": {}},
             "parameters": {"haptic_amplitude": "0", "click_activate_threshold": "0.6", "Sparkle": 1}},
            {"path": "/user/hand/left/input/b", "mode": "Dance", "inputs": {"click": {"output": "/actions/main/in/a"}}},
            {"path": "/user/hand/right/input/b", "mode": "dance", "inputs": {}},
            {"path": "/user/hand/right/input/a", "mode": "button", "inputs": {"wave": {"output": "/actions/main/in/a"}}, "parameters": {"haptic_amplitude": 0.5, "sparkle": 2}},
            {"path": "/user/hand/right/input/joystick", "mode": "none", "inputs": {"click": {"output": "/actions/main/in/a"}}},
            {"path": "/user/hand/right/input/x", "mode": "complex_button", "inputs": {"single": {"output": "/actions/main/in/a"}, "held": {"output": "/actions/main/in/a"}}},
            {}
        ]}, "/actions/other": {}}}"#;
        let found = unsupported(file).unwrap();
        assert_eq!(found.modes, ["dance"]);
        assert_eq!(found.inputs, [("button".to_owned(), "wave".to_owned())]);
        assert_eq!(found.parameters, ["sparkle", "haptic_amplitude"]);
        assert_eq!(unsupported("{}"), Err(FileError::Missing("bindings")));
    }

    /// The list above has to follow what is done with parameters.
    #[test]
    fn every_parameter_that_counts_is_on_the_list() {
        let code = include_str!("modes.rs");
        let code = &code[..code.find("#[cfg(test)]").unwrap()];
        for name in PARAMETERS {
            assert!(code.contains(&format!("\"{name}\"")), "nothing looks at {name}");
        }
        // Names of parameters have a line or a slash in them, or stand
        // right behind the way they are asked for.
        for quoted in code.split('"').skip(1).step_by(2) {
            let asked = ["word", "number", "flag"].iter().any(|how| code.contains(&format!("parameters.{how}(\"{quoted}\")")));
            let is_name = (quoted.contains('_') || quoted.contains('/')) && !quoted.starts_with("position_");
            assert!(!(asked || is_name) || PARAMETERS.contains(&quoted), "{quoted} is missing");
        }
    }
}
