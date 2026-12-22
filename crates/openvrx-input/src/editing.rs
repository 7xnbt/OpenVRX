//! Making bindings by hand: what the parts of a kind of controller can do,
//! changing what an action is bound to, and writing the file.
//!
//! The files are those of OpenVR, so a binding made here works in SteamVR
//! too, and one from SteamVR can be changed here.

use serde_json::{json, Map, Value};

use crate::binding::{Binding, Chord, Link, Mode, Parameters, SetBindings, Source};
use crate::manifest::{set_of, ActionKind};

/// What an input of a mode gives an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Output {
    /// Yes or no.
    Boolean,
    /// One number.
    Vector1,
    /// Two numbers.
    Vector2,
}

impl Output {
    /// An action of this kind can be bound to it.
    pub fn fits(self, kind: ActionKind) -> bool {
        matches!(
            (self, kind),
            (Self::Boolean, ActionKind::Boolean) | (Self::Vector1, ActionKind::Vector1) | (Self::Vector2, ActionKind::Vector2)
        )
    }
}

/// What a part of a controller is like, which says how it can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartKind {
    /// Pressed or not, perhaps touched.
    Button,
    /// Pulled by a finger.
    Trigger,
    /// Squeezed by the hand.
    Grip,
    /// A stick.
    Joystick,
    /// A pad that knows where the finger is.
    Trackpad,
}

impl PartKind {
    /// The modes it can be used in, the usual one first.
    pub fn modes(self) -> &'static [Mode] {
        match self {
            Self::Button => &[Mode::Button, Mode::ToggleButton],
            Self::Trigger => &[Mode::Trigger, Mode::Button, Mode::ToggleButton],
            Self::Grip => &[Mode::Trigger, Mode::Button, Mode::Grab, Mode::ForceSensor, Mode::ToggleButton],
            Self::Joystick => &[Mode::Joystick, Mode::Button, Mode::Dpad, Mode::Scroll],
            Self::Trackpad => &[Mode::Trackpad, Mode::Button, Mode::Dpad, Mode::Scroll],
        }
    }

    /// What a part probably is that a binding uses in this mode.
    fn of_mode(mode: Mode) -> Self {
        match mode {
            Mode::Trigger => Self::Trigger,
            Mode::Grab | Mode::ForceSensor => Self::Grip,
            Mode::Joystick => Self::Joystick,
            Mode::Trackpad | Mode::Dpad | Mode::Scroll => Self::Trackpad,
            _ => Self::Button,
        }
    }
}

/// The inputs a mode has, and what they give.
pub fn inputs_of(mode: Mode) -> &'static [(&'static str, Output)] {
    use Output::{Boolean, Vector1, Vector2};
    match mode {
        Mode::Button => &[("click", Boolean), ("touch", Boolean), ("double", Boolean), ("long", Boolean), ("held", Boolean)],
        Mode::ToggleButton => &[("click", Boolean)],
        Mode::Trigger => &[("pull", Vector1), ("click", Boolean), ("touch", Boolean)],
        Mode::Joystick | Mode::Trackpad => &[("position", Vector2), ("click", Boolean), ("touch", Boolean)],
        Mode::Dpad => &[("north", Boolean), ("east", Boolean), ("south", Boolean), ("west", Boolean), ("center", Boolean)],
        Mode::Scroll => &[("scroll", Vector2)],
        Mode::Grab => &[("grab", Boolean)],
        Mode::ForceSensor => &[("force", Vector1)],
        Mode::ScalarConstant => &[("value", Vector1)],
        Mode::None => &[],
    }
}

/// A part of a controller, such as its trigger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Its path below the hand: `/input/trigger`.
    pub path: String,
    /// What it is like.
    pub kind: PartKind,
}

impl Part {
    fn new(path: &str, kind: PartKind) -> Self {
        Self { path: path.to_owned(), kind }
    }

    /// Its name for people.
    pub fn label(&self) -> String {
        part_label(&self.path)
    }
}

/// The name for people of a part below the hand, such as `/input/trigger`.
pub fn part_label(path: &str) -> String {
    let last = path.rsplit('/').next().unwrap_or(path);
    match last {
        "a" | "b" | "x" | "y" => last.to_uppercase(),
        "application_menu" => "Menu".to_owned(),
        "thumbstick" => "Thumbstick".to_owned(),
        _ => {
            let mut text = last.replace('_', " ");
            if let Some(first) = text.get(..1) {
                text.replace_range(..1, &first.to_uppercase());
            }
            text
        }
    }
}

