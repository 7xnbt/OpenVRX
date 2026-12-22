//! Tests of the engine with two made-up controllers.

use super::*;
use crate::parts::components;

const ACTIONS: &str = r#"{"actions": [
    {"name": "/actions/main/in/fire", "type": "boolean"}, {"name": "/actions/main/in/pull", "type": "vector1"},
    {"name": "/actions/main/in/move", "type": "vector2"}, {"name": "/actions/main/in/hand", "type": "pose"},
    {"name": "/actions/main/in/fingers", "type": "skeleton"}, {"name": "/actions/main/in/both", "type": "boolean"},
    {"name": "/actions/main/out/buzz", "type": "vibration"}, {"name": "/actions/menu/in/select", "type": "boolean"}]}"#;

/// A binding for the Index controllers; `*` stands for both hands.
const BINDING: &str = r#"{"controller_type": "knuckles", "bindings": {
    "/actions/main": {
        "sources": [
            {"path": "/user/hand/*/input/trigger", "mode": "trigger",
             "inputs": {"click": {"output": "/actions/main/in/fire"}, "pull": {"output": "/actions/main/in/pull"}}},
            {"path": "/user/hand/*/input/thumbstick", "mode": "joystick", "inputs": {"position": {"output": "/actions/main/in/move"}}}
        ],
        "poses": [{"path": "/user/hand/*/pose/tip", "output": "/actions/main/in/hand"}],
        "haptics": [{"path": "/user/hand/*/output/haptic", "output": "/actions/main/out/buzz"}]
    },
    "/actions/unknown": {}
}}"#;

/// What only the left hand has.
const LEFT_ONLY: &str = r#"{"bindings": {
    "/actions/main": {
        "skeleton": [{"path": "/user/hand/left/input/skeleton/left", "output": "/actions/main/in/fingers"}],
        "chords": [{"inputs": [["/user/hand/left/input/a", "click"], ["/user/hand/right/input/a", "click"]], "output": "/actions/main/in/both"}]
    },
    "/actions/menu": {"sources": [{"path": "/user/hand/left/input/trigger", "mode": "button",
        "inputs": {"click": {"output": "/actions/menu/in/select"}}}]}
}}"#;

fn binding() -> Binding {
    let mut binding = Binding::parse(&BINDING.replace('*', "left")).unwrap();
    binding.sets.extend(Binding::parse(&BINDING.replace('*', "right")).unwrap().sets);
    binding.sets.extend(Binding::parse(LEFT_ONLY).unwrap().sets);
    binding
}

const PARTS: &[&str] = &[
    "/input/trigger/value",
    "/input/trigger/click",
    "/input/thumbstick/x",
    "/input/thumbstick/y",
    "/input/a/click",
    "/pose/raw",
    "/output/haptic",
    "/input/skeleton/left",
];

/// Two controllers; `set` changes a component of one.
struct Test {
    engine: InputEngine,
    values: Vec<Values>,
    now_ns: u64,
}

impl Test {
    fn new() -> Self {
        let mut engine = InputEngine::new(ActionManifest::parse(ACTIONS).unwrap());
        let (binding, components) = (binding(), components(PARTS));
        for (device, place) in [(2, "/user/hand/right"), (1, "/user/hand/left")] {
            let controller = Controller { device, place, controller_type: "knuckles", components: &components, binding: &binding };
            engine.set_controller(&controller);
        }
        let values = [1, 2].map(|device| Values { device, readings: vec![Reading { active: true, ..Reading::default() }; PARTS.len()] });
        Self { engine, values: values.to_vec(), now_ns: 1000 }
    }

    fn set(&mut self, device: usize, part: &str, value: f32) {
        let index = PARTS.iter().position(|p| *p == part).unwrap();
        self.values[device - 1].readings[index] = Reading { value, active: true, changed_ns: self.now_ns + 5 };
    }

    fn update(&mut self, sets: &[ActiveSet]) {
        self.now_ns += 10;
        self.engine.update(sets, &self.values, self.now_ns, true);
    }

    fn action(&self, name: &str) -> usize {
        self.engine.manifest().action(name).unwrap()
    }

