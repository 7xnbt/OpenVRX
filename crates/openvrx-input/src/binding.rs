//! A binding: what each part of a kind of controller does in a program.

use serde_json::Value;

use crate::{json, FileError};

/// How a part of a controller is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Pressed, touched, pressed twice or for long.
    Button,
    /// Pressed again and again, on and off in turns.
    ToggleButton,
    /// How far it is pulled.
    Trigger,
    /// Where a finger is.
    Trackpad,
    /// Where a stick is.
    Joystick,
    /// Four directions and the middle.
    Dpad,
    /// Moves something up and down.
    Scroll,
    /// Held in the hand.
    Grab,
    /// How firmly it is pressed.
    ForceSensor,
    /// A number while it is pressed.
    ScalarConstant,
    /// Not at all.
    None,
}

impl Mode {
    /// Two modes of old files are the same as another one with a parameter,
    /// which is the second half of the answer.
    pub(crate) fn parse(name: &str) -> Option<(Self, Option<(&'static str, &'static str)>)> {
        let mode = match name {
            "button" | "complex_button" => Self::Button,
            "toggle_button" => Self::ToggleButton,
            "trigger" => Self::Trigger,
            "trackpad" => Self::Trackpad,
            "joystick" => Self::Joystick,
            "dpad" => Self::Dpad,
            "dpad_click" => return Some((Self::Dpad, Some(("sub_mode", "click")))),
            "dpad_touch" => return Some((Self::Dpad, Some(("sub_mode", "touch")))),
            "scroll" | "trackpad_scroll" => Self::Scroll,
            "grab" => Self::Grab,
            "force_sensor" => Self::ForceSensor,
            "scalar_constant" => Self::ScalarConstant,
            "none" => Self::None,
            _ => return None,
        };
        Some((mode, None))
    }

    /// The name of the mode in files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::ToggleButton => "toggle_button",
            Self::Trigger => "trigger",
            Self::Trackpad => "trackpad",
            Self::Joystick => "joystick",
            Self::Dpad => "dpad",
            Self::Scroll => "scroll",
            Self::Grab => "grab",
            Self::ForceSensor => "force_sensor",
            Self::ScalarConstant => "scalar_constant",
            Self::None => "none",
        }
    }
}

/// Numbers and words that change how a mode works.  Files write numbers as
/// numbers or as text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parameters(Vec<(String, String)>);

impl Parameters {
    fn parse(value: Option<&Value>) -> Self {
        let entries = value.and_then(Value::as_object).into_iter().flatten();
        Self(entries.filter_map(|(key, value)| Some((key.to_lowercase(), word(value)?))).collect())
    }

    /// As text, in lower case.
    pub fn word(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }

    /// As a number.
    pub fn number(&self, key: &str) -> Option<f32> {
        self.word(key)?.parse().ok().filter(|number: &f32| number.is_finite())
    }

    /// As yes or no.
    pub fn flag(&self, key: &str) -> bool {
        matches!(self.word(key), Some("true" | "1"))
    }

    /// All of them, in the order of the file.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// For tests and for what OpenVRX makes by itself.
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Self(pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect())
    }
}

/// A plain value as text, in lower case.
fn word(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_lowercase()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(yes) => Some(yes.to_string()),
        _ => None,
    }
}

/// A part of a controller, and what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The part, such as `/user/hand/left/input/trigger`.
    pub path: String,
    /// How it is used.
    pub mode: Mode,
    /// Name of something it can do in this mode, such as `click`, and the
    /// action for it.
    pub inputs: Vec<(String, String)>,
    /// How exactly.
    pub parameters: Parameters,
}

/// A pose, a motor or a skeleton, and the action for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Such as `/user/hand/left/pose/raw`.
    pub path: String,
    /// The action.
    pub output: String,
}

/// Several things that have to be done at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    /// Parts, and what has to be done with each.
    pub inputs: Vec<(String, String)>,
    /// The action.
    pub output: String,
}

/// What belongs to one action set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetBindings {
    /// Its name.
    pub name: String,
    /// Buttons, sticks and so on.
    pub sources: Vec<Source>,
    /// Poses.
    pub poses: Vec<Link>,
    /// Motors.
    pub haptics: Vec<Link>,
    /// Hands.
    pub skeletons: Vec<Link>,
    /// Combinations.
    pub chords: Vec<Chord>,
}

