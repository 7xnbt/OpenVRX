//! What the controllers do, read from the runtime's shared memory.
//!
//! Drivers name the same thing differently: a Vive wand has a trackpad, an
//! Index controller a stick and a trackpad, others a joystick.  Here they all
//! become the same few things a pointer needs.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use glam::Vec2;
use openvrx_client::RuntimeLink;
use openvrx_core::components::{ComponentInfo, ComponentKind, HapticEvent};
use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::{DeviceBlock, Placement, DEVICE_CONNECTED, DEVICE_POSE_VALID, MAX_COMPONENTS, MAX_DEVICES, MAX_OFFSETS};

use crate::geometry::Ray;

/// OpenVR's device class of controllers.
const CONTROLLER: u32 = 2;
/// The trigger counts as pulled from here on ...
const PULLED: f32 = 0.75;
/// ... until it is let go to here.
const LET_GO: f32 = 0.55;

/// Where a controller has what.
#[derive(Debug, Clone, Default, PartialEq)]
struct Parts {
    trigger_click: Option<usize>,
    trigger_value: Option<usize>,
    /// Buttons that act like the right mouse button.
    secondary: Vec<usize>,
    stick: Option<[usize; 2]>,
    pad: Option<[usize; 3]>,
    /// Number of the pose that is the tip, among the poses.
    tip: Option<usize>,
    vibrates: bool,
}

impl Parts {
    fn find(components: &[ComponentInfo]) -> Self {
        let find = |path: &str| components.iter().position(|c| c.path == path).filter(|i| *i < MAX_COMPONENTS);
        let any = |paths: &[&str]| paths.iter().find_map(|p| find(p));
        let pair = |stem: &str| Some([find(&format!("{stem}/x"))?, find(&format!("{stem}/y"))?]);
        let mut poses = components.iter().filter(|c| c.kind == ComponentKind::Pose);
        Self {
            trigger_click: any(&["/input/trigger/click", "/input/select/click", "/input/pinch/click"]),
            trigger_value: any(&["/input/trigger/value", "/input/select/value", "/input/pinch/value"]),
            secondary: ["/input/application_menu/click", "/input/menu/click", "/input/b/click", "/input/y/click"]
                .iter()
                .filter_map(|p| find(p))
                .collect(),
            stick: pair("/input/thumbstick").or_else(|| pair("/input/joystick")),
            pad: pair("/input/trackpad").and_then(|[x, y]| Some([x, y, find("/input/trackpad/touch")?])),
            tip: poses.position(|c| c.path == "/pose/tip").filter(|i| *i < MAX_OFFSETS),
            vibrates: components.iter().any(|c| c.kind == ComponentKind::Haptic),
        }
    }
}

/// What a hand does at a moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HandState {
    /// The controller's device index.
    pub device: u32,
    /// The controller's own pose in the tracking space.
    pub pose: Placement,
    /// Where it was measured last, in the tracking space, without guessing
    /// where it will be; `None` while it isn't tracked well.
    pub measured: Option<Placement>,
    /// Where it points; `None` while it isn't tracked.
    pub ray: Option<Ray>,
    /// The trigger is pulled far enough to be a click.
    pub trigger: bool,
    /// How far the trigger is pulled, 0 to 1.
    pub squeeze: f32,
    /// The button that acts as the right mouse button is down.
    pub secondary: bool,
    /// The controller has a stick.
    pub has_stick: bool,
    /// The stick, -1 to 1, y up.
    pub stick: Vec2,
    /// The finger on the trackpad, -1 to 1, y up.
    pub pad: Option<Vec2>,
}

/// A controller and what is known about it.
struct Controller {
    device: u32,
    /// What its parts were worked out from.
    detail: Arc<DeviceDetail>,
    parts: Parts,
    trigger: bool,
}

/// The controllers.
#[derive(Default)]
pub struct Hands {
    controllers: Vec<Controller>,
}

/// The value of a component; `None` while the driver says nothing of it.
pub(crate) fn read(block: &DeviceBlock, component: Option<usize>) -> Option<f32> {
    let cell = block.components.get(component?)?;
    let value = f32::from_bits(cell.value.load(Ordering::Acquire));
    (cell.active.load(Ordering::Acquire) != 0 && value.is_finite()).then_some(value)
}

/// With some play, so that a half-pulled trigger doesn't flutter.
fn is_pulled(before: bool, click: Option<f32>, value: Option<f32>) -> bool {
    let clicked = click.is_some_and(|c| c > 0.5);
    match value {
        Some(value) => clicked || value > if before { LET_GO } else { PULLED },
        None => clicked,
    }
}

