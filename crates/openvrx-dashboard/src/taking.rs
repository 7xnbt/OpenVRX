//! What a game doesn't get of a hand that uses the desktop in the room.
//!
//! A finger works a source: the trigger, a button, the stick, the trackpad.
//! The game loses a source, and gets it back, only while that is at rest, so
//! it sees neither a press that is cut off nor the end of one it never saw
//! begin.  What is held when the hand comes to the desktop stays the game's
//! until it is let go.
//!
//! A finger that only lies on the trigger or on the stick is no reason to
//! wait, and the game may know about it.  A trackpad tells where the finger is
//! as soon as that touches it, so its touch belongs to the rest.  The grip and
//! the poses are always the game's.

use std::sync::Arc;

use openvrx_core::components::{ComponentInfo, ComponentKind};
use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::component_bit;

/// What is needed of a hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Wanted {
    /// Nothing: it is the game's.
    #[default]
    Nothing,
    /// The trigger, which may select the desktop.
    Trigger,
    /// Everything a pointer uses.
    Everything,
}

/// What is the dashboard's of a hand now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ours {
    /// Anything at all.
    pub any: bool,
    /// The trigger.
    pub trigger: bool,
    /// Every button that acts as the right mouse button and is down.
    pub secondary: bool,
    /// The stick.
    pub stick: bool,
    /// The trackpad.
    pub pad: bool,
    /// The trigger or a button of it is pressed at the moment.
    pub held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Trigger,
    Button,
    Stick,
    Pad,
}

/// A finger rests on a trigger, and no stick is ever quite straight: farther
/// than this they are moved.
const PULLED: f32 = 0.2;
const PUSHED: f32 = 0.25;

impl Kind {
    /// By the name in the paths of its components.  `None` for what no pointer
    /// needs.
    fn of(name: &str) -> Option<Self> {
        match name {
            "trigger" | "select" | "pinch" => Some(Self::Trigger),
            "application_menu" | "menu" | "a" | "b" | "x" | "y" => Some(Self::Button),
            "thumbstick" | "joystick" => Some(Self::Stick),
            "trackpad" => Some(Self::Pad),
            _ => None,
        }
    }
}

/// Something a finger works.
#[derive(Debug, Clone, PartialEq)]
struct Source {
    name: String,
    kind: Kind,
    /// Its components: a bit for each that the game loses.
    bits: u64,
    /// Those that tell whether it is at rest, and how large they are then at
    /// the most.
    rests: Vec<(usize, f32)>,
    taken: bool,
}

impl Source {
    fn all(components: &[ComponentInfo]) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        let feels = components.iter().any(|component| component.path == "/input/trackpad/touch");
        for (index, component) in components.iter().enumerate() {
            let named = component.path.strip_prefix("/input/").and_then(|path| path.split_once('/'));
            let Some((name, part, kind)) = named.and_then(|(name, part)| Some((name, part, Kind::of(name)?))) else { continue };
            let most = match component.kind {
                ComponentKind::Boolean => 0.5,
                ComponentKind::ScalarOneSided => PULLED,
                ComponentKind::ScalarTwoSided => PUSHED,
                _ => continue,
            };
            if part == "touch" && kind != Kind::Pad {
                continue;
            }
            let at = all.iter().position(|source| source.name == name).unwrap_or_else(|| {
                all.push(Self { name: name.into(), kind, bits: 0, rests: Vec::new(), taken: false });
                all.len() - 1
            });
            all[at].bits |= component_bit(index);
            // Where the finger was last on a trackpad it isn't any more.
            if kind != Kind::Pad || !feels || !matches!(part, "x" | "y") {
                all[at].rests.push((index, most));
            }
        }
        all
    }

    fn is_at_rest(&self, read: &dyn Fn(usize) -> Option<f32>) -> bool {
        self.rests.iter().all(|(component, most)| read(*component).is_none_or(|value| value.abs() <= *most))
    }

    fn is_wanted(&self, wanted: Wanted) -> bool {
        wanted == Wanted::Everything || wanted == Wanted::Trigger && self.kind == Kind::Trigger
    }

    /// It acts as the right mouse button; see [`crate::hands`].
    fn is_secondary(&self) -> bool {
        self.kind == Kind::Button && !matches!(self.name.as_str(), "a" | "x")
    }
}

struct Hand {
    device: u32,
    /// What its sources were worked out from.
    detail: Arc<DeviceDetail>,
    sources: Vec<Source>,
}

/// Every hand that was near the desktop, and what is taken of it.
#[derive(Default)]
pub struct Taking {
    hands: Vec<Hand>,
}