/// The hands, as OpenVR names them, and their names for people.
pub const HANDS: [(&str, &str); 2] = [("/user/hand/left", "Left"), ("/user/hand/right", "Right")];

/// The poses a hand has, below the hand, and their names for people.
pub const POSES: [(&str, &str); 4] = [("/pose/raw", "Raw"), ("/pose/tip", "Tip"), ("/pose/handgrip", "Grip"), ("/pose/base", "Base")];

/// Where the motor of a hand's controller is, below the hand.
pub const HAPTIC: &str = "/output/haptic";

/// Kinds of controllers that people have, and their names for people.
pub const CONTROLLER_TYPES: &[(&str, &str)] = &[
    ("knuckles", "Valve Index Controller"),
    ("vive_controller", "Vive Controller"),
    ("oculus_touch", "Oculus Touch"),
    ("holographic_controller", "Windows Mixed Reality"),
    ("hpmotioncontroller", "HP Reverb G2 Controller"),
    ("vive_cosmos_controller", "Vive Cosmos Controller"),
    ("vive_focus3_controller", "Vive Focus 3 Controller"),
    ("pico_controller", "Pico Controller"),
    ("playstation_vr2_sense", "PlayStation VR2 Sense"),
    ("generic", "Generic Controller"),
];

/// The name for people of a kind of controller; the kind itself for one
/// that isn't known.
pub fn controller_label(controller_type: &str) -> &str {
    CONTROLLER_TYPES.iter().find(|(name, _)| *name == controller_type).map_or(controller_type, |(_, label)| label)
}

/// The parts of the controller of a kind for a hand (`/user/hand/left`), as
/// far as OpenVRX knows them.  Kinds it doesn't know get the parts that most
/// controllers have.
pub fn parts_of(controller_type: &str, hand: &str) -> Vec<Part> {
    use PartKind::{Button, Grip, Joystick, Trackpad, Trigger};
    let left = hand.ends_with("left");
    let (upper, lower) = if left { ("/input/y", "/input/x") } else { ("/input/b", "/input/a") };
    let parts: Vec<(&str, PartKind)> = match controller_type {
        "knuckles" | "knuckles_ev1" => vec![
            ("/input/a", Button),
            ("/input/b", Button),
            ("/input/trigger", Trigger),
            ("/input/grip", Grip),
            ("/input/thumbstick", Joystick),
            ("/input/trackpad", Trackpad),
            ("/input/system", Button),
        ],
        "vive_controller" => vec![
            ("/input/trigger", Trigger),
            ("/input/trackpad", Trackpad),
            ("/input/grip", Button),
            ("/input/application_menu", Button),
            ("/input/system", Button),
        ],
        "holographic_controller" => vec![
            ("/input/trigger", Trigger),
            ("/input/grip", Button),
            ("/input/joystick", Joystick),
            ("/input/trackpad", Trackpad),
            ("/input/application_menu", Button),
            ("/input/system", Button),
        ],
        "vive_cosmos_controller" => vec![
            (lower, Button),
            (upper, Button),
            ("/input/trigger", Trigger),
            ("/input/bumper", Button),
            ("/input/grip", Button),
            ("/input/joystick", Joystick),
            ("/input/system", Button),
        ],
        "oculus_touch" | "hpmotioncontroller" | "vive_focus3_controller" | "pico_controller" | "playstation_vr2_sense" => vec![
            (lower, Button),
            (upper, Button),
            ("/input/trigger", Trigger),
            ("/input/grip", Grip),
            ("/input/joystick", Joystick),
            ("/input/system", Button),
        ],
        _ => vec![
            ("/input/a", Button),
            ("/input/b", Button),
            ("/input/x", Button),
            ("/input/y", Button),
            ("/input/trigger", Trigger),
            ("/input/grip", Grip),
            ("/input/joystick", Joystick),
            ("/input/thumbstick", Joystick),
            ("/input/trackpad", Trackpad),
            ("/input/application_menu", Button),
            ("/input/system", Button),
        ],
    };
    parts.into_iter().map(|(path, kind)| Part::new(path, kind)).collect()
}

/// The parts of a hand (`/user/hand/left`) that a binding uses, for kinds of
/// controllers whose parts OpenVRX doesn't know.
pub fn parts_used(binding: &Binding, hand: &str) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for source in binding.sets.iter().flat_map(|set| &set.sources) {
        let Some(path) = source.path.strip_prefix(hand).filter(|path| path.starts_with("/input/")) else { continue };
        if !parts.iter().any(|part| part.path == path) {
            parts.push(Part::new(path, PartKind::of_mode(source.mode)));
        }
    }
    parts
}

