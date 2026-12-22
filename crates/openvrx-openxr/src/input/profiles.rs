//! Interaction profiles: the kinds of controllers a program can be written
//! for, and what is on them.
//!
//! Names and inputs are those of the OpenXR specification.  Where this list
//! might miss something a newer version has, the profile is `open`: inputs
//! that aren't listed are accepted and never do anything, because refusing
//! one makes a program lose all others of that controller too.

use crate::extensions::{Enabled, Extension};

/// Every profile starts with this.
pub const PREFIX: &str = "/interaction_profiles/";

/// What a program needs for a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// Nothing.
    Nothing,
    /// OpenXR 1.1, or the extension it came from.
    Version11Or(Extension),
    /// OpenXR 1.1.
    Version11,
    /// An extension, in every version.
    Extension(Extension),
}

/// An input and its components, separated by spaces.
type Input = (&'static str, &'static str);

/// A kind of controller.
pub struct Profile {
    /// Its name behind [`PREFIX`].
    pub name: &'static str,
    needs: Needs,
    /// What is on both sides.
    both: &'static [Input],
    /// What only the left one has.
    left: &'static [Input],
    /// What only the right one has.
    right: &'static [Input],
    /// Its motors.
    outputs: &'static [&'static str],
    /// Who holds it.
    users: Users,
    /// There may be more on it than is listed.
    open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Users {
    Hands,
    Gamepad,
    Head,
    Trackers,
}

/// A path of a suggestion, taken apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place<'a> {
    /// Who: `/user/hand/left`.
    pub user: &'a str,
    /// It is something to feel.
    pub output: bool,
    /// Which input: `trigger`.
    pub identifier: &'a str,
    /// What of it: `value`.  Programs may leave the choice to the runtime.
    pub component: Option<&'a str>,
}

/// Poses that everything held in a hand has.
const POSES: &[&str] = &["grip", "aim"];

const HAPTIC: &[&str] = &["haptic"];

const fn held(name: &'static str, needs: Needs, both: &'static [Input], left: &'static [Input], right: &'static [Input]) -> Profile {
    Profile { name, needs, both, left, right, outputs: HAPTIC, users: Users::Hands, open: false }
}

const STICK: &str = "x y click touch";
const PAD: &str = "x y click touch";
const BUTTON: &str = "click touch";

/// What all Oculus Touch controllers have.
const TOUCH: &[Input] = &[("squeeze", "value"), ("trigger", "value touch"), ("thumbstick", STICK), ("thumbrest", "touch")];
const TOUCH_LEFT: &[Input] = &[("x", BUTTON), ("y", BUTTON), ("menu", "click")];
const TOUCH_RIGHT: &[Input] = &[("a", BUTTON), ("b", BUTTON), ("system", "click")];
/// ... and those that OpenXR 1.1 names one by one.
const TOUCH_NAMED: &[Input] = &[
    ("squeeze", "value"),
    ("trigger", "value touch proximity"),
    ("thumbstick", STICK),
    ("thumbrest", "touch"),
    ("thumb_resting_surfaces", "proximity"),
];
const TOUCH_PRO: &[Input] = &[
    ("squeeze", "value"),
    ("trigger", "value touch proximity"),
    ("trigger_curl", "value"),
    ("trigger_slide", "value"),
    ("thumbstick", STICK),
    ("thumbrest", "touch force"),
    ("thumb_resting_surfaces", "proximity"),
    ("stylus_fb", "force"),
    ("stylus", "force"),
];
const TOUCH_PLUS: &[Input] = &[
    ("squeeze", "value"),
    ("trigger", "value touch proximity force"),
    ("trigger_curl", "value"),
    ("trigger_slide", "value"),
    ("thumbstick", STICK),
    ("thumbrest", "touch"),
    ("thumb_resting_surfaces", "proximity"),
];
const WMR: &[Input] = &[("menu", "click"), ("squeeze", "click"), ("trigger", "value"), ("thumbstick", "x y click"), ("trackpad", PAD)];
const PICO: &[Input] = &[("system", "click"), ("trigger", "click value touch"), ("thumbstick", STICK), ("squeeze", "click value")];

