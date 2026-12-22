//! The parts of a controller's model: where they are, and how they move when
//! somebody presses a button or turns a stick.
//!
//! `<name>.json` next to a model lists them.  What the numbers in it mean was
//! worked out from SteamVR 2.19.7's answers for its own models.

use std::path::PathBuf;

use serde_json::Value;

use crate::SteamVrInstall;

/// A turn and a move: three rows of four numbers, as in OpenVR.
pub type Place = [[f32; 4]; 3];

/// Changes nothing.
pub const NOWHERE_ELSE: Place = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

/// Number of the button that belongs to the first axis.
const FIRST_AXIS_BUTTON: u32 = 32;

/// What a hand does to a controller.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Controls {
    /// One bit for each button that is pressed.
    pub pressed: u64,
    /// The same for touching.
    pub touched: u64,
    /// Sticks, pads and triggers.
    pub axes: [[f32; 2]; 5],
}

/// How a part is at the moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartState {
    /// Where to draw its model, seen from the controller.
    pub model: Place,
    /// Its own middle, seen from the controller.
    pub local: Place,
    /// Nothing moves it.
    pub fixed: bool,
    /// Whether it is to be drawn.
    pub visible: bool,
    /// A finger is on it.
    pub touched: bool,
    /// It is pressed.
    pub pressed: bool,
}

/// One part.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its name, such as `trigger`.
    pub name: String,
    /// Its model, when there is something to see.
    pub file: Option<PathBuf>,
    local: Place,
    motion: Option<Motion>,
    visible: Visibility,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Visibility {
    usually: bool,
    touched: Option<bool>,
    pressed: Option<bool>,
    scrolling: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
struct Motion {
    button: Option<u32>,
    /// Number of an axis, and 0 for x or 1 for y.
    axis: Option<(usize, usize)>,
    /// How far it moves at 0 and at 1.
    range: [f32; 2],
    /// How far it moves when it is pressed all the way.
    when_pressed: Option<f32>,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Turn { pivot: [f32; 3], axis: [f32; 3] },
    Shift { along: [f32; 3] },
    /// Trackpads and sticks.
    Tilt(Box<Tilt>),
    /// It only lights up.
    None,
}

#[derive(Debug, Clone, PartialEq)]
struct Tilt {
    center: [f32; 3],
    /// How the surface is turned.
    surface: Place,
    /// Degrees at -1 and at 1, for x and y.
    degrees: [[f32; 2]; 2],
    /// A trackpad tilts only when it is pressed, a stick always.
    only_pressed: bool,
    /// Where it goes when it is pressed.
    push: [f32; 3],
    /// Where the mark of a finger is at -1 and at 1, for x and y.
    finger: [[f32; 2]; 2],
}

impl SteamVrInstall {
    /// What is known about a model besides its shape, and its folder.
    fn about(&self, model: &str) -> Option<(PathBuf, Value)> {
        let (folder, name) = self.find_render_model(model)?;
        let path = folder.join(format!("{name}.json"));
        if !self.files.is_file(&path) {
            return None;
        }
        match self.files.json(&path) {
            Ok(manifest) => Some((folder, manifest)),
            Err(error) => {
                tracing::warn!("the parts of the model {model} can't be read: {error}");
                None
            }
        }
    }

    /// A small picture of a model.  Art packs have none.
    pub fn thumbnail(&self, model: &str) -> Option<PathBuf> {
        let (folder, manifest) = self.about(model)?;
        if self.files.is_packed(&folder) {
            return None;
        }
        let file = manifest.get("thumbnail")?.as_str().filter(|file| !file.is_empty() && !file.contains(".."))?;
        Some(folder.join(file))
    }

    /// The parts of a model, sorted by name.  Most models have none.
    pub fn parts(&self, model: &str) -> Vec<Part> {
        let Some((folder, manifest)) = self.about(model) else {
            return Vec::new();
        };
        let Some(listed) = manifest.get("components").and_then(Value::as_object) else {
            return Vec::new();
        };
        let mut parts: Vec<Part> = listed
            .iter()
            .filter(|(_, part)| part.is_object())
            .map(|(name, part)| {
                let mut part = read_part(name, part);
                part.file = part.file.map(|file| folder.join(file));
                part
            })
            .collect();
        parts.sort_by(|a, b| a.name.cmp(&b.name));
        parts
    }
}

impl Part {
    /// The buttons that move it, one bit each.
    pub fn buttons(&self) -> u64 {
        let Some(motion) = &self.motion else {
            return 0;
        };
        let of_axis = motion.axis.map(|(axis, _)| FIRST_AXIS_BUTTON + axis as u32);
        [motion.button, of_axis].into_iter().flatten().fold(0, |mask, button| mask | 1u64.checked_shl(button).unwrap_or(0))
    }

    /// Where it is and what it looks like.
    pub fn state(&self, controls: &Controls, scrolling: bool) -> PartState {
        let buttons = self.buttons();
        let (pressed, touched) = (controls.pressed & buttons != 0, controls.touched & buttons != 0);
        let model = self.motion.as_ref().map_or(NOWHERE_ELSE, |motion| motion.place(controls, pressed));
        let shown = &self.visible;
        let mut visible = shown.usually;
        for (now, answer) in [(touched, shown.touched), (pressed, shown.pressed), (scrolling, shown.scrolling)] {
            if let (true, Some(answer)) = (now, answer) {
                visible = answer;
            }
        }
        PartState { model, local: after(&model, &self.local), fixed: buttons == 0, visible, touched, pressed }
    }
}

impl Motion {
    fn place(&self, controls: &Controls, pressed: bool) -> Place {
        let axes = |axis: usize| controls.axes.get(axis).copied().unwrap_or_default();
        let pulled = match self.axis {
            Some((axis, part)) => axes(axis)[part],
            None => f32::from(u8::from(pressed)),
        };
        let far = match self.when_pressed {
            Some(far) if pressed => far,
            _ => between(self.range, pulled),
        };
        match &self.kind {
            Kind::None => NOWHERE_ELSE,
            Kind::Shift { along } => shift(along.map(|a| a * far)),
            Kind::Turn { pivot, axis } => around(pivot, &turn(*axis, far)),
            Kind::Tilt(tilt) => tilt.place(axes(self.axis.map_or(0, |(axis, _)| axis)), pressed),
        }
    }
}

impl Tilt {
    fn place(&self, [x, y]: [f32; 2], pressed: bool) -> Place {
        // Both go from -1 to 1.
        let at = |range, value: f32| between(range, (value + 1.0) / 2.0);
        let mut place = NOWHERE_ELSE;
        if pressed || !self.only_pressed {
            let tilt = after(&turn([0.0, 0.0, 1.0], at(self.degrees[0], x)), &turn([1.0, 0.0, 0.0], at(self.degrees[1], y)));
            let tilt = after(&after(&self.surface, &tilt), &turned_back(&self.surface));
            place = around(&self.center, &tilt);
        }
        if pressed {
            let push = turned(&self.surface, self.push);
            (0..3).for_each(|row| place[row][3] += push[row]);
        }
        let finger = turned(&self.surface, [at(self.finger[0], x), 0.0, at(self.finger[1], y)]);
        after(&place, &shift(finger))
    }
}

fn between([from, to]: [f32; 2], at: f32) -> f32 {
    from + (to - from) * at
}

fn shift([x, y, z]: [f32; 3]) -> Place {
    [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]]
}