impl Taking {
    /// Take from the game what is `wanted` of a controller and at rest, and
    /// give back what isn't wanted any more and at rest.  `read` tells the
    /// value of a component; `None` for one without.
    pub fn update(&mut self, device: u32, detail: &Arc<DeviceDetail>, read: &dyn Fn(usize) -> Option<f32>, wanted: Wanted) -> Ours {
        let at = self.hands.iter().position(|hand| hand.device == device);
        let at = match at {
            Some(at) => at,
            None if wanted == Wanted::Nothing => return Ours::default(),
            None => {
                self.hands.push(Hand { device, detail: Arc::clone(detail), sources: Source::all(&detail.components) });
                self.hands.len() - 1
            }
        };
        let hand = &mut self.hands[at];
        if !Arc::ptr_eq(&hand.detail, detail) {
            // Often only its battery has another charge.
            if hand.detail.components != detail.components {
                hand.sources = Source::all(&detail.components);
            }
            hand.detail = Arc::clone(detail);
        }
        let mut ours = Ours { secondary: true, ..Ours::default() };
        for source in &mut hand.sources {
            let rests = source.is_at_rest(read);
            source.taken = if source.is_wanted(wanted) { source.taken || rests } else { source.taken && !rests };
            let press = matches!(source.kind, Kind::Trigger | Kind::Button);
            ours.any |= source.taken;
            ours.trigger |= source.taken && source.kind == Kind::Trigger;
            ours.secondary &= source.taken || rests || !source.is_secondary();
            ours.stick |= source.taken && source.kind == Kind::Stick;
            ours.pad |= source.taken && source.kind == Kind::Pad;
            ours.held |= source.taken && !rests && press;
        }
        if wanted == Wanted::Nothing && !ours.any {
            self.hands.remove(at);
        }
        ours
    }

    /// Only these controllers are there.  Of one that is gone the runtime
    /// gives everything back.
    pub fn keep_only(&mut self, there: impl Fn(u32) -> bool) {
        self.hands.retain(|hand| there(hand.device));
    }

    /// What the game doesn't get: the devices, and a bit for each component.
    pub fn taken(&self) -> Vec<(u32, u64)> {
        let bits = |hand: &Hand| hand.sources.iter().filter(|source| source.taken).fold(0, |all, source| all | source.bits);
        self.hands.iter().map(|hand| (hand.device, bits(hand))).filter(|(_, bits)| *bits != 0).collect()
    }

    /// The game gets everything, and nobody wants anything.
    pub fn is_empty(&self) -> bool {
        self.hands.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const HAND: u32 = 3;

    /// A controller with a trigger, two buttons, a stick, a trackpad and a
    /// grip, and what the fingers do.
    struct Controller {
        detail: Arc<DeviceDetail>,
        values: HashMap<&'static str, f32>,
        taking: Taking,
    }

    const PATHS: [(&str, ComponentKind); 18] = [
        ("/input/system/click", ComponentKind::Boolean),
        ("/input/trigger/click", ComponentKind::Boolean),
        ("/input/trigger/touch", ComponentKind::Boolean),
        ("/input/trigger/value", ComponentKind::ScalarOneSided),
        ("/input/a/click", ComponentKind::Boolean),
        ("/input/a/touch", ComponentKind::Boolean),
        ("/input/b/click", ComponentKind::Boolean),
        ("/input/thumbstick/x", ComponentKind::ScalarTwoSided),
        ("/input/thumbstick/y", ComponentKind::ScalarTwoSided),
        ("/input/thumbstick/touch", ComponentKind::Boolean),
        ("/input/trackpad/x", ComponentKind::ScalarTwoSided),
        ("/input/trackpad/y", ComponentKind::ScalarTwoSided),
        ("/input/trackpad/touch", ComponentKind::Boolean),
        ("/input/grip/value", ComponentKind::ScalarOneSided),
        ("/input/finger/index", ComponentKind::ScalarOneSided),
        ("/input/skeleton/right", ComponentKind::Skeleton),
        ("/output/haptic", ComponentKind::Haptic),
        ("/pose/tip", ComponentKind::Pose),
    ];

    fn detail(paths: &[(&str, ComponentKind)]) -> Arc<DeviceDetail> {
        let components = paths.iter().map(|(path, kind)| ComponentInfo { path: (*path).into(), kind: *kind }).collect();
        Arc::new(DeviceDetail { index: HAND, property_generation: 0, properties: Default::default(), components })
    }

    impl Controller {
        fn new() -> Self {
            Self { detail: detail(&PATHS), values: HashMap::new(), taking: Taking::default() }
        }

        fn update(&mut self, wanted: Wanted) -> Ours {
            let (paths, values) = (&self.detail.components, &self.values);
            let read = |component: usize| values.get(paths[component].path.as_str()).copied();
            self.taking.update(HAND, &self.detail, &read, wanted)
        }

        /// The components the game doesn't get, without the "/input/".
        fn taken(&self) -> Vec<&'static str> {
            let bits = self.taking.taken().iter().find(|(device, _)| *device == HAND).map_or(0, |(_, bits)| *bits);
            PATHS.iter().enumerate().filter(|(at, _)| bits & component_bit(*at) != 0).map(|(_, (path, _))| &path[7..]).collect()
        }
    }

    const TRIGGER: [&str; 2] = ["trigger/click", "trigger/value"];
    const EVERYTHING: [&str; 9] =
        ["trigger/click", "trigger/value", "a/click", "b/click", "thumbstick/x", "thumbstick/y", "trackpad/x", "trackpad/y", "trackpad/touch"];

