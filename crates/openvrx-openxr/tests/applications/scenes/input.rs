//! What the user does with the controllers reaches the program, whatever
//! controllers they are and whichever the program was written for.

use openvrx_openxr::sys::*;

use crate::app::{App, Wants, NEW};
use crate::host::{play, Setup};
use crate::painter::Drawing;
use crate::world::World;

/// A controller, a profile a program knows, and what has to do what.
///
/// `trigger/click` means that the program's input of this name is the
/// device's of the same name.  `squeeze/click=grip/value` means that the
/// device calls it something else, and `system/click=-` that nothing on the
/// device does it, so that the program is told that it isn't there.
struct Case {
    device: &'static str,
    profile: &'static str,
    both: &'static str,
    /// More of what is on both sides.
    also: &'static str,
    left: &'static str,
    right: &'static str,
}

const fn case(device: &'static str, profile: &'static str, both: &'static str, left: &'static str, right: &'static str) -> Case {
    Case { device, profile, both, also: "", left, right }
}

impl Case {
    const fn also(self, also: &'static str) -> Self {
        Self { also, ..self }
    }
}

/// What every Oculus Touch controller has (both, left, right).
const TOUCH: [&str; 3] = [
    "squeeze/value=grip/value trigger/value trigger/touch thumbstick/x=joystick/x thumbstick/y=joystick/y \
     thumbstick/click=joystick/click thumbstick/touch=joystick/touch thumbrest/touch",
    "x/click x/touch y/click y/touch menu/click=system/click",
    "a/click a/touch b/click b/touch system/click=-",
];

/// What the newer profiles say about fingers that are near.
const NEAR: &str = "trigger/proximity=trigger/touch thumb_resting_surfaces/proximity=joystick/touch";

/// The same, and what only the Touch Pro controllers have.
const PRO: &str = "trigger/proximity=trigger/touch thumb_resting_surfaces/proximity=joystick/touch trigger_curl/value=- \
                   trigger_slide/value=- thumbrest/force=- stylus_fb/force=- stylus/force=-";

/// The same for the Touch Plus controllers.
const PLUS: &str = "trigger/proximity=trigger/touch thumb_resting_surfaces/proximity=joystick/touch trigger/force=trigger/value \
                    trigger_curl/value=- trigger_slide/value=-";

const PICO: [&str; 3] = [
    "squeeze/value=grip/value squeeze/click=grip/value trigger/value trigger/click=trigger/value trigger/touch system/click=- \
     thumbstick/x=joystick/x thumbstick/y=joystick/y thumbstick/click=joystick/click thumbstick/touch=joystick/touch",
    "x/click x/touch y/click y/touch menu/click=application_menu/click",
    "a/click a/touch b/click b/touch",
];

/// Controllers of Windows Mixed Reality.
const MOTION: &str = "menu/click=application_menu/click squeeze/click=grip/click trigger/value thumbstick/x=joystick/x \
                      thumbstick/y=joystick/y thumbstick/click=joystick/click trackpad/x trackpad/y trackpad/click trackpad/touch";

/// Controllers and the profiles that were made for them.
const OWN: &[Case] = &[
    case(
        "knuckles",
        "valve/index_controller",
        "a/click a/touch b/click b/touch squeeze/value=grip/value squeeze/force=grip/force trigger/click trigger/value trigger/touch \
         thumbstick/x thumbstick/y thumbstick/click thumbstick/touch trackpad/x trackpad/y trackpad/force trackpad/touch \
         system/touch system/click=-",
        "",
        "",
    ),
    case(
        "vive_controller",
        "htc/vive_controller",
        "squeeze/click=grip/click menu/click=application_menu/click trigger/click trigger/value trackpad/x trackpad/y trackpad/click \
         trackpad/touch system/click=-",
        "",
        "",
    ),
    case("oculus_touch", "oculus/touch_controller", TOUCH[0], TOUCH[1], TOUCH[2]),
    case("oculus_touch", "meta/touch_controller_rift_cv1", TOUCH[0], TOUCH[1], TOUCH[2]).also(NEAR),
    case("oculus_touch", "meta/touch_controller_quest_1_rift_s", TOUCH[0], TOUCH[1], TOUCH[2]).also(NEAR),
    case("oculus_touch", "meta/touch_controller_quest_2", TOUCH[0], TOUCH[1], TOUCH[2]).also(NEAR),
    case("oculus_touch", "meta/touch_pro_controller", TOUCH[0], TOUCH[1], TOUCH[2]).also(PRO),
    case("oculus_touch", "facebook/touch_controller_pro", TOUCH[0], TOUCH[1], TOUCH[2]).also(PRO),
    case("oculus_touch", "meta/touch_plus_controller", TOUCH[0], TOUCH[1], TOUCH[2]).also(PLUS),
    case("oculus_touch", "meta/touch_controller_plus", TOUCH[0], TOUCH[1], TOUCH[2]).also(PLUS),
    case("pico_controller", "bytedance/pico4_controller", PICO[0], PICO[1], PICO[2]),
    case("pico_controller", "bytedance/pico_neo3_controller", PICO[0], PICO[1], "a/click a/touch b/click b/touch menu/click=-"),
    case("holographic_controller", "microsoft/motion_controller", MOTION, "", ""),
    case("holographic_controller", "samsung/odyssey_controller", MOTION, "", ""),
    case(
        "hpmotioncontroller",
        "hp/mixed_reality_controller",
        "menu/click=application_menu/click squeeze/value=grip/value trigger/value thumbstick/x=joystick/x thumbstick/y=joystick/y \
         thumbstick/click=joystick/click",
        "x/click y/click",
        "a/click b/click",
    ),
    case(
        "vive_cosmos_controller",
        "htc/vive_cosmos_controller",
        "shoulder/click=bumper/click squeeze/click=grip/click trigger/click trigger/value thumbstick/x=joystick/x \
         thumbstick/y=joystick/y thumbstick/click=joystick/click thumbstick/touch=joystick/touch",
        "x/click y/click menu/click=application_menu/click",
        "a/click b/click system/click=-",
    ),
    case(
        "vive_focus3_controller",
        "htc/vive_focus3_controller",
        "squeeze/click=grip/click squeeze/touch=grip/touch squeeze/value=grip/value trigger/click trigger/touch trigger/value \
         thumbstick/x=joystick/x thumbstick/y=joystick/y thumbstick/click=joystick/click thumbstick/touch=joystick/touch thumbrest/touch",
        "x/click y/click menu/click=application_menu/click",
        "a/click b/click system/click=-",
    ),
];

