//! The controllers that are really there: which kind they are, which hand
//! they are in, and where on them the poses are.

use glam::{EulerRot, Quat, Vec3};
use openvrx_core::components::{BoneTransform, ComponentKind};
use openvrx_core::properties::id;
use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::Placement;

use super::profiles::{Profile, PROFILES};

/// Kinds of controllers that need different treatment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Model {
    /// Valve Index.
    Index,
    /// HTC Vive.
    Vive,
    /// Oculus Touch, of every generation.
    Touch,
    /// PICO 4 and Neo 3.
    Pico,
    /// Windows Mixed Reality with a touchpad.
    Motion,
    /// HP Reverb G2.
    Hp,
    /// HTC Vive Cosmos.
    Cosmos,
    /// HTC Vive Focus 3.
    Focus3,
    /// PlayStation VR2 Sense.
    Sense,
    /// Anything else with a stick.
    OtherStick,
    /// Anything else without one.
    OtherPad,
}

impl Model {
    /// Recognise a controller.
    pub fn of(device: &DeviceDetail) -> Self {
        let text = |id| device.properties.string(id).unwrap_or_default().to_lowercase();
        // What SteamVR's drivers call them.
        match text(id::CONTROLLER_TYPE).as_str() {
            "knuckles" => return Self::Index,
            "vive_controller" => return Self::Vive,
            "oculus_touch" => return Self::Touch,
            "pico_controller" => return Self::Pico,
            "holographic_controller" => return Self::Motion,
            "hpmotioncontroller" => return Self::Hp,
            "vive_cosmos_controller" => return Self::Cosmos,
            "vive_focus3_controller" => return Self::Focus3,
            "playstation_vr2_sense" => return Self::Sense,
            _ => {}
        }
        // Not every driver says it, but most have a telling name.
        let names = [text(id::MODEL_NUMBER), text(id::RENDER_MODEL_NAME)];
        let known = [
            ("index", Self::Index),
            ("knu_", Self::Index),
            ("pico", Self::Pico),
            ("quest", Self::Touch),
            ("rift", Self::Touch),
            ("touch", Self::Touch),
            ("reverb", Self::Hp),
            ("cosmos", Self::Cosmos),
            ("focus", Self::Focus3),
            ("sense", Self::Sense),
            ("motion controller", Self::Motion),
            ("odyssey", Self::Motion),
            ("controller_1627_1118", Self::Motion),
            ("vive", Self::Vive),
        ];
        let by_name = known.iter().find(|(part, _)| names.iter().any(|name| name.contains(part)));
        if let Some((_, model)) = by_name {
            return *model;
        }
        let has = |path: &str| device.components.iter().any(|component| component.path == path);
        if has("/input/thumbstick/x") || has("/input/joystick/x") || !has("/input/trackpad/x") {
            Self::OtherStick
        } else {
            Self::OtherPad
        }
    }