/// A turn around an axis through the origin.
fn turn(axis: [f32; 3], degrees: f32) -> Place {
    let length = axis.iter().map(|a| a * a).sum::<f32>().sqrt();
    if length <= f32::EPSILON || degrees == 0.0 {
        return NOWHERE_ELSE;
    }
    let [x, y, z] = axis.map(|a| a / length);
    let (s, c) = degrees.to_radians().sin_cos();
    let t = 1.0 - c;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y, 0.0],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x, 0.0],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c, 0.0],
    ]
}

/// `turned` around the axes x, y and z, in this order.
fn turns([x, y, z]: [f32; 3]) -> Place {
    after(&turn([0.0, 0.0, 1.0], z), &after(&turn([0.0, 1.0, 0.0], y), &turn([1.0, 0.0, 0.0], x)))
}

/// First `second`, then `first`.
fn after(first: &Place, second: &Place) -> Place {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let sum: f32 = (0..3).map(|i| first[row][i] * second[i][column]).sum();
            sum + if column == 3 { first[row][3] } else { 0.0 }
        })
    })
}

/// The same turn around another point.
fn around(point: &[f32; 3], turn: &Place) -> Place {
    after(&after(&shift(*point), turn), &shift(point.map(|a| -a)))
}

fn turned(place: &Place, [x, y, z]: [f32; 3]) -> [f32; 3] {
    place.map(|row| row[0] * x + row[1] * y + row[2] * z)
}

/// The way back of a turn without a move.
fn turned_back(place: &Place) -> Place {
    std::array::from_fn(|row| std::array::from_fn(|column| if column < 3 { place[column][row] } else { 0.0 }))
}