/// Every profile this runtime accepts suggestions for.
pub static PROFILES: &[Profile] = &[
    held("khr/simple_controller", Needs::Nothing, &[("select", "click"), ("menu", "click")], &[], &[]),
    held(
        "htc/vive_controller",
        Needs::Nothing,
        &[("system", "click"), ("squeeze", "click"), ("menu", "click"), ("trigger", "click value"), ("trackpad", PAD)],
        &[],
        &[],
    ),
    held(
        "valve/index_controller",
        Needs::Nothing,
        &[
            ("system", BUTTON),
            ("a", BUTTON),
            ("b", BUTTON),
            ("squeeze", "value force"),
            ("trigger", "click value touch"),
            ("thumbstick", STICK),
            ("trackpad", "x y force touch"),
        ],
        &[],
        &[],
    ),
    held("oculus/touch_controller", Needs::Nothing, TOUCH, TOUCH_LEFT, TOUCH_RIGHT),
    held("meta/touch_controller_rift_cv1", Needs::Version11, TOUCH_NAMED, TOUCH_LEFT, TOUCH_RIGHT),
    held("meta/touch_controller_quest_1_rift_s", Needs::Version11, TOUCH_NAMED, TOUCH_LEFT, TOUCH_RIGHT),
    held("meta/touch_controller_quest_2", Needs::Version11, TOUCH_NAMED, TOUCH_LEFT, TOUCH_RIGHT),
    Profile {
        outputs: &["haptic", "haptic_trigger", "haptic_thumb"],
        open: true,
        ..held("meta/touch_pro_controller", Needs::Version11, TOUCH_PRO, TOUCH_LEFT, TOUCH_RIGHT)
    },
    Profile {
        outputs: &["haptic", "haptic_trigger", "haptic_thumb", "haptic_trigger_fb", "haptic_thumb_fb"],
        open: true,
        ..held("facebook/touch_controller_pro", Needs::Extension(Extension::TouchPro), TOUCH_PRO, TOUCH_LEFT, TOUCH_RIGHT)
    },
    Profile { open: true, ..held("meta/touch_plus_controller", Needs::Version11, TOUCH_PLUS, TOUCH_LEFT, TOUCH_RIGHT) },
    Profile { open: true, ..held("meta/touch_controller_plus", Needs::Extension(Extension::TouchPlus), TOUCH_PLUS, TOUCH_LEFT, TOUCH_RIGHT) },
    held("microsoft/motion_controller", Needs::Nothing, WMR, &[], &[]),
    held("samsung/odyssey_controller", Needs::Version11Or(Extension::SamsungOdyssey), WMR, &[], &[]),
    held(
        "hp/mixed_reality_controller",
        Needs::Version11Or(Extension::HpMixedReality),
        &[("menu", "click"), ("squeeze", "value"), ("trigger", "value"), ("thumbstick", "x y click")],
        &[("x", "click"), ("y", "click")],
        &[("a", "click"), ("b", "click")],
    ),
    Profile {
        open: true,
        ..held(
            "bytedance/pico4_controller",
            Needs::Version11Or(Extension::Pico),
            PICO,
            &[("x", BUTTON), ("y", BUTTON), ("menu", "click")],
            &[("a", BUTTON), ("b", BUTTON)],
        )
    },
    Profile {
        open: true,
        ..held(
            "bytedance/pico_neo3_controller",
            Needs::Version11Or(Extension::Pico),
            PICO,
            &[("x", BUTTON), ("y", BUTTON), ("menu", "click")],
            &[("a", BUTTON), ("b", BUTTON), ("menu", "click")],
        )
    },
    Profile {
        open: true,
        ..held(
            "bytedance/pico_g3_controller",
            Needs::Version11Or(Extension::Pico),
            &[("trigger", "click value"), ("menu", "click"), ("thumbstick", "x y click")],
            &[],
            &[],
        )
    },
    Profile {
        open: true,
        ..held(
            "htc/vive_cosmos_controller",
            Needs::Version11Or(Extension::ViveCosmos),
            &[("shoulder", "click"), ("squeeze", "click"), ("trigger", "click value"), ("thumbstick", STICK)],
            &[("x", "click"), ("y", "click"), ("menu", "click")],
            &[("a", "click"), ("b", "click"), ("system", "click")],
        )
    },
    Profile {
        open: true,
        ..held(
            "htc/vive_focus3_controller",
            Needs::Version11Or(Extension::ViveFocus3),
            &[("squeeze", "click touch value"), ("trigger", "click touch value"), ("thumbstick", STICK), ("thumbrest", "touch")],
            &[("x", "click"), ("y", "click"), ("menu", "click")],
            &[("a", "click"), ("b", "click"), ("system", "click")],
        )
    },
    Profile {
        open: true,
        ..held(
            "ml/ml2_controller",
            Needs::Version11,
            &[("menu", "click"), ("home", "click"), ("trigger", "click value"), ("trackpad", "x y click touch force"), ("shoulder", "click")],
            &[],
            &[],
        )
    },
    Profile {
        outputs: &[],
        ..held("oculus/go_controller", Needs::Nothing, &[("system", "click"), ("trigger", "click"), ("back", "click"), ("trackpad", PAD)], &[], &[])
    },
    Profile { outputs: &[], ..held("google/daydream_controller", Needs::Nothing, &[("select", "click"), ("trackpad", PAD)], &[], &[]) },
    Profile {
        outputs: &[],
        users: Users::Head,
        ..held(
            "htc/vive_pro",
            Needs::Nothing,
            &[("system", "click"), ("volume_up", "click"), ("volume_down", "click"), ("mute_mic", "click")],
            &[],
            &[],
        )
    },
    Profile {
        outputs: &["haptic_left", "haptic_right", "haptic_left_trigger", "haptic_right_trigger"],
        users: Users::Gamepad,
        ..held(
            "microsoft/xbox_controller",
            Needs::Nothing,
            &[
                ("menu", "click"),
                ("view", "click"),
                ("a", "click"),
                ("b", "click"),
                ("x", "click"),
                ("y", "click"),
                ("dpad_down", "click"),
                ("dpad_right", "click"),
                ("dpad_up", "click"),
                ("dpad_left", "click"),
                ("shoulder_left", "click"),
                ("shoulder_right", "click"),
                ("thumbstick_left", "x y click"),
                ("thumbstick_right", "x y click"),
                ("trigger_left", "value"),
                ("trigger_right", "value"),
            ],
            &[],
            &[],
        )
    },
    Profile {
        users: Users::Trackers,
        ..held(
            "htc/vive_tracker_htcx",
            Needs::Extension(Extension::ViveTracker),
            &[("system", "click"), ("menu", "click"), ("trigger", "click value"), ("squeeze", "click"), ("trackpad", PAD)],
            &[],
            &[],
        )
    },
];