/// Something an action is bound to.  Paths are whole: `/user/hand/left/...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Use {
    /// An input of a part used in a mode, such as the click of the trigger
    /// used as a button.
    Input {
        /// The part.
        path: String,
        /// How it is used.
        mode: Mode,
        /// Which of the mode's inputs.
        input: String,
    },
    /// A pose.
    Pose(String),
    /// A motor.
    Haptic(String),
    /// The fingers of a hand.
    Skeleton(String),
    /// Several inputs at once: parts and what has to be done with each.
    /// Kept as they are; the editor doesn't make them.
    Chord(Vec<(String, String)>),
}

impl Binding {
    /// An empty binding for a kind of controller.
    pub fn new(controller_type: &str) -> Self {
        Self { controller_type: controller_type.to_lowercase(), ..Self::default() }
    }

    fn set_of(&self, action: &str) -> Option<&SetBindings> {
        let name = set_of(action)?;
        self.sets.iter().find(|set| set.name == name)
    }

    fn set_of_mut(&mut self, action: &str) -> Option<&mut SetBindings> {
        let name = set_of(action)?;
        if let Some(index) = self.sets.iter().position(|set| set.name == name) {
            return Some(&mut self.sets[index]);
        }
        self.sets.push(SetBindings { name: name.to_owned(), ..SetBindings::default() });
        self.sets.last_mut()
    }

    /// What an action (`/actions/main/in/fire`, in lower case) is bound to.
    pub fn uses(&self, action: &str) -> Vec<Use> {
        let Some(set) = self.set_of(action) else { return Vec::new() };
        let mut uses = Vec::new();
        for source in &set.sources {
            for (input, output) in &source.inputs {
                if output == action {
                    uses.push(Use::Input { path: source.path.clone(), mode: source.mode, input: input.clone() });
                }
            }
        }
        let links = |links: &[Link], make: fn(String) -> Use| -> Vec<Use> {
            links.iter().filter(|link| link.output == action).map(|link| make(link.path.clone())).collect()
        };
        uses.extend(links(&set.poses, Use::Pose));
        uses.extend(links(&set.haptics, Use::Haptic));
        uses.extend(links(&set.skeletons, Use::Skeleton));
        uses.extend(set.chords.iter().filter(|chord| chord.output == action).map(|chord| Use::Chord(chord.inputs.clone())));
        uses
    }

    /// Bind an action (in lower case) to something as well.  `false` when it
    /// is bound to it already, or the name is no action's.
    pub fn add(&mut self, action: &str, what: Use) -> bool {
        if self.uses(action).contains(&what) {
            return false;
        }
        let Some(set) = self.set_of_mut(action) else { return false };
        let output = action.to_owned();
        match what {
            Use::Input { path, mode, input } => {
                // One source has an input only once; another one is needed for
                // a second action on the same input.
                let free = set.sources.iter_mut().find(|s| s.path == path && s.mode == mode && !s.inputs.iter().any(|(name, _)| *name == input));
                match free {
                    Some(source) => source.inputs.push((input, output)),
                    None => set.sources.push(Source { path, mode, inputs: vec![(input, output)], parameters: Parameters::default() }),
                }
            }
            Use::Pose(path) => set.poses.push(Link { path, output }),
            Use::Haptic(path) => set.haptics.push(Link { path, output }),
            Use::Skeleton(path) => set.skeletons.push(Link { path, output }),
            Use::Chord(inputs) => set.chords.push(Chord { inputs, output }),
        }
        true
    }

    /// Bind an action (in lower case) to this no longer.  `false` when it
    /// wasn't.
    pub fn remove(&mut self, action: &str, what: &Use) -> bool {
        let Some(set) = self.set_of_mut(action) else { return false };
        let before = set_size(set);
        match what {
            Use::Input { path, mode, input } => {
                for source in set.sources.iter_mut().filter(|s| s.path == *path && s.mode == *mode) {
                    source.inputs.retain(|(name, output)| !(name == input && output == action));
                }
                set.sources.retain(|source| !source.inputs.is_empty());
            }
            Use::Pose(path) => set.poses.retain(|link| !(link.path == *path && link.output == action)),
            Use::Haptic(path) => set.haptics.retain(|link| !(link.path == *path && link.output == action)),
            Use::Skeleton(path) => set.skeletons.retain(|link| !(link.path == *path && link.output == action)),
            Use::Chord(inputs) => set.chords.retain(|chord| !(chord.inputs == *inputs && chord.output == action)),
        }
        set_size(set) != before
    }