    /// What to call it; `None` when nothing but the device itself knows.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Index => "Index controller",
            Self::Vive => "Vive controller",
            Self::Touch => "Touch controller",
            Self::Pico => "PICO controller",
            Self::Motion => "Motion controller",
            Self::Hp => "HP motion controller",
            Self::Cosmos => "Vive Cosmos controller",
            Self::Focus3 => "Vive Focus 3 controller",
            Self::Sense => "PS VR2 Sense controller",
            Self::OtherStick | Self::OtherPad => return None,
        })
    }

    /// Profiles that fit this controller, the best ones first.
    fn closest(self) -> &'static [&'static str] {
        match self {
            Self::Index => &["valve/index_controller"],
            Self::Vive => &["htc/vive_controller", "microsoft/motion_controller", "samsung/odyssey_controller"],
            Self::Touch | Self::OtherStick | Self::Sense => &["oculus/touch_controller"],
            Self::Pico => &["bytedance/pico4_controller", "bytedance/pico_neo3_controller"],
            Self::Motion => &["microsoft/motion_controller", "samsung/odyssey_controller", "hp/mixed_reality_controller"],
            Self::Hp => &["hp/mixed_reality_controller"],
            Self::Cosmos => &["htc/vive_cosmos_controller", "htc/vive_focus3_controller"],
            Self::Focus3 => &["htc/vive_focus3_controller", "htc/vive_cosmos_controller"],
            Self::OtherPad => &["htc/vive_controller", "microsoft/motion_controller"],
        }
    }

    /// The profile to use for this controller among those a program knows.
    pub fn choose(self, knows: impl Fn(&Profile) -> bool) -> Option<&'static Profile> {
        // What has a stick and buttons comes before what hasn't: old
        // programs shouldn't lose functions on a new controller.
        const OTHERS: &[&str] = &[
            "oculus/touch_controller",
            "valve/index_controller",
            "meta/touch_controller_quest_2",
            "meta/touch_plus_controller",
            "meta/touch_controller_plus",
            "meta/touch_pro_controller",
            "facebook/touch_controller_pro",
            "meta/touch_controller_quest_1_rift_s",
            "meta/touch_controller_rift_cv1",
            "bytedance/pico4_controller",
            "bytedance/pico_neo3_controller",
            "hp/mixed_reality_controller",
            "htc/vive_focus3_controller",
            "htc/vive_cosmos_controller",
            "samsung/odyssey_controller",
            "microsoft/motion_controller",
            "htc/vive_controller",
            "ml/ml2_controller",
            "bytedance/pico_g3_controller",
            "khr/simple_controller",
            "oculus/go_controller",
            "google/daydream_controller",
        ];
        let find = |name: &&str| PROFILES.iter().find(|profile| profile.name == *name).filter(|profile| knows(profile));
        self.closest().iter().chain(OTHERS).find_map(find)
    }
}

/// A pose on a controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pose {
    /// In the middle of the fist.
    Grip,
    /// Where the controller points.
    Aim,
    /// On the palm.
    GripSurface,
}

/// How far the palm is from the middle of what it holds, in metres: half of
/// a controller's handle.
const PALM_DISTANCE: f32 = 0.018;

/// Where a pose is on a controller in the left or the right hand.
/// `offsets` tells where the device's pose components are, counted as in
/// [`openvrx_ipc::shared::DeviceBlock::offsets`].
pub fn pose_on_controller(device: &DeviceDetail, offsets: impl Fn(usize) -> BoneTransform, model: Model, pose: Pose, left: bool) -> Placement {
    if pose == Pose::GripSurface {
        // X points out of the left palm, and into the right one.
        let grip = pose_on_controller(device, offsets, model, Pose::Grip, left);
        let side = if left { -PALM_DISTANCE } else { PALM_DISTANCE };
        return grip.then(&Placement::new(Vec3::X * side, Quat::IDENTITY));
    }
    // The driver knows best.
    told_pose(device, offsets, pose).unwrap_or_else(|| on_model(model, pose, left))
}

/// Where a pose is according to the device's driver, if it says so.
pub fn told_pose(device: &DeviceDetail, offsets: impl Fn(usize) -> BoneTransform, pose: Pose) -> Option<Placement> {
    let names: &[&str] = match pose {
        Pose::Aim => &["/pose/openxr_aim", "/pose/tip"],
        _ => &["/pose/openxr_grip", "/pose/handgrip", "/pose/grip"],
    };
    let poses = || device.components.iter().filter(|component| component.kind == ComponentKind::Pose);
    names.iter().find_map(|name| {
        let offset = offsets(poses().position(|component| component.path == *name)?);
        let placement = Placement { position: offset.position, orientation: offset.rotation };
        // One that was never set is at the device's origin.
        let usable = offset != BoneTransform::default() && placement.is_finite();
        usable.then(|| Placement::new(placement.translation(), placement.rotation()))
    })
}