fn numbers<const N: usize>(value: &Value, key: &str) -> Option<[f32; N]> {
    let list = value.get(key)?.as_array()?;
    let mut numbers = [0.0; N];
    for (number, value) in numbers.iter_mut().zip(list) {
        *number = value.as_f64()? as f32;
    }
    (list.len() >= N).then_some(numbers)
}

/// The files that a model's description names.
pub(crate) fn files(description: &Value) -> Vec<PathBuf> {
    let listed = description.get("components").and_then(Value::as_object);
    listed.into_iter().flatten().filter_map(|(name, part)| read_part(name, part).file).collect()
}

fn read_part(name: &str, value: &Value) -> Part {
    let local = value.get("component_local").map_or(NOWHERE_ELSE, |local| {
        after(&shift(numbers(local, "origin").unwrap_or_default()), &turns(numbers(local, "rotate_xyz").unwrap_or_default()))
    });
    let visibility = |key: &str| value.get("visibility").and_then(|visibility| visibility.get(key)).and_then(Value::as_bool);
    let file = value.get("filename").and_then(Value::as_str).filter(|file| !file.is_empty() && !file.contains(".."));
    Part {
        name: name.to_owned(),
        file: file.map(PathBuf::from),
        local,
        motion: value.get("motion").filter(|motion| motion.is_object()).map(read_motion),
        visible: Visibility {
            usually: visibility("default").unwrap_or(true),
            touched: visibility("touch"),
            pressed: visibility("press"),
            scrolling: visibility("scroll"),
        },
    }
}