    #[test]
    fn a_pointer_takes_what_it_needs_and_never_the_grip_or_a_touch() {
        let mut hand = Controller::new();
        assert_eq!((hand.update(Wanted::Nothing), hand.taking.is_empty()), (Ours::default(), true));
        // The finger lies on everything.
        hand.values.extend([("/input/trigger/touch", 1.0), ("/input/trigger/value", 0.05), ("/input/a/touch", 1.0), ("/input/thumbstick/touch", 1.0)]);
        let ours = hand.update(Wanted::Trigger);
        assert_eq!(hand.taken(), TRIGGER);
        assert!(ours.any && ours.trigger && !ours.stick && !ours.pad && !ours.held);
        let ours = hand.update(Wanted::Everything);
        assert_eq!(hand.taken(), EVERYTHING);
        assert!(ours.trigger && ours.secondary && ours.stick && ours.pad && !ours.held);
        hand.update(Wanted::Nothing);
        assert!(hand.taking.is_empty() && hand.taking.taken().is_empty());
    }

    #[test]
    fn what_is_held_already_stays_with_the_game_until_it_is_let_go() {
        let mut hand = Controller::new();
        hand.values.extend([("/input/trigger/value", 0.9), ("/input/b/click", 1.0), ("/input/thumbstick/y", -1.0), ("/input/trackpad/touch", 1.0)]);
        let ours = hand.update(Wanted::Everything);
        assert_eq!(hand.taken(), ["a/click"]);
        assert!(!ours.trigger && !ours.secondary && !ours.stick && !ours.pad && !ours.held, "{ours:?}");
        // Half let go isn't let go.
        hand.values.insert("/input/trigger/value", 0.4);
        assert!(!hand.update(Wanted::Everything).trigger);
        hand.values.insert("/input/trigger/value", 0.1);
        assert!(hand.update(Wanted::Everything).trigger);
        hand.values.clear();
        let ours = hand.update(Wanted::Everything);
        assert_eq!(hand.taken(), EVERYTHING);
        assert!(ours.secondary);
    }

    #[test]
    fn what_was_taken_is_given_back_when_it_is_up_again() {
        let mut hand = Controller::new();
        hand.update(Wanted::Everything);
        hand.values.extend([("/input/trigger/value", 1.0), ("/input/trigger/click", 1.0), ("/input/thumbstick/x", 0.8)]);
        assert!(hand.update(Wanted::Everything).held);
        // The desktop is gone: all but what is moved is given back at once.
        let ours = hand.update(Wanted::Nothing);
        assert_eq!(hand.taken(), ["trigger/click", "trigger/value", "thumbstick/x", "thumbstick/y"]);
        assert!(ours.any && ours.held);
        hand.values.extend([("/input/trigger/click", 0.0), ("/input/thumbstick/x", 0.0)]);
        hand.update(Wanted::Nothing);
        assert_eq!(hand.taken(), TRIGGER);
        hand.values.insert("/input/trigger/value", 0.0);
        assert_eq!(hand.update(Wanted::Nothing), Ours { secondary: true, ..Ours::default() });
        assert!(hand.taking.is_empty());
    }

    #[test]
    fn a_wand_without_a_stick_and_one_without_a_touch_work_too() {
        let mut hand = Controller::new();
        hand.detail = detail(&[
            ("/input/trackpad/x", ComponentKind::ScalarTwoSided),
            ("/input/application_menu/click", ComponentKind::Boolean),
            ("/input/trackpad/click", ComponentKind::Boolean),
        ]);
        hand.values.insert("/input/trackpad/x", -0.7);
        assert_eq!(hand.update(Wanted::Trigger), Ours { secondary: true, ..Ours::default() }, "it has none");
        assert!(!hand.update(Wanted::Everything).pad, "nothing but its place tells that somebody uses it");
        hand.values.insert("/input/trackpad/x", 0.0);
        assert!(hand.update(Wanted::Everything).pad);
        assert_eq!(hand.taking.taken(), [(HAND, 0b111)]);
    }

    #[test]
    fn a_new_charge_of_the_battery_changes_nothing_and_another_controller_starts_anew() {
        let mut hand = Controller::new();
        hand.update(Wanted::Trigger);
        hand.values.insert("/input/trigger/value", 1.0);
        hand.detail = Arc::new(DeviceDetail { property_generation: 1, ..(*hand.detail).clone() });
        assert!(hand.update(Wanted::Trigger).held, "it is still taken");
        hand.detail = detail(&PATHS[1..]);
        let read = |component: usize| (component == 2).then_some(1.0);
        assert!(!hand.taking.update(HAND, &hand.detail, &read, Wanted::Trigger).trigger);
        // One that is gone is forgotten.
        let mut hand = Controller::new();
        hand.update(Wanted::Trigger);
        hand.taking.keep_only(|device| device != HAND);
        assert!(hand.taking.is_empty());
    }
}