    /// The binding as an OpenVR binding file, for the program `app_key`.
    pub fn to_json(&self, app_key: &str) -> String {
        let mut sets = Map::new();
        for set in &self.sets {
            let sources: Vec<Value> = set.sources.iter().map(source_json).collect();
            let links = |links: &[Link]| -> Vec<Value> { links.iter().map(|link| json!({"path": link.path, "output": link.output})).collect() };
            let chords: Vec<Value> = set.chords.iter().map(|chord| json!({"output": chord.output, "inputs": chord.inputs})).collect();
            let value = json!({
                "sources": sources,
                "poses": links(&set.poses),
                "haptics": links(&set.haptics),
                "skeleton": links(&set.skeletons),
                "chords": chords,
            });
            sets.insert(set.name.clone(), value);
        }
        let mut root = json!({
            "action_manifest_version": 0,
            "alias_info": {},
            "app_key": app_key,
            "bindings": sets,
            "category": "steamvr_input",
            "controller_type": self.controller_type,
            "description": self.description,
            "name": self.name,
            "options": {},
            "simulated_actions": [],
        });
        if !self.variant.is_empty() {
            root["options"]["variant"] = Value::String(self.variant.clone());
        }
        // Writing a value of serde_json can't fail.
        serde_json::to_string_pretty(&root).unwrap_or_default()
    }
}

fn set_size(set: &SetBindings) -> usize {
    let inputs: usize = set.sources.iter().map(|source| source.inputs.len()).sum();
    inputs + set.sources.len() + set.poses.len() + set.haptics.len() + set.skeletons.len() + set.chords.len()
}