/// Controllers that the program has never heard of.
const OTHERS: &[Case] = &[
    case(
        "playstation_vr2_sense",
        "oculus/touch_controller",
        "squeeze/value=grip_sensor/value trigger/value=trigger_sensor/value trigger/touch=trigger_sensor/touch thumbstick/x=joystick/x \
         thumbstick/y=joystick/y thumbstick/click=joystick/click thumbstick/touch=joystick/touch",
        "x/click=square/click y/click=triangle/click menu/click=create/click",
        "a/click=cross/click b/click=circle/click",
    ),
    case(
        "new_controller",
        "oculus/touch_controller",
        "squeeze/value=grip/value trigger/value thumbstick/x thumbstick/y thumbstick/click",
        "x/click y/click menu/click",
        "a/click b/click",
    ),
    case("old_controller", "htc/vive_controller", "squeeze/click=grip/click trigger/click trackpad/x trackpad/y trackpad/click", "", ""),
    case(
        "pico_controller",
        "bytedance/pico_g3_controller",
        "trigger/value trigger/click=trigger/value thumbstick/x=joystick/x thumbstick/y=joystick/y thumbstick/click=joystick/click",
        "menu/click=application_menu/click",
        "menu/click=b/click",
    ),
    case(
        "vive_controller",
        "ml/ml2_controller",
        "menu/click=application_menu/click trigger/click trigger/value trackpad/x trackpad/y trackpad/click trackpad/touch \
         trackpad/force=trackpad/click home/click=- shoulder/click=-",
        "",
        "",
    ),
    case(
        "vive_controller",
        "oculus/go_controller",
        "trigger/click back/click=application_menu/click trackpad/x trackpad/y trackpad/click trackpad/touch system/click=-",
        "",
        "",
    ),
    case(
        "knuckles",
        "google/daydream_controller",
        "select/click=trigger/click trackpad/x trackpad/y trackpad/click=trackpad/force trackpad/touch",
        "",
        "",
    ),
    case("knuckles", "khr/simple_controller", "select/click=trigger/click menu/click=b/click", "", ""),
    case("vive_controller", "khr/simple_controller", "select/click=trigger/click menu/click=application_menu/click", "", ""),
    case("oculus_touch", "khr/simple_controller", "select/click=trigger/value", "menu/click=y/click", "menu/click=b/click"),
    case(
        "knuckles",
        "oculus/touch_controller",
        "squeeze/value=grip/value trigger/value trigger/touch thumbstick/x thumbstick/y thumbstick/click thumbstick/touch",
        "x/click=a/click y/click=b/click x/touch=a/touch menu/click=trackpad/force",
        "a/click b/click b/touch",
    ),
    case(
        "knuckles",
        "htc/vive_controller",
        "squeeze/click=grip/force trigger/click trigger/value trackpad/x trackpad/y trackpad/touch trackpad/click=trackpad/force \
         menu/click=b/click",
        "",
        "",
    ),
    case(
        "oculus_touch",
        "htc/vive_controller",
        "squeeze/click=grip/value trigger/value trackpad/x=joystick/x trackpad/y=joystick/y trackpad/click=joystick/click \
         trackpad/touch=joystick/touch",
        "menu/click=y/click",
        "menu/click=b/click",
    ),
    case(
        "vive_controller",
        "oculus/touch_controller",
        "squeeze/value=grip/click trigger/value thumbstick/x=trackpad/x thumbstick/y=trackpad/y thumbstick/touch=trackpad/touch",
        "menu/click=application_menu/click",
        "b/click=application_menu/click",
    ),
    case(
        "holographic_controller",
        "oculus/touch_controller",
        "squeeze/value=grip/click trigger/value thumbstick/x=joystick/x thumbstick/y=joystick/y thumbstick/click=joystick/click",
        "menu/click=application_menu/click",
        "",
    ),
];