/// Where the poses are when the driver doesn't say.  The numbers are those of
/// the attachment points that the controllers' render models in SteamVR name:
/// position in metres and rotation in degrees for the left hand; the right
/// one is its mirror image.
fn on_model(model: Model, pose: Pose, left: bool) -> Placement {
    const TOUCH: [([f32; 3], [f32; 3]); 2] = [([0.007, -0.0018, 0.1019], [20.6, 0.0, 0.0]), ([0.007, -0.0389, 0.0095], [-39.4, 0.0, 0.0])];
    let [grip, aim] = match model {
        Model::Index => [([-0.0039, 0.0037, 0.0759], [15.392, -2.071, 0.303]), ([0.006, -0.015, 0.02], [-40.0, -5.0, 0.0])],
        Model::Vive | Model::OtherPad => [([0.0, 0.003, 0.097], [5.037, 0.0, 0.0]), ([0.0, -0.01, -0.007], [1.282, 0.0, 0.0])],
        Model::Motion | Model::Hp => [([0.0, -0.0055, 0.0969], [5.037, 0.0, 0.0]), ([0.0, -0.022, 0.0156], [-29.963, 0.0, 0.0])],
        Model::Touch | Model::Pico | Model::Focus3 | Model::Cosmos | Model::Sense | Model::OtherStick => TOUCH,
    };
    let (position, rotation) = if pose == Pose::Aim { aim } else { grip };
    let mirror = if left { 1.0 } else { -1.0 };
    let [x, y, z] = rotation.map(f32::to_radians);
    Placement::new(Vec3::new(position[0] * mirror, position[1], position[2]), Quat::from_euler(EulerRot::ZYX, z * mirror, y * mirror, x))
}

/// Which hand a controller says it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The left one.
    Left,
    /// The right one.
    Right,
    /// Either.
    Any,
}

/// A controller that could be in a hand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    /// Its device index.
    pub device: u32,
    /// The hand it is made for.
    pub role: Role,
    /// How far to the right of the head it is, when that is known.
    pub side: Option<f32>,
    /// When it was last used.
    pub used_ns: u64,
}

/// Which controller is in which hand.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hands {
    /// Device indices of left and right.
    pub devices: [Option<u32>; 2],
    /// Those that fit either hand when they were last shared out.
    shared: Vec<u32>,
}

