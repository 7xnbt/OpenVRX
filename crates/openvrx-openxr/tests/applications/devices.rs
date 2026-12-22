//! Controllers of other makers, and trackers: the test runtime has two Index
//! controllers only.
//!
//! What they are called and have on them is what their drivers for SteamVR
//! say, or the ones that stand in for those.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use openvrx_core::components::{ComponentKind, HapticEvent};
use openvrx_core::device::{DeviceClass, DeviceDescriptor, DeviceId, Handedness};
use openvrx_core::error::OpenResult;
use openvrx_core::pose::Pose;
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::provider::{DeviceProvider, ProviderContext, ProviderInfo};
use openvrx_core::registry::DeviceEntry;
use openvrx_sessions::testing::Vibration;

/// A kind of controller.
struct Kind {
    /// Its type, as the driver calls it.
    name: &'static str,
    /// Inputs of both, then those that only the left and the right one have.
    inputs: [&'static str; 3],
}

const fn kind(name: &'static str, both: &'static str, left: &'static str, right: &'static str) -> Kind {
    Kind { name, inputs: [both, left, right] }
}

const TRACKER: &str = "vive_tracker";

/// Every kind that can be had.
const KINDS: &[Kind] = &[
    kind(
        "knuckles",
        "system/click system/touch a/click a/touch b/click b/touch trigger/click trigger/touch trigger/value trackpad/x trackpad/y \
         trackpad/force trackpad/touch grip/force grip/value grip/touch thumbstick/x thumbstick/y thumbstick/click thumbstick/touch",
        "",
        "",
    ),
    kind(
        "vive_controller",
        "system/click application_menu/click grip/click trigger/click trigger/value trackpad/x trackpad/y trackpad/click trackpad/touch",
        "",
        "",
    ),
    kind(
        "oculus_touch",
        "joystick/x joystick/y joystick/click joystick/touch trigger/value trigger/touch grip/value grip/touch thumbrest/touch",
        "x/click x/touch y/click y/touch system/click",
        "a/click a/touch b/click b/touch",
    ),
    kind(
        "pico_controller",
        "joystick/x joystick/y joystick/click joystick/touch trigger/value trigger/touch grip/value grip/touch",
        "x/click x/touch y/click y/touch application_menu/click",
        "a/click a/touch b/click b/touch",
    ),
    kind(
        "holographic_controller",
        "system/click application_menu/click grip/click trigger/value trackpad/x trackpad/y trackpad/click trackpad/touch joystick/x \
         joystick/y joystick/click",
        "",
        "",
    ),
    kind(
        "hpmotioncontroller",
        "system/click application_menu/click grip/click grip/value grip/touch trigger/value joystick/x joystick/y joystick/click",
        "x/click y/click",
        "a/click b/click",
    ),
    kind(
        "vive_cosmos_controller",
        "system/click grip/click trigger/click trigger/value joystick/x joystick/y joystick/click joystick/touch bumper/click",
        "x/click y/click application_menu/click",
        "a/click b/click",
    ),
    kind(
        "vive_focus3_controller",
        "joystick/x joystick/y joystick/click joystick/touch trigger/click trigger/value trigger/touch grip/click grip/value grip/touch \
         thumbrest/touch",
        "x/click y/click application_menu/click",
        "a/click b/click system/click",
    ),
    kind(
        "playstation_vr2_sense",
        "joystick/x joystick/y joystick/click joystick/touch trigger_sensor/value trigger_sensor/click trigger_sensor/touch \
         grip_sensor/value grip_sensor/click",
        "square/click triangle/click create/click",
        "cross/click circle/click options/click",
    ),
    // Nobody has heard of these two.
    kind("new_controller", "trigger/value grip/value thumbstick/x thumbstick/y thumbstick/click menu/click", "x/click y/click", "a/click b/click"),
    kind("old_controller", "trigger/click trackpad/x trackpad/y trackpad/click grip/click", "", ""),
    kind(TRACKER, "trigger/click trigger/value trackpad/click grip/click application_menu/click system/click", "", ""),
];

impl Kind {
    /// The kind with this name.  Trackers have the name of their role
    /// behind it.
    fn named(name: &str) -> Option<&'static Self> {
        KINDS.iter().find(|kind| kind.name == name || (kind.name == TRACKER && name.starts_with(TRACKER)))
    }

    /// Paths of the inputs for a hand.
    fn paths(&self, hand: Option<Handedness>) -> impl Iterator<Item = String> {
        let [both, left, right] = self.inputs;
        let own = match hand {
            Some(Handedness::Left) => left,
            Some(Handedness::Right) => right,
            _ => "",
        };
        both.split_whitespace().chain(own.split_whitespace()).map(|path| format!("/input/{path}"))
    }
}

