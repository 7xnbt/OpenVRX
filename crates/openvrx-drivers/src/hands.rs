//! Which hand holds a controller that fits both, as SteamVR decides it.
//!
//! Some controllers say which hand they are for: Index controllers and
//! Touch controllers give `Prop_ControllerRoleHint_Int32` as
//! `TrackedControllerRole_LeftHand` or `_RightHand`.  Others fit either hand
//! and say `TrackedControllerRole_Invalid`, or nothing: the Vive's wands are
//! like that.  SteamVR gives those a hand itself, and programs only ever see
//! controllers with a hand: a program that asks for the left hand's
//! controller, or whose bindings are for `/user/hand/left`, finds nothing
//! otherwise.
//!
//! OpenVRX does the same here.  What the driver says is kept aside, the way
//! [`crate::roles`] keeps a tracker's kind, and while such a controller has a
//! hand, the hand goes into the registry in place of the driver's hint.
//!
//! How the hand is chosen:
//!
//! - a hand that a controller made for it holds is never given to another;
//! - one controller alone gets the right hand, or the hand that is free;
//! - two get their hands by where they are, seen from the headset: the one
//!   further left is the left hand.  While that can't be seen (one isn't
//!   tracked, or the headset isn't), they get them in the order the driver
//!   added them, and are looked at again once both are seen apart;
//! - once seen apart they keep their hands, so that crossing the arms
//!   doesn't swap them.  A controller that was off and comes back keeps its
//!   hand if it is still free, and the two are looked at again.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use openvrx_core::device::{DeviceClass, DeviceId};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::registry::DeviceEntry;

use crate::device::{property_changed, DriverDevice};
use crate::driver::{Run, Shared};
use crate::sync::lock;

/// `ETrackedControllerRole`.
pub const LEFT: i32 = 1;
pub const RIGHT: i32 = 2;

/// How far apart, sideways, two controllers must be to tell which is left.
const APART_M: f32 = 0.12;

/// How often controllers are looked at, at most.
const EVERY_NS: u64 = 200_000_000;

/// The hands given to controllers that fit both.
#[derive(Debug, Default)]
pub(crate) struct Hands {
    state: Mutex<State>,
    /// When they were looked at last, in nanoseconds.
    looked_ns: AtomicU64,
}

#[derive(Debug, Default)]
struct State {
    /// By device: the driver's own hint, `None` while it has given none.
    own: HashMap<DeviceId, Option<PropertyValue>>,
    /// By device: the hand it has, and whether that was chosen by seeing
    /// where it is.
    given: HashMap<DeviceId, (i32, bool)>,
}

/// Whether a driver's hint means "either hand".
fn fits_both(own: Option<&PropertyValue>) -> bool {
    matches!(own.and_then(PropertyValue::as_int32), None | Some(0))
}

impl Hands {
    /// The driver writes a device's role hint: `publish` gets what goes into
    /// the registry.
    pub fn driver_writes<R>(&self, entry: &DeviceEntry, value: Option<PropertyValue>, publish: impl FnOnce(Option<PropertyValue>) -> R) -> R {
        let mut state = lock(&self.state);
        state.own.insert(entry.id(), value.clone());
        let given = state.given.get(&entry.id()).map(|(hand, _)| *hand);
        publish(published(entry, value.as_ref(), given))
    }

    /// The device is gone.
    pub fn forget(&self, id: DeviceId) {
        let mut state = lock(&self.state);
        state.own.remove(&id);
        state.given.remove(&id);
    }