impl Hands {
    /// Notice controllers that came, went or changed.  A controller stays in
    /// its hand as long as it can: nothing is worse than hands that swap
    /// when they cross.
    pub fn follow(&mut self, candidates: &[Candidate]) {
        let find = |device: Option<u32>| device.and_then(|d| candidates.iter().find(|c| c.device == d));
        for (hand, role) in [(0, Role::Left), (1, Role::Right)] {
            let made_for_it = candidates.iter().filter(|c| c.role == role);
            match find(self.devices[hand]) {
                Some(current) if current.role == role => {}
                // One made for this hand takes precedence over any other.
                _ => match made_for_it.max_by_key(|c| c.used_ns) {
                    Some(best) => self.devices[hand] = Some(best.device),
                    None if find(self.devices[hand]).is_some_and(|c| c.role == Role::Any) => {}
                    None => self.devices[hand] = None,
                },
            }
        }
        let mut either: Vec<&Candidate> = candidates.iter().filter(|c| c.role == Role::Any).collect();
        let mut indices: Vec<u32> = either.iter().map(|c| c.device).collect();
        indices.sort_unstable();
        let is_free = |device: Option<u32>| find(device).is_none_or(|c| c.role == Role::Any);
        let free = self.devices.map(is_free);
        if self.shared == indices && self.devices.iter().zip(free).all(|(device, free)| !free || device.is_some() || indices.len() < 2) {
            return;
        }
        // Share them out anew.
        match free {
            [true, true] if either.len() >= 2 => {
                either.sort_by_key(|c| std::cmp::Reverse(c.used_ns));
                let (a, b) = (either[0], either[1]);
                let a_is_left = match (a.side, b.side) {
                    (Some(a), Some(b)) => a < b,
                    _ => a.device < b.device,
                };
                self.devices = if a_is_left { [a, b] } else { [b, a] }.map(|c| Some(c.device));
            }
            // A single one is in the right hand, as in SteamVR.
            [true, true] => self.devices = [None, either.first().map(|c| c.device)],
            [true, false] | [false, true] => {
                let best = either.iter().max_by_key(|c| c.used_ns).map(|c| c.device);
                self.devices[usize::from(!free[0])] = best;
            }
            [false, false] => {}
        }
        self.shared = indices;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::components::ComponentInfo;
    use openvrx_core::properties::PropertyValue;

    fn device(properties: &[(u32, &str)], components: &[(&str, ComponentKind)]) -> DeviceDetail {
        DeviceDetail {
            index: 1,
            property_generation: 0,
            properties: properties.iter().map(|(id, value)| (*id, PropertyValue::string(value))).collect(),
            components: components.iter().map(|(path, kind)| ComponentInfo { path: (*path).into(), kind: *kind }).collect(),
        }
    }

    #[test]
    fn controllers_are_recognised_by_type_name_or_inputs() {
        assert_eq!(Model::of(&device(&[(id::CONTROLLER_TYPE, "knuckles"), (id::MODEL_NUMBER, "Vive")], &[])), Model::Index);
        for (name, model) in [
            ("Index Controller Left (simulated)", Model::Index),
            ("Vive Controller (simulated)", Model::Vive),
            ("Motion Controller Left (simulated)", Model::Motion),
            ("Sense Controller (L) (simulated)", Model::Sense),
            ("Quest 2 Controller Left (simulated)", Model::Touch),
            ("PICO 4 Controller Left (simulated)", Model::Pico),
            ("HP Reverb G2 Controller", Model::Hp),
        ] {
            assert_eq!(Model::of(&device(&[(id::MODEL_NUMBER, name)], &[])), model, "{name}");
        }
        let stick = [("/input/joystick/x", ComponentKind::ScalarTwoSided)];
        assert_eq!(Model::of(&device(&[], &stick)), Model::OtherStick);
        assert_eq!(Model::of(&device(&[], &[("/input/trackpad/x", ComponentKind::ScalarTwoSided)])), Model::OtherPad);
    }

    #[test]
    fn an_old_program_gets_the_closest_controller_it_knows() {
        let choose = |model: Model, known: &[&str]| model.choose(|profile| known.contains(&profile.name)).map(|profile| profile.name);
        let all = ["khr/simple_controller", "htc/vive_controller", "oculus/touch_controller", "valve/index_controller"];
        assert_eq!(choose(Model::Index, &all), Some("valve/index_controller"));
        assert_eq!(choose(Model::Index, &all[..3]), Some("oculus/touch_controller"));
        assert_eq!(choose(Model::Index, &all[..2]), Some("htc/vive_controller"));
        assert_eq!(choose(Model::Index, &all[..1]), Some("khr/simple_controller"));
        assert_eq!(choose(Model::Vive, &all), Some("htc/vive_controller"));
        assert_eq!(choose(Model::Pico, &all), Some("oculus/touch_controller"));
        assert_eq!(choose(Model::Motion, &["microsoft/motion_controller", "oculus/touch_controller"]), Some("microsoft/motion_controller"));
        assert_eq!(choose(Model::Index, &["microsoft/xbox_controller"]), None);
    }

    #[test]
    fn every_hand_held_profile_can_be_chosen() {
        for profile in PROFILES.iter().filter(|profile| profile.is_held()) {
            let chosen = Model::Index.choose(|other| other.name == profile.name);
            assert_eq!(chosen.map(|p| p.name), Some(profile.name));
        }
    }

    fn candidate(device: u32, role: Role, side: f32, used_ns: u64) -> Candidate {
        Candidate { device, role, side: Some(side), used_ns }
    }

    #[test]
    fn controllers_made_for_a_hand_go_there() {
        let mut hands = Hands::default();
        hands.follow(&[candidate(2, Role::Right, -0.5, 1), candidate(1, Role::Left, 0.5, 1)]);
        assert_eq!(hands.devices, [Some(1), Some(2)]);
        // A second left one is ignored until the first is gone.
        let second = candidate(5, Role::Left, 0.0, 9);
        hands.follow(&[candidate(2, Role::Right, 0.0, 1), candidate(1, Role::Left, 0.0, 1), second]);
        assert_eq!(hands.devices, [Some(1), Some(2)]);
        hands.follow(&[candidate(2, Role::Right, 0.0, 1), second]);
        assert_eq!(hands.devices, [Some(5), Some(2)]);
        hands.follow(&[]);
        assert_eq!(hands.devices, [None, None]);
    }

    #[test]
    fn others_are_shared_out_by_where_they_are_and_stay_there() {
        let mut hands = Hands::default();
        hands.follow(&[candidate(3, Role::Any, -0.4, 1)]);
        assert_eq!(hands.devices, [None, Some(3)], "a single one is the right one");
        hands.follow(&[candidate(3, Role::Any, -0.4, 1), candidate(4, Role::Any, 0.3, 1)]);
        assert_eq!(hands.devices, [Some(3), Some(4)]);
        // The user crosses their arms.
        hands.follow(&[candidate(3, Role::Any, 0.4, 1), candidate(4, Role::Any, -0.3, 1)]);
        assert_eq!(hands.devices, [Some(3), Some(4)]);
        hands.follow(&[candidate(4, Role::Any, 0.3, 1)]);
        assert_eq!(hands.devices, [None, Some(4)]);
    }

    #[test]
    fn one_that_is_made_for_a_hand_leaves_the_other_to_the_rest() {
        let mut hands = Hands::default();
        hands.follow(&[candidate(3, Role::Any, 0.4, 1), candidate(4, Role::Right, 0.3, 1)]);
        assert_eq!(hands.devices, [Some(3), Some(4)]);
        hands.follow(&[candidate(3, Role::Any, 0.4, 1)]);
        assert_eq!(hands.devices, [Some(3), None], "it stays where it was");
    }

    #[test]
    fn the_driver_knows_best_where_its_poses_are() {
        let offset = BoneTransform { position: [0.1, 0.2, 0.3], ..Default::default() };
        let device =
            device(&[], &[("/input/a/click", ComponentKind::Boolean), ("/pose/raw", ComponentKind::Pose), ("/pose/tip", ComponentKind::Pose)]);
        let told = pose_on_controller(&device, |i| if i == 1 { offset } else { BoneTransform::default() }, Model::Index, Pose::Aim, true);
        assert_eq!(told.position, [0.1, 0.2, 0.3]);
        // Not set: the known place.
        let known = pose_on_controller(&device, |_| BoneTransform::default(), Model::Index, Pose::Aim, true);
        assert_eq!(known, on_model(Model::Index, Pose::Aim, true));
    }

    #[test]
    fn hands_mirror_each_other() {
        for model in [Model::Index, Model::Touch, Model::Vive] {
            for pose in [Pose::Grip, Pose::Aim] {
                let (left, right) = (on_model(model, pose, true), on_model(model, pose, false));
                assert_eq!(left.position[0], -right.position[0]);
                let (l, r) = (left.rotation() * Vec3::NEG_Z, right.rotation() * Vec3::NEG_Z);
                assert!(l.abs_diff_eq(Vec3::new(-r.x, r.y, r.z), 1e-5), "{model:?} {pose:?}: {l} {r}");
            }
        }
        // Touch points down when the handle is upright.
        assert!((on_model(Model::Touch, Pose::Aim, true).rotation() * Vec3::NEG_Z).y < -0.5);
    }
}