    fn digital(&self, name: &str, restrict: Option<&str>) -> Digital {
        self.engine.digital(self.action(name), restrict)
    }
}

fn set(set: usize, priority: i32) -> ActiveSet {
    ActiveSet { set, priority, ..ActiveSet::default() }
}

const FIRE: &str = "/actions/main/in/fire";
const LEFT: Option<&str> = Some("/user/hand/left");
const RIGHT: Option<&str> = Some("/user/hand/right");

#[test]
fn either_hand_does_it_and_each_can_be_asked() {
    let mut test = Test::new();
    assert_eq!(test.digital(FIRE, None), Digital::default(), "nothing before the first update");
    test.update(&[set(0, 0)]);
    let fire = test.digital(FIRE, None);
    assert_eq!((fire.active, fire.state, fire.changed), (true, false, false));
    test.set(2, "/input/trigger/click", 1.0);
    test.update(&[set(0, 0)]);
    let fire = test.digital(FIRE, None);
    assert_eq!((fire.state, fire.changed, fire.changed_ns), (true, true, 1015), "the driver's time");
    assert_eq!(test.engine.origin_path(fire.origin.unwrap()), "/user/hand/right/input/trigger");
    assert_eq!((test.digital(FIRE, LEFT).state, test.digital(FIRE, RIGHT).state), (false, true));
    assert!(test.digital(FIRE, LEFT).active);
    test.update(&[set(0, 0)]);
    let fire = test.digital(FIRE, None);
    assert_eq!((fire.state, fire.changed, fire.changed_ns), (true, false, 1015));
    // The other hand does it too: still the same for the program.
    test.set(1, "/input/trigger/click", 1.0);
    test.update(&[set(0, 0)]);
    assert!(!test.digital(FIRE, None).changed && test.digital(FIRE, LEFT).changed);
    assert_eq!(test.digital(FIRE, Some("/user/gamepad")), Digital::default());
}

#[test]
fn the_larger_number_counts() {
    let mut test = Test::new();
    test.set(1, "/input/thumbstick/x", -0.5);
    test.set(2, "/input/thumbstick/y", 0.25);
    test.update(&[set(0, 0)]);
    let action = test.action("/actions/main/in/move");
    assert_eq!(test.engine.analog(action, None).value, [-0.5, 0.0, 0.0]);
    assert_eq!(test.engine.analog(action, RIGHT).value, [0.0, 0.25, 0.0]);
    test.set(1, "/input/thumbstick/x", -0.75);
    test.update(&[set(0, 0)]);
    let analog = test.engine.analog(action, None);
    assert_eq!((analog.active, analog.delta), (true, [-0.25, 0.0, 0.0]));
}

#[test]
fn a_set_with_a_higher_priority_takes_the_input() {
    let mut test = Test::new();
    test.set(1, "/input/trigger/click", 1.0);
    test.set(1, "/input/trigger/value", 1.0);
    let select = "/actions/menu/in/select";
    test.update(&[set(0, 0), set(1, 0)]);
    assert!(test.digital(FIRE, None).state && test.digital(select, None).state, "the same priority: both");
    test.update(&[set(0, 0), set(1, 1)]);
    assert!(test.digital(select, None).state);
    let fire = test.digital(FIRE, None);
    assert_eq!((fire.state, fire.active), (false, true), "the right trigger still does it");
    assert!(!test.digital(FIRE, LEFT).active);
    test.update(&[set(1, 0)]);
    assert!(!test.digital(FIRE, None).active, "a set that isn't used");
    let menu_right = ActiveSet { set: 1, restrict: Some("/user/hand/right".into()), secondary: Some(0), priority: 0 };
    test.update(&[menu_right]);
    assert!(test.digital(FIRE, None).state && !test.digital(select, None).active);
}