fn source_json(source: &Source) -> Value {
    let inputs: Map<String, Value> = source.inputs.iter().map(|(input, output)| (input.clone(), json!({ "output": output }))).collect();
    let parameters: Map<String, Value> = source.parameters.iter().map(|(key, value)| (key.to_owned(), Value::String(value.to_owned()))).collect();
    let mut value = json!({"path": source.path, "mode": source.mode.name(), "inputs": inputs});
    if !parameters.is_empty() {
        value["parameters"] = Value::Object(parameters);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::components;
    use crate::{ActionManifest, Controller, InputEngine, Reading, Values};

    const ACTIONS: &str = r#"{"actions": [
        {"name": "/actions/main/in/Fire", "type": "boolean"}, {"name": "/actions/main/in/move", "type": "vector2"},
        {"name": "/actions/main/in/hand", "type": "pose"}, {"name": "/actions/main/out/buzz", "type": "vibration"},
        {"name": "/actions/menu/in/open", "type": "boolean"}]}"#;

    const FIRE: &str = "/actions/main/in/fire";

    fn input(path: &str, mode: Mode, input: &str) -> Use {
        Use::Input { path: path.to_owned(), mode, input: input.to_owned() }
    }

    #[test]
    fn what_fits_what() {
        let trigger = inputs_of(Mode::Trigger);
        assert!(trigger.iter().any(|(name, output)| *name == "pull" && output.fits(ActionKind::Vector1)));
        assert!(!Output::Boolean.fits(ActionKind::Vector2) && !Output::Vector2.fits(ActionKind::Pose));
        assert!(PartKind::Joystick.modes().contains(&Mode::Dpad) && !PartKind::Button.modes().contains(&Mode::Joystick));
        for kind in [PartKind::Button, PartKind::Trigger, PartKind::Grip, PartKind::Joystick, PartKind::Trackpad] {
            assert!(kind.modes().iter().all(|mode| !inputs_of(*mode).is_empty()), "every mode offered has inputs");
        }
    }

    #[test]
    fn controllers_have_their_parts() {
        let paths = |kind: &str, hand: &str| -> Vec<String> { parts_of(kind, hand).into_iter().map(|part| part.path).collect() };
        assert!(paths("oculus_touch", "/user/hand/left").contains(&"/input/x".to_owned()));
        assert!(paths("oculus_touch", "/user/hand/right").contains(&"/input/a".to_owned()));
        assert!(!paths("oculus_touch", "/user/hand/right").contains(&"/input/x".to_owned()));
        assert!(paths("knuckles", "/user/hand/left").contains(&"/input/thumbstick".to_owned()));
        assert!(!paths("something_new", "/user/hand/left").is_empty());
        assert_eq!((part_label("/input/application_menu"), part_label("/input/a"), part_label("/input/trigger")), ("Menu".into(), "A".into(), "Trigger".into()));
        assert_eq!((controller_label("knuckles"), controller_label("mine")), ("Valve Index Controller", "mine"));

        let used = Binding::parse(r#"{"bindings": {"/actions/main": {"sources": [
            {"path": "/user/hand/left/input/wheel", "mode": "joystick", "inputs": {}},
            {"path": "/user/hand/right/input/pedal", "mode": "trigger", "inputs": {}}]}}}"#)
        .unwrap();
        assert_eq!(parts_used(&used, "/user/hand/left"), [Part::new("/input/wheel", PartKind::Joystick)]);
    }

    #[test]
    fn actions_are_bound_and_unbound() {
        let mut binding = Binding::new("Knuckles");
        let trigger = input("/user/hand/right/input/trigger", Mode::Trigger, "click");
        assert!(binding.add(FIRE, trigger.clone()));
        assert!(!binding.add(FIRE, trigger.clone()), "only once");
        assert!(binding.add("/actions/main/in/other", input("/user/hand/right/input/trigger", Mode::Trigger, "click")));
        assert!(binding.add(FIRE, input("/user/hand/right/input/trigger", Mode::Trigger, "touch")));
        assert!(!binding.add("no action", Use::Pose("/user/hand/left/pose/raw".into())));
        let set = &binding.sets[0];
        assert_eq!((set.name.as_str(), set.sources.len()), ("/actions/main", 2), "a second action on the same input needs a source of its own");
        assert_eq!(set.sources[0].inputs.len(), 2);
        assert_eq!(binding.uses(FIRE).len(), 2);
        assert!(binding.remove(FIRE, &trigger) && !binding.remove(FIRE, &trigger));
        assert_eq!(binding.uses(FIRE), [input("/user/hand/right/input/trigger", Mode::Trigger, "touch")]);
        assert!(binding.remove("/actions/main/in/other", &trigger));
        assert_eq!(binding.sets[0].sources.len(), 1, "sources without inputs go");
    }

    #[test]
    fn a_written_binding_reads_the_same_and_works() {
        let mut binding = Binding::new("knuckles");
        binding.name = "My own".into();
        binding.add(FIRE, input("/user/hand/left/input/a", Mode::Button, "click"));
        binding.add("/actions/main/in/move", input("/user/hand/left/input/thumbstick", Mode::Joystick, "position"));
        binding.add("/actions/main/in/hand", Use::Pose("/user/hand/left/pose/tip".into()));
        binding.add("/actions/main/out/buzz", Use::Haptic("/user/hand/left/output/haptic".into()));
        binding.add("/actions/menu/in/open", input("/user/hand/left/input/trackpad", Mode::Dpad, "north"));
        binding.sets[0].sources[0].parameters = Parameters::from_pairs(&[("click_activate_threshold", "0.3")]);
        let text = binding.to_json("steam.app.1");
        let read = Binding::parse(&text).unwrap();
        assert_eq!(read, binding);
        assert!(text.contains("\"app_key\": \"steam.app.1\""));

        // The program gets the action from the part chosen for it.
        let mut engine = InputEngine::new(ActionManifest::parse(ACTIONS).unwrap());
        let paths = ["/input/a/click", "/input/trigger/click", "/pose/tip", "/output/haptic"];
        let parts = components(&paths);
        engine.set_controller(&Controller { device: 1, place: "/user/hand/left", controller_type: "knuckles", components: &parts, binding: &read });
        let fire = engine.manifest().action(FIRE).unwrap();
        let sets = [crate::ActiveSet { set: 0, ..Default::default() }];
        let mut readings = vec![Reading { active: true, ..Reading::default() }; paths.len()];
        readings[1].value = 1.0;
        engine.update(&sets, &[Values { device: 1, readings: readings.clone() }], 10, true);
        assert!(!engine.digital(fire, None).state, "the trigger does nothing now");
        readings[0] = Reading { value: 1.0, active: true, changed_ns: 15 };
        engine.update(&sets, &[Values { device: 1, readings }], 20, true);
        assert!(engine.digital(fire, None).state);
        assert_eq!(engine.haptic(engine.manifest().action("/actions/main/out/buzz").unwrap(), None).len(), 1);
    }
}
