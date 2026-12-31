//! Which part of the real controller does the job of an input a program
//! asks for, and what it says at the moment.
//!
//! A program that knows a controller by name gets exactly its inputs.  One
//! that knows only another kind gets the nearest thing there is: a touchpad
//! stands in for a stick and a stick for a touchpad, a grip that measures
//! for one that clicks, and the edge of a touchpad for missing buttons.

use openvrx_client::Inputs;
use openvrx_core::components::{ComponentInfo, ComponentKind};
use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::MAX_COMPONENTS;

use super::controllers::Pose;
use super::profiles::Profile;

/// A number beyond which an input counts as pressed, and one below which it
/// is released again.  The gap keeps a finger that rests at the limit from
/// pressing many times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold {
    press: f32,
    release: f32,
}

impl Threshold {
    /// For a trigger, grip or stick that counts as a button.
    pub const PRESS: Self = Self { press: 0.6, release: 0.5 };
    /// For a finger that rests on something that only measures pulling.
    const TOUCH: Self = Self { press: 0.05, release: 0.02 };
    /// For the Index controllers' grip: a hand around it always touches it,
    /// so what counts is how firmly it is squeezed.
    const SQUEEZE: Self = Self { press: 0.2, release: 0.1 };

    /// Whether it is pressed now, if it was pressed before or not.
    pub fn is_pressed(self, value: f32, before: bool) -> bool {
        value >= if before { self.release } else { self.press }
    }
}

/// A part of a touchpad that does the job of a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The lower edge.
    Lower,
    /// The upper edge.
    Upper,
    /// Everything else.
    Rest,
}

impl Zone {
    fn at(x: f32, y: f32) -> Self {
        if y.abs() < 0.4 || x.abs() > y.abs() {
            Self::Rest
        } else if y < 0.0 {
            Self::Lower
        } else {
            Self::Upper
        }
    }
}

/// What to read.  Numbers are places in the device's list of components.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A component as it is.
    Value(usize),
    /// Pressed when a number is large enough.
    Past(usize, Threshold),
    /// The length of a stick's or finger's way from the middle, large enough.
    Deflected(usize, usize, Threshold),
    /// A touchpad that is pressed in one part of it.
    Zone {
        /// Component that says it is pressed.
        click: usize,
        /// Where the finger is.
        x: usize,
        /// Where the finger is.
        y: usize,
        /// The part.
        zone: Zone,
    },
    /// Two numbers.
    Vector(usize, usize),
    /// Any of several.
    Any(Vec<usize>),
    /// A pose on the device.
    Pose(Pose),
    /// A motor; its place in the list of components.
    Motor(usize),
}

/// What a program wants from an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Yes or no.
    Boolean,
    /// A number.
    Number,
    /// Two numbers.
    Vector,
    /// A pose.
    Pose,
    /// To make the user feel something.
    Vibration,
}

/// What an input says.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Reading {
    /// The number, or both; 0 and 1 for no and yes.
    pub value: [f32; 2],
    /// When it last changed, on the shared clock; 0 when unknown.
    pub changed_ns: u64,
}

/// What an input was like when it was read last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    /// It counted as pressed.
    pressed: bool,
    /// The whole touchpad was pressed.
    down: bool,
}

/// Finds the parts of a controller.
pub struct Finder<'a> {
    components: &'a [ComponentInfo],
    left: bool,
    /// The controller the program believes it has.
    profile: &'a Profile,
}

/// What the drivers call the parts.
const TRIGGER: &[&str] = &["trigger", "trigger_sensor"];
const GRIP: &[&str] = &["grip", "squeeze", "grip_sensor"];
const STICK: &[&str] = &["thumbstick", "joystick"];
const PAD: &[&str] = &["trackpad", "touchpad"];
const MENU: &[&str] = &["application_menu", "menu", "options", "create"];

impl<'a> Finder<'a> {
    /// For a device in a hand, and the profile the program uses for it.
    pub fn new(device: &'a DeviceDetail, left: bool, profile: &'a Profile) -> Self {
        let values = device.components.len().min(MAX_COMPONENTS);
        Self { components: &device.components[..values], left, profile }
    }