fn read_motion(value: &Value) -> Motion {
    let number = |key: &str| value.get(key).and_then(Value::as_u64);
    let pair = |key: &str| numbers::<2>(value, key).unwrap_or_default();
    let tilt = |only_pressed: bool, degrees: [&str; 2]| {
        Kind::Tilt(Box::new(Tilt {
            center: numbers(value, "center").unwrap_or_default(),
            surface: turns(numbers(value, "rotate_xyz").unwrap_or_default()),
            degrees: degrees.map(pair),
            only_pressed,
            push: numbers(value, "press_translate").unwrap_or_default(),
            finger: [pair("touch_translate_x"), pair("touch_translate_y")],
        }))
    };
    let kind = match value.get("type").and_then(Value::as_str) {
        Some("rotate") => Kind::Turn {
            pivot: numbers(value, "pivot").unwrap_or_default(),
            axis: numbers(value, "axis").unwrap_or_default(),
        },
        Some("translate") => Kind::Shift { along: numbers(value, "axis").unwrap_or_default() },
        Some("trackpad") => tilt(true, ["press_rotation_x", "press_rotation_y"]),
        Some("joystick") => tilt(false, ["joystick_rotation_x", "joystick_rotation_y"]),
        _ => Kind::None,
    };
    Motion {
        button: number("controller_button").filter(|button| *button < 64).map(|button| button as u32),
        axis: number("controller_axis")
            .filter(|axis| *axis < 5)
            .map(|axis| (axis as usize, usize::from(number("controller_axis_component") == Some(1)))),
        range: numbers(value, "value_mapping").unwrap_or_default(),
        when_pressed: value.get("pressed_value_override").and_then(Value::as_f64).map(|far| far as f32),
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assert_near(a: &Place, b: &Place) {
        assert!(a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-5), "{a:?} isn't {b:?}");
    }

    fn controls(pressed: u64, touched: u64, axis: usize, at: [f32; 2]) -> Controls {
        let mut axes = [[0.0; 2]; 5];
        axes[axis] = at;
        Controls { pressed, touched, axes }
    }

    #[test]
    fn a_trigger_turns_around_its_hinge() {
        let trigger = read_part(
            "trigger",
            &json!({
                "filename": "t.obj",
                "motion": { "type": "rotate", "controller_axis": 1, "controller_axis_component": 0, "value_mapping": [0.0, 60.0],
                    "pressed_value_override": 90.0, "pivot": [0.0, 1.0, 0.0], "axis": [2.0, 0.0, 0.0] },
                "component_local": { "origin": [0.0, 1.0, 3.0], "rotate_xyz": [0.0, 0.0, 0.0] }
            }),
        );
        assert_eq!(trigger.buttons(), 1 << 33);
        let rest = trigger.state(&Controls::default(), false);
        assert_eq!((rest.model, rest.local, rest.fixed, rest.visible), (NOWHERE_ELSE, shift([0.0, 1.0, 3.0]), false, true));
        let half = trigger.state(&controls(0, 1 << 33, 1, [0.5, 0.0]), false);
        let (s, c) = 30f32.to_radians().sin_cos();
        assert_near(&half.model, &[[1.0, 0.0, 0.0, 0.0], [0.0, c, -s, 1.0 - c], [0.0, s, c, -s]]);
        assert!(half.touched && !half.pressed);
        // All the way it goes further than the axis says.
        let full = trigger.state(&controls(1 << 33, 1 << 33, 1, [1.0, 0.0]), false);
        assert_near(&full.local, &[[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, -2.0], [0.0, 1.0, 0.0, 0.0]]);
        assert!(full.pressed);
    }

    #[test]
    fn a_button_goes_in() {
        let button = read_part("b", &json!({ "motion": { "type": "translate", "controller_button": 2, "value_mapping": [0.0, 0.5], "axis": [0.0, -1.0, 0.0] } }));
        assert_eq!((button.buttons(), button.file.clone()), (4, None));
        assert_near(&button.state(&controls(4, 0, 0, [0.0; 2]), false).model, &shift([0.0, -0.5, 0.0]));
        assert_near(&button.state(&controls(8, 0, 0, [0.0; 2]), false).model, &NOWHERE_ELSE);
    }

    #[test]
    fn sticks_always_tilt_and_trackpads_when_pressed() {
        let tilting = |kind: &str, prefix: &str| {
            let mut motion = json!({ "type": kind, "controller_axis": 0, "center": [0.0, 0.0, 1.0], "press_translate": [0.0, -0.25, 0.0] });
            motion[format!("{prefix}_rotation_x")] = json!([90.0, -90.0]);
            motion[format!("{prefix}_rotation_y")] = json!([90.0, -90.0]);
            read_part("part", &json!({ "motion": motion }))
        };
        let left = [[0.0, -1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        let down = |mut place: Place| {
            place[1][3] -= 0.25;
            place
        };
        let (stick, pad) = (tilting("joystick", "joystick"), tilting("trackpad", "press"));
        let (touched, pressed) = (controls(0, 1 << 32, 0, [-1.0, 0.0]), controls(1 << 32, 1 << 32, 0, [-1.0, 0.0]));
        assert_near(&stick.state(&touched, false).model, &left);
        assert_near(&stick.state(&pressed, false).model, &down(left));
        assert_near(&pad.state(&touched, false).model, &NOWHERE_ELSE);
        assert_near(&pad.state(&pressed, false).model, &down(left));
        // Towards the user: the near edge goes down around the middle.
        assert_near(
            &stick.state(&controls(0, 0, 0, [0.0, -1.0]), false).model,
            &[[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, 1.0], [0.0, 1.0, 0.0, 1.0]],
        );
    }

    #[test]
    fn the_mark_of_a_finger_follows_it_on_the_surface() {
        let mark = read_part(
            "touch",
            &json!({
                "motion": { "type": "trackpad", "controller_axis": 0, "rotate_xyz": [90.0, 0.0, 0.0],
                    "touch_translate_x": [-2.0, 2.0], "touch_translate_y": [4.0, -4.0] },
                "visibility": { "default": false, "touch": true, "press": true, "scroll": false }
            }),
        );
        let at = mark.state(&controls(0, 1 << 32, 0, [0.5, -0.5]), false);
        assert_near(&at.model, &shift([1.0, -2.0, 0.0]));
        assert!(at.visible && !mark.state(&Controls::default(), false).visible);
        assert!(!mark.state(&controls(0, 1 << 32, 0, [0.5, -0.5]), true).visible, "the wheel is there instead");
    }

    #[test]
    fn the_middle_of_a_part_is_turned_around_x_then_y_then_z() {
        let part = read_part("tip", &json!({ "component_local": { "origin": [1.0, 2.0, 3.0], "rotate_xyz": [0.0, 90.0, -90.0] } }));
        let state = part.state(&Controls { pressed: u64::MAX, ..Controls::default() }, false);
        assert_near(&state.local, &[[0.0, 1.0, 0.0, 1.0], [0.0, 0.0, -1.0, 2.0], [-1.0, 0.0, 0.0, 3.0]]);
        assert!(state.fixed && state.visible && !state.pressed);
    }

    #[test]
    fn nonsense_is_harmless() {
        let part = read_part("x", &json!({ "filename": "..\\..\\secret.obj", "motion": { "type": "rotate", "controller_axis": 9, "controller_button": 900,
            "axis": [0, 0, 0], "pivot": ["a"] } }));
        assert_eq!((part.buttons(), part.file.clone()), (0, None));
        assert_eq!(part.state(&Controls::default(), true).model, NOWHERE_ELSE);
    }
}
