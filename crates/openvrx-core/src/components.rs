//! The buttons, axes, skeletons and haptic outputs of a device.
//!
//! SteamVR names every input by a path, such as `/input/trigger/value` or
//! `/input/a/click`, and both binding files and drivers use those names.  A
//! device has a table of components; drivers create them once and then
//! update their values, at up to a kilohertz, without taking a lock that a
//! reader could hold up.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// Number of bones in OpenVR's hand skeleton.
pub const BONE_COUNT: usize = 31;

/// What a component is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ComponentKind {
    /// On or off.
    Boolean,
    /// A number from 0 to 1, such as a trigger.
    ScalarOneSided,
    /// A number from -1 to 1, such as a stick axis.
    ScalarTwoSided,
    /// A vibration motor.
    Haptic,
    /// A hand skeleton.
    Skeleton,
    /// A pose relative to the device, such as a grip or a pointing ray.
    Pose,
    /// Eye gaze.
    EyeGaze,
}

/// A bone or pose: position, then orientation as x, y, z, w.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[repr(C)]
pub struct BoneTransform {
    /// Position relative to the parent bone, in metres.
    pub position: [f32; 3],
    /// Rotation relative to the parent bone (x, y, z, w).
    pub rotation: [f32; 4],
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self { position: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0] }
    }
}

/// The two versions of a hand skeleton a driver supplies.
#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    /// The hand as if it held nothing.
    pub without_controller: Vec<BoneTransform>,
    /// The hand around the controller.
    pub with_controller: Vec<BoneTransform>,
}

/// One input or output of a device.
#[derive(Debug)]
pub struct Component {
    /// Its path, e.g. `/input/trigger/value`.
    pub path: String,
    /// What it is.
    pub kind: ComponentKind,
    /// The value's bits (a boolean is 0 or 1).
    value: AtomicU32,
    /// When the value last changed, in nanoseconds.
    changed: AtomicU64,
    /// Counts updates of any kind.
    updates: AtomicU64,
    /// Bones, for skeletons.
    skeleton: RwLock<Option<Skeleton>>,
    /// Offset from the device, for pose components.
    offset: RwLock<Option<BoneTransform>>,
}

impl Component {
    fn new(path: &str, kind: ComponentKind) -> Self {
        Self {
            path: path.to_owned(),
            kind,
            value: AtomicU32::new(0),
            changed: AtomicU64::new(0),
            updates: AtomicU64::new(0),
            skeleton: RwLock::new(None),
            offset: RwLock::new(None),
        }
    }

    /// The value; for a boolean, 0 or 1.
    pub fn value(&self) -> f32 {
        f32::from_bits(self.value.load(Ordering::Acquire))
    }

    /// The value as on or off.
    pub fn pressed(&self) -> bool {
        self.value() > 0.5
    }

    /// When the value last changed.
    pub fn changed(&self) -> Timestamp {
        Timestamp::from_ns(self.changed.load(Ordering::Acquire))
    }

    /// True once the driver supplied a value.
    pub fn is_active(&self) -> bool {
        self.updates.load(Ordering::Acquire) > 0
    }

    /// Set the value.  Returns whether it changed.  Numbers outside the
    /// component's range are limited to it and NaN is ignored, so a glitch
    /// in a driver can't reach an application as an impossible value.
    pub fn set(&self, value: f32, at: Timestamp) -> bool {
        if value.is_nan() {
            return false;
        }
        let value = match self.kind {
            ComponentKind::Boolean => f32::from(u8::from(value > 0.5)),
            ComponentKind::ScalarOneSided => value.clamp(0.0, 1.0),
            ComponentKind::ScalarTwoSided => value.clamp(-1.0, 1.0),
            _ => value,
        };
        self.updates.fetch_add(1, Ordering::AcqRel);
        let changed = self.value.swap(value.to_bits(), Ordering::AcqRel) != value.to_bits();
        if changed {
            self.changed.store(at.as_ns(), Ordering::Release);
        }
        changed
    }