/// One input of a program.
struct Input {
    action: XrAction,
    is_number: bool,
    hand: usize,
    /// What does it on the device, if anything.
    component: Option<String>,
    name: String,
}

impl Input {
    /// Its value, whether that has changed, and whether there is one.
    fn read(&self, app: &App) -> (f32, bool, bool) {
        let hand = app.hands()[self.hand];
        if self.is_number {
            let said = app.number(self.action, hand);
            (said.value, said.changed, said.active)
        } else {
            let said = app.boolean(self.action, hand);
            (f32::from(u8::from(said.value)), said.changed, said.active)
        }
    }

    /// Whether it says something when this part of its device does.
    fn hears(&self, component: &str) -> bool {
        // A thumb can rest on everything but what the other fingers hold.
        let thumb = || component.ends_with("/touch") && !component.contains("/trigger/") && !component.contains("/grip/");
        self.component.as_deref() == Some(component) || self.name.ends_with("thumb_resting_surfaces/proximity") && thumb()
    }
}

/// Do everything the user can do with a controller, one after the other.
fn try_out(world: &World, case: &Case) {
    let devices = world.take(case.device, false);
    // Two profiles are called something else in OpenXR 1.1.
    let wants = Wants { extensions: &["XR_FB_touch_controller_pro", "XR_META_touch_controller_plus"], ..NEW };
    let app = App::focused(&wants, Drawing::Direct3D11);
    let set = app.action_set("play", 0);
    let (mut inputs, mut bindings) = (Vec::new(), Vec::new());
    for (hand, side, own) in [(0, "left", case.left), (1, "right", case.right)] {
        for pair in [case.both, case.also, own].into_iter().flat_map(str::split_whitespace) {
            let (path, component) = pair.split_once('=').unwrap_or((pair, pair));
            let is_number = !["click", "touch", "proximity"].iter().any(|end| path.ends_with(end));
            let kind = if is_number { XR_ACTION_TYPE_FLOAT_INPUT } else { XR_ACTION_TYPE_BOOLEAN_INPUT };
            let action = app.action(set, &format!("{side}_{}", path.replace('/', "_")), kind);
            let component = (component != "-").then(|| format!("/input/{component}"));
            inputs.push(Input { action, is_number, hand, component, name: format!("{side} {path}") });
            bindings.push((action, format!("/user/hand/{side}/input/{path}")));
        }
    }
    let bindings: Vec<_> = bindings.iter().map(|(action, path)| (*action, path.as_str())).collect();
    assert_eq!(app.suggest(case.profile, &bindings), XrResult::SUCCESS, "{}", case.profile);
    assert_eq!(app.attach(&[set]), XrResult::SUCCESS);
    let what = format!("{} as {}", case.device, case.profile);
    assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
    for hand in app.hands() {
        assert_eq!(app.profile(hand).as_deref(), Some(case.profile), "{what}");
    }
    for input in &inputs {
        assert_eq!(input.read(&app), (0.0, false, input.component.is_some()), "{what}: {} at rest", input.name);
    }
    for input in &inputs {
        let Some(component) = &input.component else { continue };
        let value = if component.ends_with("/x") || component.ends_with("/y") { -0.75 } else { 1.0 };
        world.set_input(devices[input.hand], component, value);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert_eq!(input.read(&app), (value, true, true), "{what}: {} with {component}", input.name);
        // Other names of the same input move too, and nothing else.
        for other in &inputs {
            let moves = other.hand == input.hand && other.hears(component);
            assert_eq!(other.read(&app).0 != 0.0, moves, "{what}: {} with {component}", other.name);
        }
        world.set_input(devices[input.hand], component, 0.0);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert_eq!(input.read(&app), (0.0, true, true), "{what}: {} let go", input.name);
    }
    app.leave();
    for device in devices {
        world.set_connected(device, false);
    }
}

#[test]
fn every_input_of_every_controller_arrives() {
    play(Setup::default(), |world| OWN.iter().for_each(|case| try_out(world, case)));
}

#[test]
fn old_programs_work_with_new_controllers_and_the_other_way_round() {
    play(Setup::default(), |world| OTHERS.iter().for_each(|case| try_out(world, case)));
}