#[test]
fn devices_come_and_go() {
    let mut test = Test::new();
    let (hand, buzz, fingers) = ("/actions/main/in/hand", "/actions/main/out/buzz", "/actions/main/in/fingers");
    let (hand, buzz, fingers) = (test.action(hand), test.action(buzz), test.action(fingers));
    assert_eq!(test.engine.pose(hand, None), None, "the set isn't active yet");
    test.update(&[set(0, 0)]);
    let pose = test.engine.pose(hand, RIGHT).unwrap();
    assert_eq!((pose.device, pose.path.as_str()), (2, "/pose/tip"));
    assert_eq!(test.engine.pose(hand, None).unwrap().device, 1, "the left hand first");
    assert_eq!(test.engine.pose(fingers, None).unwrap().path, "/pose/raw");
    assert_eq!(test.engine.skeletal(fingers).map(|s| (s.device, s.component)), Some((1, 7)));
    assert_eq!(test.engine.haptic(buzz, None), [1, 2].map(|device| MotorSource { device, component: 6 }));
    assert_eq!(test.engine.haptic(buzz, LEFT).len(), 1);
    assert_eq!(test.engine.origins(hand).len(), 2);
    let info = test.engine.origin_info("/user/hand/right/input/trigger").unwrap();
    assert_eq!((info.device, info.place.as_str(), info.part.as_str()), (2, "/user/hand/right", "/input/trigger"));

    test.set(1, "/input/trigger/click", 1.0);
    test.update(&[set(0, 0)]);
    let left = test.values.remove(0);
    test.update(&[set(0, 0)]);
    let fire = test.digital(FIRE, None);
    assert_eq!((fire.state, fire.changed), (false, true), "the controller was switched off while the trigger was pulled");
    assert_eq!(test.engine.pose(hand, None).unwrap().device, 2);
    test.values.insert(0, left);
    test.engine.remove_controller(1);
    test.update(&[set(0, 0)]);
    assert_eq!((test.engine.origins(hand).len(), test.engine.origin_info("/user/hand/left")), (1, None));
}

#[test]
fn both_hands_at_once() {
    let mut test = Test::new();
    let both = "/actions/main/in/both";
    test.set(1, "/input/a/click", 1.0);
    test.update(&[set(0, 0)]);
    assert_eq!((test.digital(both, None).state, test.digital(both, None).active), (false, true));
    test.set(2, "/input/a/click", 1.0);
    test.update(&[set(0, 0)]);
    assert!(test.digital(both, None).state);
}

#[test]
fn nothing_is_pressed_while_nobody_listens() {
    let mut test = Test::new();
    test.set(1, "/input/trigger/click", 1.0);
    test.engine.update(&[set(0, 0)], &test.values, 2000, false);
    assert!(!test.digital(FIRE, None).state);
    assert!(test.engine.pose(test.action("/actions/main/in/hand"), None).is_some());
}

#[test]
fn a_binding_for_another_controller_is_translated() {
    let mut engine = InputEngine::new(ActionManifest::parse(ACTIONS).unwrap());
    let wand = components(&["/input/trigger/value", "/input/trackpad/x", "/input/trackpad/y", "/input/trackpad/touch"]);
    let binding = binding();
    let controller = Controller { device: 4, place: "/user/hand/left", controller_type: "vive_controller", components: &wand, binding: &binding };
    engine.set_controller(&controller);
    let readings = [0.7, 0.1, 0.2, 1.0].map(|value| Reading { value, active: true, changed_ns: 0 }).to_vec();
    engine.update(&[set(0, 0)], &[Values { device: 4, readings }], 10, true);
    let action = |name: &str| engine.manifest().action(name).unwrap();
    assert!(engine.digital(action(FIRE), None).state, "a trigger without a switch");
    let moved = engine.analog(action("/actions/main/in/move"), None);
    assert_eq!((moved.value, engine.origin_path(moved.origin.unwrap())), ([0.1, 0.2, 0.0], "/user/hand/left/input/trackpad"));
    let info = engine.binding_info(action("/actions/main/in/pull"));
    let trigger = ("/user/hand/left", "/input/trigger", "trigger", "pull", "trigger");
    assert_eq!(info.iter().map(|i| (i.place.as_str(), i.part.as_str(), i.mode, i.slot.as_str(), i.source_type)).collect::<Vec<_>>(), [trigger]);
}
