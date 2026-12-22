//! Buttons and axes for programs that know no actions.
//!
//! OpenVR once numbered buttons and axes the way the first Vive controller
//! has them.  Newer controllers are squeezed into that; which of their parts
//! is which number is a fact that old programs rely on, taken from what
//! SteamVR's own bindings for them do.

use openvrx_core::components::ComponentInfo;

use crate::binding::{Mode, Parameters};
use crate::modes::Evaluator;
use crate::parts::{resolve, Part, Reading};

/// `EVRButtonId`.
mod button {
    pub const SYSTEM: u32 = 0;
    pub const MENU: u32 = 1;
    pub const GRIP: u32 = 2;
    pub const A: u32 = 7;
    /// The axes follow one another.
    pub const AXIS_0: u32 = 32;
}

/// The old state of a controller.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OldButtons {
    /// One bit per button.
    pub pressed: u64,
    /// The same for touching.
    pub touched: u64,
    /// The axes.
    pub axes: [[f32; 2]; 5],
}

/// What a part does.
#[derive(Debug, Clone, Copy)]
enum Job {
    Press(u32),
    Touch(u32),
    Axis(usize),
}

/// What can be done with a part, and what that is for old programs.
type Jobs = Vec<(&'static str, Job)>;

/// A controller for old programs.
#[derive(Debug)]
pub struct OldDevice {
    parts: Vec<(Part, Evaluator, Jobs)>,
}

impl OldDevice {
    /// For a kind of controller and what it has.  `None` for devices without
    /// any buttons.
    pub fn new(controller_type: &str, components: &[ComponentInfo]) -> Option<Self> {
        let mut device = Self { parts: Vec::new() };
        let whole = |button: u32| vec![("click", Job::Press(button)), ("touch", Job::Touch(button))];
        let axis = |axis: u32, value: &'static str| {
            let mut jobs = whole(button::AXIS_0 + axis);
            jobs.push((value, Job::Axis(axis as usize)));
            jobs
        };
        let mut add = |name: &'static str, parameters: &[(&str, &str)], jobs: Jobs| {
            let Some((name, part)) = resolve(components, name, false, &[]) else { return false };
            device.parts.push((part, Evaluator::new(Mode::Button, &Parameters::from_pairs(parameters), &name), jobs));
            true
        };
        add("/input/system", &[], vec![("click", Job::Press(button::SYSTEM))]);
        add("/input/application_menu", &[], whole(button::MENU));
        if controller_type.starts_with("knuckles") {
            add("/input/a", &[], whole(button::GRIP));
            add("/input/b", &[], whole(button::MENU));
            let limits = [
                ("click_activate_threshold", "0.55"),
                ("click_deactivate_threshold", "0.5"),
                ("touch_activate_threshold", "0.1"),
                ("touch_deactivate_threshold", "0.05"),
            ];
            add("/input/trigger", &limits, axis(1, "pull"));
            add("/input/trackpad", &[], axis(0, "position"));
            add("/input/thumbstick", &[], axis(0, "position"));
            let pushed = [("force_input", "position"), ("click_activate_threshold", "0.8"), ("click_deactivate_threshold", "0.7")];
            add("/input/thumbstick", &pushed, vec![("click", Job::Press(button::AXIS_0))]);
            let firmly = [("force_input", "force"), ("click_activate_threshold", "0.8")];
            add("/input/grip", &firmly, whole(button::GRIP));
        } else {
            for lower in ["/input/a", "/input/x", "/input/primary"] {
                add(lower, &[], whole(button::A));
            }
            for upper in ["/input/b", "/input/y", "/input/secondary"] {
                add(upper, &[], whole(button::MENU));
            }
            add("/input/trigger", &[], axis(1, "pull"));
            let has_pad = add("/input/trackpad", &[], axis(0, "position"));
            let has_stick = add("/input/joystick", &[], axis(if has_pad { 2 } else { 0 }, "position"));
            let measures = resolve(components, "/input/grip", false, &[]).is_some_and(|(_, grip)| grip.value.or(grip.force).is_some());
            add("/input/grip", &[], whole(button::GRIP));
            if measures && !(has_pad && has_stick) {
                add("/input/grip", &[], axis(2, "pull"));
            }
        }
        (!device.parts.is_empty()).then_some(device)
    }

    /// What the controller is like now.
    pub fn update(&mut self, readings: &[Reading], now_ns: u64) -> OldButtons {
        let mut buttons = OldButtons::default();
        for (part, evaluator, jobs) in &mut self.parts {
            let sample = part.sample(readings);
            evaluator.update(&sample, now_ns, true);
            for (input, job) in jobs {
                let Some([x, y, _]) = evaluator.output(input, &sample) else { continue };
                let bit = |button: u32| if x > 0.5 { 1u64 << button } else { 0 };
                match *job {
                    Job::Press(button) => buttons.pressed |= bit(button),
                    Job::Touch(button) => buttons.touched |= bit(button),
                    // Two parts can have the same axis; the one that is used counts.
                    Job::Axis(axis) if x.hypot(y) > buttons.axes[axis][0].hypot(buttons.axes[axis][1]) => buttons.axes[axis] = [x, y],
                    Job::Axis(_) => {}
                }
            }
        }
        buttons
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::components;

    /// The old state of a controller with these parts and values.
    fn old(controller_type: &str, parts: &[(&str, f32)]) -> OldButtons {
        let names: Vec<&str> = parts.iter().map(|(name, _)| *name).collect();
        let readings: Vec<Reading> = parts.iter().map(|(_, value)| Reading { value: *value, active: true, changed_ns: 0 }).collect();
        OldDevice::new(controller_type, &components(&names)).unwrap().update(&readings, 1)
    }

    fn bits(buttons: &[u32]) -> u64 {
        buttons.iter().fold(0, |all, button| all | 1 << button)
    }

    #[test]
    fn the_first_vive_controller_is_the_model_for_all() {
        let parts = [
            ("/input/application_menu/click", 1.0),
            ("/input/grip/click", 1.0),
            ("/input/trackpad/x", 0.5),
            ("/input/trackpad/y", -0.5),
            ("/input/trackpad/touch", 1.0),
            ("/input/trackpad/click", 0.0),
            ("/input/trigger/value", 0.9),
            ("/input/trigger/click", 0.0),
        ];
        let state = old("vive_controller", &parts);
        assert_eq!(state.pressed, bits(&[1, 2]), "the trigger has its own switch");
        assert_eq!(state.touched, bits(&[1, 2, 32, 33]));
        assert_eq!(state.axes[..2], [[0.5, -0.5], [0.9, 0.0]]);
    }

    #[test]
    fn touch_controllers_have_a_stick_where_the_pad_was() {
        let parts = [
            ("/input/joystick/x", 1.0),
            ("/input/joystick/y", 0.0),
            ("/input/x/click", 1.0),
            ("/input/y/click", 0.0),
            ("/input/y/touch", 1.0),
            ("/input/grip/value", 0.75),
        ];
        let state = old("oculus_touch", &parts);
        // A stick without a switch counts as pressed when it is pushed.
        assert_eq!(state.pressed & !bits(&[32]), bits(&[2, 7, 34]));
        assert_eq!(state.touched & bits(&[1, 32]), bits(&[1, 32]));
        assert_eq!((state.axes[0], state.axes[2]), ([1.0, 0.0], [0.75, 0.0]));
        // With both, the pad keeps its number.
        let both = [("/input/joystick/x", 1.0), ("/input/joystick/y", 0.0), ("/input/trackpad/x", 0.0), ("/input/trackpad/y", 0.25)];
        let state = old("holographic_controller", &both);
        assert_eq!((state.axes[0], state.axes[2]), ([0.0, 0.25], [1.0, 0.0]));
    }

    #[test]
    fn index_controllers_have_two_things_on_one_axis() {
        let parts = [
            ("/input/thumbstick/x", 0.0),
            ("/input/thumbstick/y", 0.9),
            ("/input/thumbstick/click", 0.0),
            ("/input/trackpad/x", 0.1),
            ("/input/trackpad/y", 0.1),
            ("/input/trackpad/force", 0.0),
            ("/input/trigger/value", 0.56),
            ("/input/trigger/click", 0.0),
            ("/input/grip/force", 0.5),
            ("/input/grip/value", 1.0),
            ("/input/b/click", 1.0),
        ];
        let state = old("knuckles", &parts);
        assert_eq!(state.pressed, bits(&[1, 32, 33]), "a stick that is pushed far counts as pressed; the grip isn't squeezed enough");
        assert_eq!(state.axes[..2], [[0.0, 0.9], [0.56, 0.0]]);
        assert!(OldDevice::new("rift", &components(&["/input/nose", "/pose/raw"])).is_none());
    }
}