    /// `/input/<one of names>/<part>`
    fn input(&self, names: &[&str], part: &str) -> Option<usize> {
        names.iter().find_map(|name| {
            let is_it = |path: &str| path.strip_prefix("/input/").and_then(|p| p.strip_prefix(name)).and_then(|p| p.strip_prefix('/')) == Some(part);
            self.components.iter().position(|component| is_it(&component.path))
        })
    }

    /// The names of the lower and upper button of this hand.
    fn button_names(&self, upper: bool) -> &'static [&'static str] {
        match (self.left, upper) {
            (true, false) => &["x", "a", "square"],
            (true, true) => &["y", "b", "triangle"],
            (false, false) => &["a", "x", "cross"],
            (false, true) => &["b", "y", "circle"],
        }
    }

    /// The stick, or the touchpad that stands in for it, or the other way
    /// round: where the finger is.
    fn plane(&self, first: &[&str], second: &[&str]) -> Option<(usize, usize)> {
        [first, second].iter().find_map(|names| Some((self.input(names, "x")?, self.input(names, "y")?)))
    }

    /// Find what does the job of an input of the program's profile.
    /// `component` is empty when the program leaves it to the runtime.
    pub fn find(&self, output: bool, identifier: &str, component: Option<&str>, want: Want) -> Option<Source> {
        if output {
            return self.motor(identifier).filter(|_| want == Want::Vibration);
        }
        if matches!(identifier, "system" | "home") && component != Some("touch") {
            // This button opens the dashboard, so a program can't have it.
            return None;
        }
        let pose = match identifier {
            "grip" => Some(Pose::Grip),
            "aim" => Some(Pose::Aim),
            "grip_surface" | "palm_ext" => Some(Pose::GripSurface),
            _ => None,
        };
        if pose.is_some() || matches!(want, Want::Pose | Want::Vibration) {
            return pose.filter(|_| want == Want::Pose).map(Source::Pose);
        }
        if want == Want::Vector {
            // Only a whole stick or touchpad has two numbers.
            let plane = match identifier {
                _ if component.is_some() => None,
                "thumbstick" => self.plane(STICK, PAD),
                "trackpad" => self.plane(PAD, STICK),
                _ => None,
            };
            return plane.map(|(x, y)| Source::Vector(x, y));
        }
        let parts: &[&str] = match (component, want) {
            (Some(part), _) => &[part],
            (None, Want::Boolean) => &["click", "value", "force", "touch"],
            (None, _) => &["value", "force", "click", "touch"],
        };
        let (part, source) = parts.iter().find_map(|part| Some((*part, self.scalar(identifier, part)?)))?;
        // A number has to be large enough to mean yes.
        Some(match source {
            Source::Value(index) if want == Want::Boolean && self.is_number(index) => {
                Source::Past(index, if identifier == "squeeze" && part == "force" { Threshold::SQUEEZE } else { Threshold::PRESS })
            }
            source => source,
        })
    }

    fn is_number(&self, index: usize) -> bool {
        matches!(self.components[index].kind, ComponentKind::ScalarOneSided | ComponentKind::ScalarTwoSided)
    }

    fn motor(&self, identifier: &str) -> Option<Source> {
        let position = |path: String| self.components.iter().position(|component| component.path == path);
        if identifier == "haptic" {
            let any = || self.components.iter().position(|component| component.kind == ComponentKind::Haptic);
            return position("/output/haptic".into()).or_else(any).map(Source::Motor);
        }
        position(format!("/output/{identifier}")).map(Source::Motor)
    }

    /// A number or a button.
    fn scalar(&self, identifier: &str, part: &str) -> Option<Source> {
        let has_stick = self.input(STICK, "x").is_some();
        match identifier {
            "trigger" => self.analog(TRIGGER, part),
            // A click of a controller that has only one button for it.
            "select" => self.analog(TRIGGER, part),
            "squeeze" => self.analog(GRIP, part),
            "thumbstick" => self.on_plane(STICK, part).or_else(|| match part {
                // The edges of the touchpad are the buttons.
                "click" => self.zone(Zone::Rest),
                _ => self.on_plane(PAD, part),
            }),
            "trackpad" => self.on_plane(PAD, part).or_else(|| self.on_plane(STICK, part)),
            "a" | "x" => self.button(false, part, has_stick),
            "b" | "y" => self.button(true, part, has_stick),
            "menu" | "back" => self.menu(part),
            "thumbrest" => self.input(&["thumbrest"], part).map(Source::Value).or_else(|| match part {
                "touch" => self.input(PAD, "touch").filter(|_| has_stick).map(Source::Value),
                _ => None,
            }),
            "thumb_resting_surfaces" => {
                let touch = |names| self.input(names, "touch");
                let buttons = [self.button_names(false), self.button_names(true)];
                let touched = [touch(STICK), touch(PAD), touch(&["thumbrest"]), touch(buttons[0]), touch(buttons[1])];
                let touched: Vec<usize> = touched.into_iter().flatten().collect();
                (!touched.is_empty()).then_some(Source::Any(touched))
            }
            "shoulder" => self.input(&["shoulder", "bumper"], part).map(Source::Value),
            other => self.input(&[other], part).map(Source::Value),
        }
    }

    /// A trigger or a grip.
    fn analog(&self, names: &[&str], part: &str) -> Option<Source> {
        let value = self.input(names, "value");
        let is_grip = names == GRIP;
        let exact = self.input(names, part).map(Source::Value);
        match part {
            "click" => exact.or_else(|| match self.input(names, "force") {
                Some(force) if is_grip => Some(Source::Past(force, Threshold::SQUEEZE)),
                _ => value.map(|value| Source::Past(value, Threshold::PRESS)),
            }),
            "value" => exact.or_else(|| self.input(names, "force").or_else(|| self.input(names, "click")).map(Source::Value)),
            "force" => exact.or_else(|| value.or_else(|| self.input(names, "click")).map(Source::Value)),
            "touch" | "proximity" => {
                let touch = exact.or_else(|| self.input(names, "touch").map(Source::Value));
                touch.or_else(|| match value {
                    Some(value) => Some(Source::Past(value, Threshold::TOUCH)),
                    None => self.input(names, "click").map(Source::Value),
                })
            }
            _ => exact,
        }
    }

    /// A component of a stick or touchpad.  Vive trackers have one that can
    /// only be pressed: a contact for what is plugged into them.
    fn on_plane(&self, names: &[&str], part: &str) -> Option<Source> {
        let plane = || Some((self.input(names, "x")?, self.input(names, "y")?));
        let exact = self.input(names, part).map(Source::Value);
        match part {
            "x" | "y" => exact.filter(|_| plane().is_some()),
            "click" => exact.or_else(|| self.input(names, "force").map(|force| Source::Past(force, Threshold::PRESS))),
            "touch" => exact.or_else(|| plane().map(|(x, y)| Source::Deflected(x, y, Threshold::TOUCH))),
            "force" => exact.or_else(|| self.input(names, "click").map(Source::Value)),
            _ => None,
        }
    }

    /// A part of the touchpad as a button.
    fn zone(&self, zone: Zone) -> Option<Source> {
        let (x, y) = (self.input(PAD, "x")?, self.input(PAD, "y")?);
        Some(Source::Zone { click: self.input(PAD, "click")?, x, y, zone })
    }

    /// One of the two buttons next to the stick.
    fn button(&self, upper: bool, part: &str, has_stick: bool) -> Option<Source> {
        let names = self.button_names(upper);
        let exact = self.input(names, part).map(Source::Value);
        if exact.is_some() || part == "touch" {
            return exact;
        }
        let zone = self.zone(if upper { Zone::Upper } else { Zone::Lower });
        // The right hand's menu button has nothing else to do: the profiles
        // with these buttons have one on the left only.
        if upper && !self.left && !has_stick {
            return self.input(MENU, part).map(Source::Value).or(zone);
        }
        zone
    }

    /// The menu button, or something the program has no other use for.
    fn menu(&self, part: &str) -> Option<Source> {
        let exact = self.input(MENU, part);
        let has_buttons = self.profile.has("b") || self.profile.has("y");
        let upper = || self.input(self.button_names(true), part).filter(|_| !has_buttons);
        if let Some(button) = exact.or_else(upper) {
            return Some(Source::Value(button));
        }
        let has_both = self.input(STICK, "x").is_some() && self.input(PAD, "x").is_some();
        if has_both && !self.profile.has("trackpad") {
            return self.on_plane(PAD, part);
        }
        // Drivers for Oculus controllers call the left one's menu button
        // "system".  It opens the dashboard too, but it's the only one.
        self.input(&["system"], part).filter(|_| self.left).map(Source::Value)
    }
}