fn kind_of(path: &str) -> ComponentKind {
    match path.rsplit('/').next() {
        Some("x" | "y") => ComponentKind::ScalarTwoSided,
        Some("value" | "force") => ComponentKind::ScalarOneSided,
        _ => ComponentKind::Boolean,
    }
}

/// The driver of these devices.
#[derive(Default)]
pub struct Devices {
    context: Mutex<Option<ProviderContext>>,
    /// By the device's number in the registry.
    entries: Mutex<HashMap<u32, Arc<DeviceEntry>>>,
    vibrations: Mutex<Vec<Vibration>>,
}

impl ProviderInfo for Devices {
    fn provider_id(&self) -> &str {
        "test-devices"
    }
    fn display_name(&self) -> &str {
        "More test devices"
    }
    fn version(&self) -> (u16, u16, u16) {
        (1, 0, 0)
    }
    fn is_simulation(&self) -> bool {
        true
    }
}

impl DeviceProvider for Devices {
    fn start(&self, context: &ProviderContext) -> OpenResult<()> {
        *self.context.lock().unwrap() = Some(context.clone());
        Ok(())
    }

    fn stop(&self) {}

    fn supports_class(&self, _class: DeviceClass) -> bool {
        true
    }

    fn trigger_haptic(&self, id: DeviceId, component: Option<u32>, event: HapticEvent) -> bool {
        let Some(device) = self.entries.lock().unwrap().get(&id.0).and_then(|entry| entry.tracked_index()) else { return false };
        self.vibrations.lock().unwrap().push(Vibration { device, component, event });
        true
    }
}

impl Devices {
    /// Let the sensor in the headset say whether somebody wears it.  There
    /// is none before the first time.
    pub fn set_worn(&self, headset: &DeviceEntry, worn: bool) -> Result<(), String> {
        let context = self.context.lock().unwrap().clone().ok_or("the driver hasn't started")?;
        context.set_property(headset.id(), prop::CONTAINS_PROXIMITY_SENSOR, PropertyValue::bool(true));
        let (sensor, _) = headset.components().create("/proximity", ComponentKind::Boolean);
        headset.set_component(sensor, f32::from(u8::from(worn)), context.now());
        Ok(())
    }

    /// Turn a device on.  Returns its index.  `hand` is none for something
    /// that fits either, and `skeleton` adds the bones of a hand.
    pub fn add(&self, name: &str, serial: &str, hand: Option<Handedness>, skeleton: bool) -> Result<u32, String> {
        let kind = Kind::named(name).ok_or_else(|| format!("there is no {name}"))?;
        let context = self.context.lock().unwrap().clone().ok_or("the driver hasn't started")?;
        let descriptor = DeviceDescriptor {
            id: DeviceId::INVALID,
            class: if kind.name == TRACKER { DeviceClass::GenericTracker } else { DeviceClass::Controller },
            serial: serial.into(),
            model: "Something".into(),
            manufacturer: "OpenVRX".into(),
            tracking_system: "test".into(),
            provider: self.provider_id().into(),
            firmware: "1".into(),
            interfaces: vec![],
            autospawn: true,
            handedness: hand,
            appearance: Default::default(),
        };
        let entry = context.register_device(descriptor).map_err(|error| error.to_string())?;
        context.set_property(entry.id(), prop::CONTROLLER_TYPE, PropertyValue::string(name));
        for path in kind.paths(hand) {
            let (index, _) = entry.components().create(&path, kind_of(&path));
            entry.set_component(index, 0.0, context.now());
        }
        for pose in ["/pose/raw", "/pose/tip", "/pose/grip"] {
            entry.components().create(pose, ComponentKind::Pose);
        }
        entry.components().create("/output/haptic", ComponentKind::Haptic);
        if skeleton {
            let side = if hand == Some(Handedness::Left) { "left" } else { "right" };
            entry.components().create(&format!("/input/skeleton/{side}"), ComponentKind::Skeleton);
        }
        context.publish_pose(entry.id(), Pose { timestamp: context.now(), ..Pose::identity_valid() });
        context.set_connected(entry.id(), true);
        let index = entry.tracked_index().ok_or("it has no index")?;
        self.entries.lock().unwrap().insert(entry.id().0, entry);
        Ok(index)
    }

    /// Every vibration of these devices so far.
    pub fn vibrations(&self) -> Vec<Vibration> {
        self.vibrations.lock().unwrap().clone()
    }
}