/// The profile with this path, if the program may use it.
pub fn find(path: &str, version_1_1: bool, enabled: Enabled) -> Option<&'static Profile> {
    let name = path.strip_prefix(PREFIX)?;
    PROFILES.iter().find(|profile| profile.name == name).filter(|profile| match profile.needs {
        Needs::Nothing => true,
        Needs::Version11Or(extension) => version_1_1 || enabled.has(extension),
        Needs::Version11 => version_1_1,
        Needs::Extension(extension) => enabled.has(extension),
    })
}

impl Profile {
    /// Its whole path.
    pub fn path(&self) -> String {
        format!("{PREFIX}{}", self.name)
    }

    /// Whether it is held in the hands.
    #[cfg(test)]
    pub fn is_held(&self) -> bool {
        self.users == Users::Hands
    }

    /// Whether the controllers have this input.
    pub fn has(&self, identifier: &str) -> bool {
        [self.both, self.left, self.right].iter().any(|inputs| inputs.iter().any(|(name, _)| *name == identifier))
    }

    /// Split off who the path is about.
    fn split_user<'a>(&self, path: &'a str) -> Option<(&'a str, &'a str)> {
        let known = |users: &[&str]| {
            users.iter().find_map(|user| {
                let rest = path.strip_prefix(user)?.strip_prefix('/')?;
                Some((&path[..user.len()], rest))
            })
        };
        match self.users {
            Users::Hands => known(&[super::paths::LEFT, super::paths::RIGHT]),
            Users::Gamepad => known(&["/user/gamepad"]),
            Users::Head => known(&["/user/head"]),
            Users::Trackers => {
                let end = ["/input/", "/output/"].iter().find_map(|part| path.find(part))?;
                super::trackers::is_tracker(&path[..end]).then(|| (&path[..end], &path[end + 1..]))
            }
        }
    }

    /// Take a path apart if the controller has such an input.
    pub fn parse<'a>(&self, path: &'a str, version_1_1: bool, enabled: Enabled) -> Option<Place<'a>> {
        let (user, rest) = self.split_user(path)?;
        let mut parts = rest.split('/');
        let output = match parts.next()? {
            "input" => false,
            "output" => true,
            _ => return None,
        };
        let (identifier, component) = (parts.next()?, parts.next());
        if parts.next().is_some() {
            return None;
        }
        let place = Place { user, output, identifier, component };
        if output {
            let listed = component.is_none() && self.outputs.contains(&identifier);
            return (listed || self.open).then_some(place);
        }
        let pose = match identifier {
            _ if !matches!(self.users, Users::Hands | Users::Trackers) => false,
            "grip_surface" => version_1_1 || enabled.has(Extension::Maintenance1),
            "palm_ext" => enabled.has(Extension::PalmPose),
            "aim" if self.users == Users::Trackers => false,
            _ => POSES.contains(&identifier),
        };
        if pose {
            return matches!(component, None | Some("pose")).then_some(place);
        }
        let side = match user {
            super::paths::LEFT => self.left,
            super::paths::RIGHT => self.right,
            _ => &[],
        };
        let listed = [self.both, side].iter().any(|inputs| {
            let mut components = inputs.iter().filter(|(name, _)| *name == identifier).flat_map(|(_, parts)| parts.split(' '));
            match component {
                Some(component) => components.any(|known| known == component),
                None => components.next().is_some(),
            }
        });
        (listed || self.open).then_some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> &'static Profile {
        PROFILES.iter().find(|p| p.name == name).unwrap()
    }

    fn parses(name: &str, path: &str) -> bool {
        profile(name).parse(path, false, Enabled::default()).is_some()
    }

    #[test]
    fn names_are_well_formed_and_unique() {
        for (i, profile) in PROFILES.iter().enumerate() {
            assert!(profile.name.split('/').all(super::super::paths::is_name), "{}", profile.name);
            assert!(PROFILES[..i].iter().all(|other| other.name != profile.name), "{} is there twice", profile.name);
        }
    }

    #[test]
    fn inputs_are_accepted_where_they_are() {
        assert!(parses("htc/vive_controller", "/user/hand/left/input/trackpad/x"));
        assert!(parses("htc/vive_controller", "/user/hand/left/input/trackpad"), "the runtime chooses");
        assert!(parses("htc/vive_controller", "/user/hand/right/output/haptic"));
        assert!(parses("htc/vive_controller", "/user/hand/right/input/grip/pose"));
        assert!(!parses("htc/vive_controller", "/user/hand/right/input/thumbstick/x"));
        assert!(!parses("htc/vive_controller", "/user/hand/right/input/trigger/touch"));
        assert!(!parses("htc/vive_controller", "/user/head/input/trigger/click"));
        assert!(!parses("htc/vive_controller", "/user/hand/right/input/trigger/click/x"));
        assert!(!parses("htc/vive_controller", "/user/hand/right/output/trigger"));
        assert!(!parses("htc/vive_controller", "/user/hand/right"));
        // Buttons with letters are on one side only.
        assert!(parses("oculus/touch_controller", "/user/hand/left/input/x/click"));
        assert!(!parses("oculus/touch_controller", "/user/hand/right/input/x/click"));
        assert!(parses("oculus/touch_controller", "/user/hand/right/input/a/touch"));
        assert!(!parses("google/daydream_controller", "/user/hand/right/output/haptic"), "it has no motor");
        assert!(parses("htc/vive_pro", "/user/head/input/volume_up/click"));
        assert!(!parses("htc/vive_pro", "/user/head/input/grip/pose"));
    }

    #[test]
    fn newer_poses_need_a_newer_program() {
        let (index, path) = (profile("valve/index_controller"), "/user/hand/left/input/grip_surface/pose");
        assert!(index.parse(path, false, Enabled::default()).is_none());
        assert!(index.parse(path, true, Enabled::default()).is_some());
        assert!(index.parse(path, false, [Extension::Maintenance1].into_iter().collect()).is_some());
        let palm = "/user/hand/left/input/palm_ext/pose";
        assert!(index.parse(palm, true, Enabled::default()).is_none());
        assert!(index.parse(palm, true, [Extension::PalmPose].into_iter().collect()).is_some());
    }

    #[test]
    fn profiles_of_extensions_need_them_or_version_1_1() {
        let found = |name: &str, version_1_1, extension: Option<Extension>| {
            find(&format!("{PREFIX}{name}"), version_1_1, extension.into_iter().collect()).is_some()
        };
        assert!(found("valve/index_controller", false, None));
        assert!(!found("hp/mixed_reality_controller", false, None));
        assert!(found("hp/mixed_reality_controller", true, None));
        assert!(found("hp/mixed_reality_controller", false, Some(Extension::HpMixedReality)));
        assert!(!found("meta/touch_controller_quest_2", false, None) && found("meta/touch_controller_quest_2", true, None));
        assert!(!found("facebook/touch_controller_pro", true, None));
        assert!(!found("acme/glove", true, None) && find("/user/hand/left", true, Enabled::default()).is_none());
    }

    #[test]
    fn trackers_are_named_by_role_or_by_serial_number() {
        let tracker = profile("htc/vive_tracker_htcx");
        let parse = |path| tracker.parse(path, false, Enabled::default());
        let waist = parse("/user/vive_tracker_htcx/role/waist/input/grip/pose").unwrap();
        assert_eq!((waist.user, waist.identifier), ("/user/vive_tracker_htcx/role/waist", "grip"));
        assert!(parse("/devices/htc/vive_trackerlhr-1234/input/grip/pose").is_some());
        assert!(parse("/user/vive_tracker_htcx/role/tail/input/grip/pose").is_none());
        assert!(parse("/user/hand/left/input/grip/pose").is_none());
        assert!(parse("/user/vive_tracker_htcx/role/waist/input/aim/pose").is_none());
    }
}