impl Hands {
    /// Read every controller, as it will be at `time_ns`.
    pub fn read(&mut self, link: &RuntimeLink, time_ns: u64) -> Vec<HandState> {
        let mut states = Vec::new();
        for device in 0..MAX_DEVICES as u32 {
            let block = &link.block().devices[device as usize];
            let pose = block.pose.load();
            if block.class.load(Ordering::Acquire) != CONTROLLER || !pose.has(DEVICE_CONNECTED) {
                self.controllers.retain(|c| c.device != device);
                continue;
            }
            let Some(controller) = self.controller(link, device) else { continue };
            let click = read(block, controller.parts.trigger_click);
            let value = read(block, controller.parts.trigger_value);
            controller.trigger = is_pulled(controller.trigger, click, value);
            let parts = &controller.parts;
            // Some drivers say nothing of an axis until it moves.
            let pair = |[x, y]: [usize; 2]| match (read(block, Some(x)), read(block, Some(y))) {
                (None, None) => None,
                (x, y) => Some(Vec2::new(x.unwrap_or(0.0), y.unwrap_or(0.0)).clamp(Vec2::NEG_ONE, Vec2::ONE)),
            };
            let placement = pose.predict(time_ns);
            let tip = parts
                .tip
                .map(|n| block.offsets[n].load())
                .map_or(Placement::default(), |offset| Placement { position: offset.position, orientation: offset.rotation });
            let tracked = pose.has(DEVICE_POSE_VALID) && placement.is_finite() && tip.is_finite();
            states.push(HandState {
                device,
                pose: placement,
                measured: pose.measured(),
                ray: tracked.then(|| Ray::along(&placement.then(&tip))),
                trigger: controller.trigger,
                squeeze: value.or(click).unwrap_or(0.0).clamp(0.0, 1.0),
                secondary: parts.secondary.iter().any(|c| read(block, Some(*c)).is_some_and(|v| v > 0.5)),
                has_stick: parts.stick.is_some(),
                stick: parts.stick.and_then(pair).unwrap_or(Vec2::ZERO),
                pad: parts.pad.filter(|[_, _, touch]| read(block, Some(*touch)).is_some_and(|t| t > 0.5)).and_then(|[x, y, _]| pair([x, y])),
            });
        }
        states
    }

    /// What is known about a controller, worked out again when it changed.
    fn controller(&mut self, link: &RuntimeLink, device: u32) -> Option<&mut Controller> {
        // Cheap: the runtime is only asked when something changed.
        let detail = link.device(device)?;
        let at = match self.controllers.iter().position(|c| c.device == device) {
            Some(at) => at,
            None => {
                self.controllers.push(Controller { device, parts: Parts::find(&detail.components), detail: Arc::clone(&detail), trigger: false });
                self.controllers.len() - 1
            }
        };
        let controller = self.controllers.get_mut(at)?;
        if !Arc::ptr_eq(&controller.detail, &detail) {
            (controller.parts, controller.detail) = (Parts::find(&detail.components), detail);
        }
        Some(controller)
    }

    /// Vibrate a controller, if it can.
    pub fn vibrate(&self, link: &RuntimeLink, device: u32, event: HapticEvent) {
        if self.controllers.iter().any(|c| c.device == device && c.parts.vibrates) {
            if let Err(error) = link.trigger_haptic(device, None, event) {
                tracing::debug!(device, %error, "no vibration");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn components(paths: &[(&str, ComponentKind)]) -> Vec<ComponentInfo> {
        paths.iter().map(|(path, kind)| ComponentInfo { path: (*path).into(), kind: *kind }).collect()
    }

    #[test]
    fn controllers_of_every_kind_have_what_a_pointer_needs() {
        use ComponentKind::{Boolean, Haptic, Pose, ScalarOneSided, ScalarTwoSided, Skeleton};
        let wand = Parts::find(&components(&[
            ("/input/system/click", Boolean),
            ("/input/grip/click", Boolean),
            ("/input/application_menu/click", Boolean),
            ("/input/trigger/click", Boolean),
            ("/input/trigger/value", ScalarOneSided),
            ("/input/trackpad/x", ScalarTwoSided),
            ("/input/trackpad/y", ScalarTwoSided),
            ("/input/trackpad/click", Boolean),
            ("/input/trackpad/touch", Boolean),
            ("/output/haptic", Haptic),
            ("/pose/raw", Pose),
            ("/input/skeleton/left", Skeleton),
            ("/pose/tip", Pose),
        ]));
        let expected = Parts {
            trigger_click: Some(3),
            trigger_value: Some(4),
            secondary: vec![2],
            stick: None,
            pad: Some([5, 6, 8]),
            tip: Some(1),
            vibrates: true,
        };
        assert_eq!(wand, expected);

        let joystick = Parts::find(&components(&[
            ("/input/joystick/x", ScalarTwoSided),
            ("/input/joystick/y", ScalarTwoSided),
            ("/input/y/click", Boolean),
            ("/input/trigger/value", ScalarOneSided),
        ]));
        assert_eq!((joystick.stick, joystick.secondary, joystick.trigger_value), (Some([0, 1]), vec![2], Some(3)));
        assert!(!joystick.vibrates && joystick.tip.is_none() && joystick.trigger_click.is_none());
        assert_eq!(Parts::find(&[]), Parts::default());
    }

    #[test]
    fn a_half_pulled_trigger_does_not_flutter() {
        assert!(!is_pulled(false, Some(0.0), Some(0.7)));
        assert!(is_pulled(false, Some(0.0), Some(0.8)));
        assert!(is_pulled(true, Some(0.0), Some(0.6)));
        assert!(!is_pulled(true, Some(0.0), Some(0.5)));
        // Triggers without a value, and ones whose click comes first.
        assert!(is_pulled(false, Some(1.0), None) && !is_pulled(true, Some(0.0), None));
        assert!(is_pulled(false, Some(1.0), Some(0.2)));
    }
}