    /// Look at the controllers, if it's time: some may need a hand, or have
    /// been seen apart for the first time.  Called with every controller's
    /// pose, on the driver's thread.
    pub fn look(&self, shared: &Shared, now_ns: u64) {
        let last = self.looked_ns.load(Ordering::Acquire);
        if now_ns.saturating_sub(last) < EVERY_NS || self.looked_ns.compare_exchange(last, now_ns, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        self.look_now(shared);
    }

    /// Look at the controllers now.
    pub fn look_now(&self, shared: &Shared) {
        let mut devices: Vec<(Arc<Run>, Arc<DriverDevice>)> = Vec::new();
        for driver in &shared.drivers {
            let Some(run) = driver.run() else { continue };
            for device in run.devices() {
                devices.push((Arc::clone(&run), device));
            }
        }
        let head = devices
            .iter()
            .find(|(_, device)| device.class == DeviceClass::HeadMountedDisplay && device.active())
            .map(|(_, device)| device.entry.pose())
            .filter(|pose| pose.result == TrackingResult::Valid);
        let changes = {
            let mut state = lock(&self.state);
            let controllers: Vec<Controller> = devices
                .iter()
                .filter(|(_, device)| device.class == DeviceClass::Controller && device.active() && device.entry.connected())
                .map(|(_, device)| {
                    let own = state.own.get(&device.id).cloned().flatten();
                    let pose = device.entry.pose();
                    Controller {
                        id: device.id,
                        made_for: own.as_ref().and_then(PropertyValue::as_int32).filter(|_| !fits_both(own.as_ref())),
                        side: head.as_ref().filter(|_| pose.result == TrackingResult::Valid).map(|head| side(head, &pose)),
                    }
                })
                .collect();
            let before = state.given.clone();
            choose(&controllers, &mut state.given);
            let mut changes: Vec<DeviceId> = state.given.iter().filter(|(id, now)| before.get(id).map(|b| b.0) != Some(now.0)).map(|(id, _)| *id).collect();
            changes.extend(before.keys().filter(|id| !state.given.contains_key(id)));
            changes
                .into_iter()
                .map(|id| {
                    let own = state.own.get(&id).cloned().flatten();
                    (id, own, state.given.get(&id).map(|(hand, _)| *hand))
                })
                .collect::<Vec<_>>()
        };
        for (id, own, given) in changes {
            let Some((run, device)) = devices.iter().find(|(_, device)| device.id == id) else { continue };
            tracing::info!(serial = device.entry.descriptor().serial, hand = given.map(hand_name), "a controller that fits both hands is given a hand");
            put(shared, run, &device.entry, device.index, published(&device.entry, own.as_ref(), given));
        }
    }
}

fn hand_name(hand: i32) -> &'static str {
    if hand == LEFT {
        "left"
    } else {
        "right"
    }
}

/// How far to the right of the headset a controller is, in metres.
fn side(head: &Pose, controller: &Pose) -> f32 {
    (head.orientation.inverse() * (controller.position - head.position)).x
}

/// A connected controller, as hands are chosen.
#[derive(Debug, Clone, Copy)]
struct Controller {
    id: DeviceId,
    /// The hand it is made for, if it is made for one (or is no hand's).
    made_for: Option<i32>,
    /// How far to the right of the headset it is, while both are tracked.
    side: Option<f32>,
}

/// Give hands to controllers that fit both.  `given` keeps what they have,
/// and whether that was chosen by seeing them apart; `controllers` are those
/// connected now, in the order their drivers added them.
fn choose(controllers: &[Controller], given: &mut HashMap<DeviceId, (i32, bool)>) {
    let taken: Vec<i32> = controllers.iter().filter_map(|c| c.made_for).collect();
    let free: Vec<&Controller> = controllers.iter().filter(|c| c.made_for.is_none()).collect();
    // Those that are gone, or no longer fit both, have no hand from here.
    given.retain(|id, _| free.iter().any(|c| c.id == *id));
    // Nor a hand that is taken, or that another has too.
    let mut held: Vec<i32> = Vec::new();
    for c in &free {
        if let Some((hand, _)) = given.get(&c.id).copied() {
            if taken.contains(&hand) || held.contains(&hand) {
                given.remove(&c.id);
            } else {
                held.push(hand);
            }
        }
    }
    // Those without a hand get one that is free: the right hand first.
    for c in &free {
        if given.contains_key(&c.id) {
            continue;
        }
        let Some(hand) = [RIGHT, LEFT].into_iter().find(|hand| !taken.contains(hand) && !held.contains(hand)) else { break };
        held.push(hand);
        given.insert(c.id, (hand, false));
    }
    // Two that share the hands: by where they are, until they were seen.
    if let [a, b] = free.as_slice() {
        let (Some(&(hand_a, seen_a)), Some(&(_, seen_b))) = (given.get(&a.id), given.get(&b.id)) else { return };
        if seen_a && seen_b {
            return;
        }
        let (Some(side_a), Some(side_b)) = (a.side, b.side) else { return };
        if (side_a - side_b).abs() < APART_M {
            return;
        }
        let a_hand = if side_a < side_b { LEFT } else { RIGHT };
        let b_hand = if a_hand == LEFT { RIGHT } else { LEFT };
        if a_hand != hand_a {
            tracing::info!("the controllers were in each other's hands; they are swapped");
        }
        given.insert(a.id, (a_hand, true));
        given.insert(b.id, (b_hand, true));
    }
}