    /// The hand skeleton, once the driver supplied one.
    pub fn skeleton(&self) -> Option<Skeleton> {
        self.skeleton.read().unwrap().clone()
    }

    /// Replace one version of the hand skeleton.
    pub fn set_skeleton(&self, with_controller: bool, bones: &[BoneTransform], at: Timestamp) {
        let mut guard = self.skeleton.write().unwrap();
        let skeleton = guard.get_or_insert_with(|| Skeleton {
            without_controller: vec![BoneTransform::default(); BONE_COUNT],
            with_controller: vec![BoneTransform::default(); BONE_COUNT],
        });
        let target = if with_controller { &mut skeleton.with_controller } else { &mut skeleton.without_controller };
        for (slot, bone) in target.iter_mut().zip(bones) {
            *slot = *bone;
        }
        self.updates.fetch_add(1, Ordering::AcqRel);
        self.changed.store(at.as_ns(), Ordering::Release);
    }

    /// Offset of a pose component from its device.
    pub fn offset(&self) -> Option<BoneTransform> {
        *self.offset.read().unwrap()
    }

    /// Set the offset of a pose component.
    pub fn set_offset(&self, offset: BoneTransform, at: Timestamp) {
        *self.offset.write().unwrap() = Some(offset);
        self.updates.fetch_add(1, Ordering::AcqRel);
        self.changed.store(at.as_ns(), Ordering::Release);
    }
}

/// Description of a component, as sent to applications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentInfo {
    /// Its path, e.g. `/input/trigger/value`.
    pub path: String,
    /// What it is.
    pub kind: ComponentKind,
}

/// A vibration an application asked for.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HapticEvent {
    /// How long, in seconds; 0 asks for the shortest pulse there is.
    pub duration_secs: f32,
    /// Vibrations per second; 0 leaves it to the device.
    pub frequency_hz: f32,
    /// Strength from 0 to 1.
    pub amplitude: f32,
}

/// All components of one device.  An index stays valid for the device's
/// lifetime.
#[derive(Debug, Default)]
pub struct ComponentTable {
    list: RwLock<Vec<Arc<Component>>>,
}

impl ComponentTable {
    /// Create the component `path`, or return the one that already has that
    /// path.
    pub fn create(&self, path: &str, kind: ComponentKind) -> (u32, Arc<Component>) {
        let mut list = self.list.write().unwrap();
        if let Some(index) = list.iter().position(|c| c.path == path) {
            return (index as u32, Arc::clone(&list[index]));
        }
        let component = Arc::new(Component::new(path, kind));
        list.push(Arc::clone(&component));
        (list.len() as u32 - 1, component)
    }

    /// The component at `index`.
    pub fn get(&self, index: u32) -> Option<Arc<Component>> {
        self.list.read().unwrap().get(index as usize).cloned()
    }

    /// The component with this path.
    pub fn find(&self, path: &str) -> Option<Arc<Component>> {
        self.list.read().unwrap().iter().find(|c| c.path == path).cloned()
    }

    /// Every component, in order of creation.
    pub fn all(&self) -> Vec<Arc<Component>> {
        self.list.read().unwrap().clone()
    }

    /// Number of components.
    pub fn len(&self) -> usize {
        self.list.read().unwrap().len()
    }

    /// True for a device without components.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Names and kinds, in order of creation.
    pub fn describe(&self) -> Vec<ComponentInfo> {
        self.list.read().unwrap().iter().map(|c| ComponentInfo { path: c.path.clone(), kind: c.kind }).collect()
    }
}

/// The path SteamVR uses for a button that a built-in provider calls by a
/// short name.
pub fn button_path(name: &str) -> String {
    match name {
        "menu" => "/input/application_menu/click".to_owned(),
        "stick" | "thumbstick" | "joystick" => "/input/joystick/click".to_owned(),
        _ if name.starts_with('/') => name.to_owned(),
        _ => format!("/input/{name}/click"),
    }
}