/// The value of a component and when it changed.
fn component(inputs: &Inputs, index: usize) -> (f32, u64) {
    let input = inputs.get(index).unwrap_or_default();
    (if input.value.is_finite() { input.value } else { 0.0 }, input.changed_ns)
}

impl Source {
    /// The component that comes closest to being what is used.
    pub fn component(&self) -> Option<usize> {
        match self {
            Self::Value(index) | Self::Past(index, _) | Self::Motor(index) => Some(*index),
            Self::Deflected(x, _, _) | Self::Vector(x, _) => Some(*x),
            Self::Zone { click, .. } => Some(*click),
            Self::Any(_) | Self::Pose(_) => None,
        }
    }

    /// What it says.  `memory` belongs to this source and to one reader.
    pub fn read(&self, inputs: &Inputs, memory: &mut Memory) -> Reading {
        let button = |is: bool, changed_ns: u64| Reading { value: [f32::from(u8::from(is)), 0.0], changed_ns };
        match self {
            Self::Value(index) => {
                let (value, changed_ns) = component(inputs, *index);
                Reading { value: [value, 0.0], changed_ns }
            }
            Self::Past(index, threshold) => {
                let (value, changed_ns) = component(inputs, *index);
                memory.pressed = threshold.is_pressed(value, memory.pressed);
                button(memory.pressed, changed_ns)
            }
            Self::Deflected(x, y, threshold) => {
                let ((x, x_changed), (y, y_changed)) = (component(inputs, *x), component(inputs, *y));
                memory.pressed = threshold.is_pressed(x.hypot(y), memory.pressed);
                button(memory.pressed, x_changed.max(y_changed))
            }
            Self::Zone { click, x, y, zone } => {
                let (click, changed_ns) = component(inputs, *click);
                let down = click > 0.5;
                // A press belongs to where it began, even if the finger
                // slides on.
                if !down {
                    memory.pressed = false;
                } else if !memory.down {
                    memory.pressed = Zone::at(component(inputs, *x).0, component(inputs, *y).0) == *zone;
                }
                memory.down = down;
                button(memory.pressed, changed_ns)
            }
            Self::Vector(x, y) => {
                let ((x, x_changed), (y, y_changed)) = (component(inputs, *x), component(inputs, *y));
                Reading { value: [x, y], changed_ns: x_changed.max(y_changed) }
            }
            Self::Any(indices) => {
                let all = indices.iter().map(|index| component(inputs, *index));
                let (value, changed) = all.fold((0.0f32, 0), |(value, at), (v, t)| (value.max(v), at.max(t)));
                button(value > 0.5, changed)
            }
            Self::Pose(_) | Self::Motor(_) => Reading::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use openvrx_ipc::session::AppKind;
    use openvrx_ipc::shared::{component_bit, DeviceBlock};

    use super::super::profiles::PROFILES;
    use super::*;

    fn device(paths: &[&str]) -> DeviceDetail {
        let kind = |path: &str| match path.rsplit('/').next() {
            Some("click" | "touch") => ComponentKind::Boolean,
            Some("haptic") => ComponentKind::Haptic,
            _ => ComponentKind::ScalarTwoSided,
        };
        let components = paths.iter().map(|path| ComponentInfo { path: (*path).into(), kind: kind(path) }).collect();
        DeviceDetail { index: 1, property_generation: 0, properties: Default::default(), components }
    }

    const INDEX: &[&str] = &[
        "/input/trigger/click",
        "/input/trigger/value",
        "/input/trackpad/x",
        "/input/trackpad/y",
        "/input/trackpad/force",
        "/input/grip/force",
        "/input/grip/value",
        "/input/thumbstick/x",
        "/input/thumbstick/y",
        "/input/a/click",
        "/input/b/click",
        "/output/haptic",
    ];
    const VIVE: &[&str] = &[
        "/input/trigger/click",
        "/input/trigger/value",
        "/input/trackpad/x",
        "/input/trackpad/y",
        "/input/trackpad/click",
        "/input/trackpad/touch",
        "/input/grip/click",
        "/input/application_menu/click",
    ];
    const TOUCH: &[&str] = &[
        "/input/joystick/x",
        "/input/joystick/y",
        "/input/joystick/click",
        "/input/trigger/value",
        "/input/grip/value",
        "/input/x/click",
        "/input/y/click",
        "/input/system/click",
    ];

    fn profile(name: &str) -> &'static Profile {
        PROFILES.iter().find(|profile| profile.name == name).unwrap()
    }

    const AS_INDEX: &str = "valve/index_controller";
    const AS_VIVE: &str = "htc/vive_controller";
    const AS_TOUCH: &str = "oculus/touch_controller";
    const AS_SIMPLE: &str = "khr/simple_controller";

    /// What does the job of `path` on a controller with the components
    /// `paths` when the program believes it is another one.
    fn find(paths: &[&str], left: bool, name: &str, path: &str, want: Want) -> Option<Source> {
        let device = device(paths);
        let (identifier, component) = path.split_once('/').map_or((path, None), |(i, c)| (i, Some(c)));
        Finder::new(&device, left, profile(name)).find(false, identifier, component, want)
    }

    #[test]
    fn a_known_controller_gives_exactly_what_is_asked_for() {
        use Want::*;
        assert_eq!(find(INDEX, true, AS_INDEX, "trigger/click", Boolean), Some(Source::Value(0)));
        assert_eq!(find(INDEX, true, AS_INDEX, "trigger/value", Number), Some(Source::Value(1)));
        assert_eq!(find(INDEX, true, AS_INDEX, "squeeze/force", Number), Some(Source::Value(5)));
        assert_eq!(find(INDEX, true, AS_INDEX, "a/click", Boolean), Some(Source::Value(9)));
        assert_eq!(find(INDEX, true, AS_INDEX, "thumbstick", Vector), Some(Source::Vector(7, 8)));
        assert_eq!(find(VIVE, false, AS_VIVE, "menu/click", Boolean), Some(Source::Value(7)));
        assert_eq!(find(INDEX, true, AS_INDEX, "aim/pose", Pose), Some(Source::Pose(super::Pose::Aim)));
        let device = device(INDEX);
        assert_eq!(Finder::new(&device, true, profile(AS_INDEX)).find(true, "haptic", None, Vibration), Some(Source::Motor(11)));
    }

    #[test]
    fn without_a_component_the_runtime_chooses_one_that_fits() {
        assert_eq!(find(INDEX, true, AS_INDEX, "trigger", Want::Boolean), Some(Source::Value(0)));
        assert_eq!(find(INDEX, true, AS_INDEX, "trigger", Want::Number), Some(Source::Value(1)));
        assert_eq!(find(TOUCH, true, AS_TOUCH, "squeeze", Want::Boolean), Some(Source::Past(4, Threshold::PRESS)));
        assert_eq!(find(INDEX, true, AS_INDEX, "thumbstick/x", Want::Vector), None, "one number isn't two");
        assert_eq!(find(INDEX, true, AS_INDEX, "trigger/value", Want::Boolean), Some(Source::Past(1, Threshold::PRESS)));
        assert_eq!(find(INDEX, true, AS_INDEX, "squeeze/force", Want::Boolean), Some(Source::Past(5, Threshold::SQUEEZE)));
        assert_eq!(find(INDEX, true, AS_INDEX, "trigger", Want::Pose), None);
    }

    #[test]
    fn one_kind_of_controller_stands_in_for_another() {
        use Want::*;
        // A Vive program with Touch controllers: the stick is the touchpad.
        assert_eq!(find(TOUCH, true, AS_VIVE, "trackpad", Vector), Some(Source::Vector(0, 1)));
        assert_eq!(find(TOUCH, true, AS_VIVE, "trackpad/click", Boolean), Some(Source::Value(2)));
        assert_eq!(find(TOUCH, true, AS_VIVE, "trackpad/touch", Boolean), Some(Source::Deflected(0, 1, Threshold::TOUCH)));
        assert_eq!(find(TOUCH, true, AS_VIVE, "squeeze/click", Boolean), Some(Source::Past(4, Threshold::PRESS)));
        assert_eq!(find(TOUCH, true, AS_VIVE, "menu/click", Boolean), Some(Source::Value(6)), "the upper button");
        // A Touch program with Vive controllers.
        assert_eq!(find(VIVE, true, AS_TOUCH, "thumbstick", Vector), Some(Source::Vector(2, 3)));
        let zone = |zone| Some(Source::Zone { click: 4, x: 2, y: 3, zone });
        assert_eq!(find(VIVE, true, AS_TOUCH, "x/click", Boolean), zone(Zone::Lower));
        assert_eq!(find(VIVE, true, AS_TOUCH, "y/click", Boolean), zone(Zone::Upper));
        assert_eq!(find(VIVE, true, AS_TOUCH, "thumbstick/click", Boolean), zone(Zone::Rest));
        assert_eq!(find(VIVE, false, AS_TOUCH, "b/click", Boolean), Some(Source::Value(7)), "it has no menu button to be");
        assert_eq!(find(VIVE, true, AS_TOUCH, "menu/click", Boolean), Some(Source::Value(7)));
        // A Touch program with Index controllers.
        assert_eq!(find(INDEX, true, AS_TOUCH, "x/click", Boolean), Some(Source::Value(9)));
        assert_eq!(find(INDEX, true, AS_VIVE, "squeeze/click", Boolean), Some(Source::Past(5, Threshold::SQUEEZE)));
        assert_eq!(find(INDEX, true, AS_VIVE, "trackpad/click", Boolean), Some(Source::Past(4, Threshold::PRESS)));
        // khr/simple_controller
        assert_eq!(find(TOUCH, false, AS_SIMPLE, "select/click", Boolean), Some(Source::Past(3, Threshold::PRESS)));
        assert_eq!(find(&["/input/system/click"], true, AS_TOUCH, "trigger/value", Number), None);
    }

    #[test]
    fn a_missing_menu_button_is_one_that_has_nothing_else_to_do() {
        let menu = |paths, left, name| find(paths, left, name, "menu/click", Want::Boolean);
        assert_eq!(menu(INDEX, true, AS_SIMPLE), Some(Source::Value(10)), "b");
        assert_eq!(menu(INDEX, true, AS_TOUCH), Some(Source::Past(4, Threshold::PRESS)), "the touchpad");
        // The left Touch controller's, which its driver calls "system".
        assert_eq!(menu(TOUCH, true, AS_TOUCH), Some(Source::Value(7)));
        assert_eq!(menu(TOUCH, false, AS_TOUCH), None);
    }

    #[test]
    fn a_touchpad_may_be_nothing_but_a_button() {
        let on_tracker = |path, want| find(&["/input/trackpad/click"], true, "htc/vive_tracker_htcx", path, want);
        assert_eq!(on_tracker("trackpad/click", Want::Boolean), Some(Source::Value(0)));
        assert_eq!(on_tracker("trackpad", Want::Boolean), Some(Source::Value(0)));
        for path in ["trackpad/x", "trackpad/y", "trackpad/touch"] {
            assert_eq!(on_tracker(path, Want::Number), None, "{path}");
        }
        assert_eq!(on_tracker("trackpad", Want::Vector), None);
        // One direction alone is no touchpad to point with.
        assert_eq!(find(&["/input/trackpad/y"], true, AS_VIVE, "trackpad/y", Want::Number), None);
    }

    #[test]
    fn the_button_of_the_dashboard_belongs_to_the_dashboard() {
        let paths = ["/input/system/click", "/input/system/touch"];
        assert_eq!(find(&paths, true, AS_INDEX, "system/click", Want::Boolean), None);
        assert_eq!(find(&paths, true, AS_INDEX, "system", Want::Boolean), None);
        assert_eq!(find(&paths, true, AS_INDEX, "system/touch", Want::Boolean), Some(Source::Value(1)));
    }

    fn with_block(check: impl FnOnce(&DeviceBlock, &dyn Fn(usize, f32, u64))) {
        // SAFETY: the block consists of atomic numbers and arrays of plain
        // ones, for which zeros are valid.
        let block: Box<DeviceBlock> = unsafe { Box::new_zeroed().assume_init() };
        let set = |index: usize, value: f32, at: u64| {
            block.components[index].value.store(value.to_bits(), Ordering::Release);
            block.components[index].changed_ns.store(at, Ordering::Release);
        };
        check(&block, &set);
    }

    #[test]
    fn a_trigger_at_the_limit_doesnt_flicker() {
        with_block(|block, set| {
            let (inputs, source) = (Inputs::new(block, AppKind::Scene), Source::Past(0, Threshold::PRESS));
            let mut memory = Memory::default();
            let mut read = |value, at| {
                set(0, value, at);
                source.read(&inputs, &mut memory).value[0]
            };
            assert_eq!([read(0.55, 1), read(0.61, 2), read(0.55, 3), read(0.61, 4), read(0.45, 5), read(0.55, 6)], [0.0, 1.0, 1.0, 1.0, 0.0, 0.0]);
            assert_eq!(source.read(&inputs, &mut memory).changed_ns, 6);
            set(0, f32::NAN, 7);
            assert_eq!(source.read(&inputs, &mut memory).value, [0.0; 2]);
        });
    }

    /// Whatever is made from a component lets go when the dashboard takes it.
    #[test]
    fn nothing_is_pressed_with_what_the_dashboard_took() {
        with_block(|block, set| {
            (0..5).for_each(|component| set(component, 0.9, 100));
            let sources = [
                Source::Value(0),
                Source::Past(0, Threshold::PRESS),
                Source::Deflected(1, 2, Threshold::TOUCH),
                Source::Zone { click: 0, x: 1, y: 2, zone: Zone::at(0.9, 0.9) },
                Source::Vector(1, 2),
                Source::Any(vec![0, 1]),
            ];
            let mut memories = [Memory::default(); 6];
            let mut read = |taken: u64| {
                block.taken.store(taken, Ordering::Release);
                let inputs = Inputs::new(block, AppKind::Scene);
                std::array::from_fn::<_, 6, _>(|i| sources[i].read(&inputs, &mut memories[i]))
            };
            let pressed = read(0);
            assert!(pressed.iter().all(|reading| reading.value[0] > 0.5 && reading.changed_ns == 100), "{pressed:?}");
            let all = component_bit(0) | component_bit(1) | component_bit(2);
            assert_eq!(read(all), [Reading::default(); 6], "at rest, and nothing says when it changed");
            assert_eq!(read(component_bit(3) | component_bit(4)), pressed, "others are nobody's business");
            // The rest of a part goes on.
            assert_eq!(read(component_bit(1))[4], Reading { value: [0.0, 0.9], changed_ns: 100 });
        });
    }

    #[test]
    fn a_press_on_the_touchpad_belongs_to_where_it_began() {
        with_block(|block, set| {
            let inputs = Inputs::new(block, AppKind::Scene);
            let of = |zone| Source::Zone { click: 0, x: 1, y: 2, zone };
            let (mut lower, mut rest) = (Memory::default(), Memory::default());
            let mut read = |click: f32, x: f32, y: f32| {
                set(0, click, 1);
                set(1, x, 1);
                set(2, y, 1);
                (of(Zone::Lower).read(&inputs, &mut lower).value[0], of(Zone::Rest).read(&inputs, &mut rest).value[0])
            };
            assert_eq!(read(0.0, 0.0, -0.9), (0.0, 0.0));
            assert_eq!(read(1.0, 0.0, -0.9), (1.0, 0.0));
            assert_eq!(read(1.0, 0.0, 0.0), (1.0, 0.0), "the finger slides");
            assert_eq!(read(0.0, 0.0, 0.0), (0.0, 0.0));
            assert_eq!(read(1.0, 0.9, -0.5), (0.0, 1.0));
        });
        assert_eq!(
            [Zone::at(0.0, 0.0), Zone::at(0.1, 0.8), Zone::at(-0.2, -0.5), Zone::at(0.9, 0.5)],
            [Zone::Rest, Zone::Upper, Zone::Lower, Zone::Rest]
        );
    }
}