/// What goes into the registry as the role hint of a device whose driver
/// gave `own`, and that was given `hand`.
fn published(entry: &DeviceEntry, own: Option<&PropertyValue>, hand: Option<i32>) -> Option<PropertyValue> {
    match hand {
        Some(hand) if entry.descriptor().class == DeviceClass::Controller && fits_both(own) => Some(PropertyValue::int32(hand)),
        _ => own.cloned(),
    }
}

/// Put the hint into the registry, if it isn't there already, and tell
/// whoever needs to know.
fn put(shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32, value: Option<PropertyValue>) {
    if entry.with_properties(|properties| properties.get(prop::CONTROLLER_ROLE_HINT) == value.as_ref()) {
        return;
    }
    match value {
        Some(value) => entry.set_property(prop::CONTROLLER_ROLE_HINT, value, run.context.events()),
        None => entry.erase_property(prop::CONTROLLER_ROLE_HINT, run.context.events()),
    }
    property_changed(shared, run, entry, index, prop::CONTROLLER_ROLE_HINT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> DeviceId {
        DeviceId(n)
    }

    fn wand(n: u32, side: Option<f32>) -> Controller {
        Controller { id: id(n), made_for: None, side }
    }

    #[test]
    fn one_wand_is_the_right_hand_and_the_second_the_left() {
        let mut given = HashMap::new();
        choose(&[wand(1, None)], &mut given);
        assert_eq!(given[&id(1)], (RIGHT, false));
        choose(&[wand(1, None), wand(2, None)], &mut given);
        assert_eq!((given[&id(1)].0, given[&id(2)].0), (RIGHT, LEFT));
    }

    #[test]
    fn two_wands_seen_apart_get_their_hands_by_where_they_are_and_keep_them() {
        let mut given = HashMap::new();
        choose(&[wand(1, Some(-0.3)), wand(2, Some(0.3))], &mut given);
        assert_eq!((given[&id(1)], given[&id(2)]), ((LEFT, true), (RIGHT, true)));
        // Crossed arms change nothing.
        choose(&[wand(1, Some(0.3)), wand(2, Some(-0.3))], &mut given);
        assert_eq!((given[&id(1)].0, given[&id(2)].0), (LEFT, RIGHT));
    }

    #[test]
    fn wands_too_close_together_wait_until_they_are_apart() {
        let mut given = HashMap::new();
        choose(&[wand(1, Some(0.02)), wand(2, Some(-0.02))], &mut given);
        assert_eq!((given[&id(1)], given[&id(2)]), ((RIGHT, false), (LEFT, false)));
        choose(&[wand(1, Some(-0.25)), wand(2, Some(0.25))], &mut given);
        assert_eq!((given[&id(1)], given[&id(2)]), ((LEFT, true), (RIGHT, true)));
    }

    #[test]
    fn a_hand_a_controller_is_made_for_is_never_given() {
        let mut given = HashMap::new();
        let knuckle = Controller { id: id(1), made_for: Some(RIGHT), side: Some(0.3) };
        choose(&[knuckle, wand(2, Some(-0.3))], &mut given);
        assert_eq!(given.get(&id(1)), None);
        assert_eq!(given[&id(2)].0, LEFT);
    }

    #[test]
    fn a_wand_that_comes_back_keeps_its_hand_and_one_that_goes_loses_it() {
        let mut given = HashMap::new();
        choose(&[wand(1, Some(-0.3)), wand(2, Some(0.3))], &mut given);
        choose(&[wand(2, Some(0.3))], &mut given);
        assert_eq!(given.get(&id(1)), None);
        assert_eq!(given[&id(2)].0, RIGHT);
        choose(&[wand(1, None), wand(2, Some(0.3))], &mut given);
        assert_eq!((given[&id(1)].0, given[&id(2)].0), (LEFT, RIGHT));
    }

    #[test]
    fn a_treadmill_or_a_stylus_is_no_hand() {
        assert!(fits_both(None));
        assert!(fits_both(Some(&PropertyValue::int32(0))));
        assert!(!fits_both(Some(&PropertyValue::int32(4))));
    }
}