/// A binding.  All names are in lower case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Binding {
    /// The kind of controller it is for.  Some files don't say.
    pub controller_type: String,
    /// What the program calls this variant of the controller; mostly empty.
    pub variant: String,
    /// Its name for people, as it was written; may be empty.
    pub name: String,
    /// What it is like, in the words of whoever made it; may be empty.
    pub description: String,
    /// By action set.
    pub sets: Vec<SetBindings>,
}

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.trim().to_lowercase()).filter(|text| !text.is_empty())
}

/// Text for people, as it is.
fn words(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned()
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn links(set: &Value, key: &str) -> Vec<Link> {
    list(set, key).filter_map(|link| Some(Link { path: text(link, "path")?, output: text(link, "output")? })).collect()
}

fn source(value: &Value) -> Option<Source> {
    let (path, name) = (text(value, "path")?, text(value, "mode")?);
    let Some((mode, implied)) = Mode::parse(&name) else {
        tracing::debug!(path, mode = name, "the binding uses a mode that OpenVRX doesn't know");
        return None;
    };
    let mut parameters = Parameters::parse(value.get("parameters"));
    if let Some((key, word)) = implied {
        parameters.0.retain(|(name, _)| name != key);
        parameters.0.push((key.to_owned(), word.to_owned()));
    }
    let inputs = value.get("inputs").and_then(Value::as_object).into_iter().flatten();
    let inputs = inputs.filter_map(|(name, target)| Some((name.to_lowercase(), text(target, "output")?))).collect();
    Some(Source { path, mode, inputs, parameters })
}

fn chord(value: &Value) -> Option<Chord> {
    let output = text(value, "output")?;
    let mut inputs = Vec::new();
    for input in list(value, "inputs") {
        let word = |i: usize| input.get(i).and_then(Value::as_str).map(str::to_lowercase);
        // Without one of its parts the rest must not do the same.
        inputs.push((word(0)?, word(1)?));
    }
    (!inputs.is_empty()).then_some(Chord { inputs, output })
}

impl Binding {
    /// Read a binding.  What makes no sense is left out.
    pub fn parse(content: &str) -> Result<Self, FileError> {
        let root = json::parse(content)?;
        let sets = root.get("bindings").and_then(Value::as_object).ok_or(FileError::Missing("bindings"))?;
        let sets = sets.iter().map(|(name, set)| SetBindings {
            name: name.trim().to_lowercase(),
            sources: list(set, "sources").filter_map(source).collect(),
            poses: links(set, "poses"),
            haptics: links(set, "haptics"),
            skeletons: links(set, "skeleton"),
            chords: list(set, "chords").filter_map(chord).collect(),
        });
        Ok(Self {
            controller_type: text(&root, "controller_type").unwrap_or_default(),
            variant: root.get("options").and_then(|options| options.get("variant")).and_then(Value::as_str).unwrap_or_default().to_owned(),
            name: words(&root, "name"),
            description: words(&root, "description"),
            sets: sets.collect(),
        })
    }
}

/// Hand-held controllers whose parts are in the same places, the most similar
/// first.
const WITH_STICK: &[&str] = &[
    "oculus_touch",
    "hpmotioncontroller",
    "pico_controller",
    "vive_focus3_controller",
    "vive_cosmos_controller",
    "playstation_vr2_sense",
    "frame_controller",
    "khr_generic_controller",
    "knuckles",
    "knuckles_ev1",
    "holographic_controller",
    "generic",
    "vive_controller",
    "khr_simple_controller",
];
/// The same for controllers with a trackpad instead of a stick.
const WITH_PAD: &[&str] = &[
    "vive_controller",
    "holographic_controller",
    "generic",
    "knuckles",
    "knuckles_ev1",
    "khr_generic_controller",
    "oculus_touch",
    "hpmotioncontroller",
    "pico_controller",
    "vive_focus3_controller",
    "vive_cosmos_controller",
    "playstation_vr2_sense",
    "frame_controller",
    "khr_simple_controller",
];
/// The Windows controllers of 2017 have a trackpad and a stick.
const WITH_BOTH: &[&str] = &["hpmotioncontroller", "vive_controller", "knuckles", "oculus_touch"];

/// The kind of controller whose binding fits best when there is none for the
/// one the user has.  `None` when nothing in `available` is held in a hand.
pub fn nearest_binding<'a>(controller_type: &str, has_stick: bool, available: &[&'a str]) -> Option<&'a str> {
    let first: &[&str] = match controller_type {
        "holographic_controller" => WITH_BOTH,
        "knuckles" => &["knuckles_ev1"],
        "knuckles_ev1" => &["knuckles"],
        _ => &[],
    };
    let usual = if has_stick { WITH_STICK } else { WITH_PAD };
    first.iter().chain(usual).find_map(|wanted| available.iter().find(|known| *known == wanted).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binding_is_read() {
        let binding = Binding::parse(
            r#"{"controller_type": "knuckles", "name": " Mine ", "options": {"variant": "One"}, "bindings": {"/actions/Main": {
                "sources": [
                    {"path": "/user/hand/LEFT/input/trigger", "mode": "button", "inputs": {"click": {"output": "/actions/main/in/Fire"}, "touch": {}},
                     "parameters": {"click_activate_threshold": "0.55", "haptic_amplitude": 0, "Sticky": true}},
                    {"path": "/user/hand/left/input/trackpad", "mode": "dpad_click", "inputs": {}},
                    {"path": "/user/hand/left/input/trackpad", "mode": "dance", "inputs": {}},
                    {"mode": "button"}, {}
                ],
                "poses": [{"path": "/user/hand/left/pose/raw", "output": "/actions/main/in/hand"}, {"path": "x"}],
                "haptics": [{"path": "/user/hand/left/output/haptic", "output": "/actions/main/out/buzz"}],
                "skeleton": [{"path": "/user/hand/left/input/skeleton/left", "output": "/actions/main/in/fingers"}],
                "chords": [
                    {"inputs": [["/user/hand/left/input/y", "click"], ["/user/hand/right/input/b", "click"]], "output": "/actions/main/in/both"},
                    {}, {"inputs": [["/user/hand/left/input/y"]], "output": "/actions/main/in/half"}
                ]
            }, "/actions/empty": {}}} trailing"#,
        )
        .unwrap();
        assert_eq!((binding.controller_type.as_str(), binding.variant.as_str(), binding.sets.len()), ("knuckles", "One", 2));
        assert_eq!((binding.name.as_str(), binding.description.as_str()), ("Mine", ""));
        let set = binding.sets.iter().find(|set| set.name == "/actions/main").unwrap();
        assert_eq!(set.sources.len(), 2, "unknown modes and half entries are left out");
        let trigger = &set.sources[0];
        assert_eq!((trigger.path.as_str(), trigger.mode), ("/user/hand/left/input/trigger", Mode::Button));
        assert_eq!(trigger.inputs, [("click".to_owned(), "/actions/main/in/fire".to_owned())]);
        let parameters = &trigger.parameters;
        assert_eq!((parameters.number("click_activate_threshold"), parameters.number("haptic_amplitude")), (Some(0.55), Some(0.0)));
        assert_eq!((parameters.flag("sticky"), parameters.flag("other"), parameters.number("sticky")), (true, false, None));
        assert_eq!((set.sources[1].mode, set.sources[1].parameters.word("sub_mode")), (Mode::Dpad, Some("click")));
        assert_eq!((set.poses.len(), set.haptics.len(), set.skeletons.len(), set.chords.len()), (1, 1, 1, 1));
        assert_eq!(Binding::parse("{}"), Err(FileError::Missing("bindings")));
    }

    #[test]
    fn the_most_similar_controller_stands_in() {
        let available = ["rift", "vive_controller", "oculus_touch", "knuckles"];
        assert_eq!(nearest_binding("hpmotioncontroller", true, &available), Some("oculus_touch"));
        assert_eq!(nearest_binding("holographic_controller", true, &available), Some("vive_controller"));
        assert_eq!(nearest_binding("something_new", false, &available), Some("vive_controller"));
        assert_eq!(nearest_binding("knuckles", true, &["gamepad", "vive"]), None);
    }
}