/// The path SteamVR uses for an axis that a built-in provider calls by a
/// short name.
pub fn axis_path(name: &str) -> String {
    match name.rsplit_once('_') {
        Some((stick @ ("trackpad" | "joystick"), axis @ ("x" | "y"))) => format!("/input/{stick}/{axis}"),
        Some((_, axis @ ("x" | "y"))) if name.starts_with("thumbstick") => format!("/input/joystick/{axis}"),
        _ if name.starts_with('/') => name.to_owned(),
        _ => format!("/input/{name}/value"),
    }
}

/// The kind of an axis, from its path: sticks and pads go both ways.
pub fn axis_kind(path: &str) -> ComponentKind {
    if path.ends_with("/x") || path.ends_with("/y") {
        ComponentKind::ScalarTwoSided
    } else {
        ComponentKind::ScalarOneSided
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creating_twice_gives_the_same_component() {
        let table = ComponentTable::default();
        let (a, trigger) = table.create("/input/trigger/value", ComponentKind::ScalarOneSided);
        let (b, _) = table.create("/input/a/click", ComponentKind::Boolean);
        let (again, same) = table.create("/input/trigger/value", ComponentKind::ScalarOneSided);
        assert_eq!((a, b, again), (0, 1, 0));
        assert!(Arc::ptr_eq(&trigger, &same));
        assert_eq!(table.len(), 2);
        assert_eq!(table.describe()[1].path, "/input/a/click");
        assert!(table.get(2).is_none());
    }

    #[test]
    fn values_stay_in_range_and_report_changes() {
        let table = ComponentTable::default();
        let (_, trigger) = table.create("/input/trigger/value", ComponentKind::ScalarOneSided);
        assert!(!trigger.is_active());
        assert!(trigger.set(1.7, Timestamp::from_ns(5)));
        assert_eq!(trigger.value(), 1.0);
        assert!(!trigger.set(1.0, Timestamp::from_ns(9)));
        assert_eq!(trigger.changed(), Timestamp::from_ns(5));
        assert!(!trigger.set(f32::NAN, Timestamp::from_ns(10)));
        assert_eq!(trigger.value(), 1.0);
        let (_, stick) = table.create("/input/joystick/x", ComponentKind::ScalarTwoSided);
        stick.set(-3.0, Timestamp::ZERO);
        assert_eq!(stick.value(), -1.0);
        let (_, a) = table.create("/input/a/click", ComponentKind::Boolean);
        a.set(1.0, Timestamp::ZERO);
        assert!(a.pressed());
    }

    #[test]
    fn a_short_skeleton_keeps_the_other_bones() {
        let table = ComponentTable::default();
        let (_, hand) = table.create("/input/skeleton/left", ComponentKind::Skeleton);
        assert!(hand.skeleton().is_none());
        let moved = BoneTransform { position: [0.1, 0.2, 0.3], rotation: [0.0, 0.0, 0.0, 1.0] };
        hand.set_skeleton(true, &[moved], Timestamp::from_ns(1));
        let skeleton = hand.skeleton().unwrap();
        assert_eq!(skeleton.with_controller.len(), BONE_COUNT);
        assert_eq!(skeleton.with_controller[0], moved);
        assert_eq!(skeleton.with_controller[1], BoneTransform::default());
        assert_eq!(skeleton.without_controller[0], BoneTransform::default());
    }

    #[test]
    fn short_names_map_to_steamvr_paths() {
        assert_eq!(button_path("trigger"), "/input/trigger/click");
        assert_eq!(button_path("menu"), "/input/application_menu/click");
        assert_eq!(button_path("/input/b/touch"), "/input/b/touch");
        assert_eq!(axis_path("trigger"), "/input/trigger/value");
        assert_eq!(axis_path("trackpad_x"), "/input/trackpad/x");
        assert_eq!(axis_path("thumbstick_y"), "/input/joystick/y");
        assert_eq!(axis_kind("/input/joystick/y"), ComponentKind::ScalarTwoSided);
        assert_eq!(axis_kind("/input/trigger/value"), ComponentKind::ScalarOneSided);
    }
}
