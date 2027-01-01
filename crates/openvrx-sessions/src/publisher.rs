//! What the devices do, for every program to read.
//!
//! Poses and buttons are copied into shared memory by the thread they arrive
//! on ([`DeviceObserver`]), so a program that asks gets a pose that is
//! microseconds old.  Everything slower (devices coming and going,
//! properties, batteries) is looked after by [`StatePublisher::refresh`],
//! which the runtime calls every few milliseconds.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use openvrx_core::components::{BoneTransform, Component, ComponentKind, BONE_COUNT};
use openvrx_core::device::{BatteryStatus, DeviceClass, DeviceId};
use openvrx_core::display::{DisplayGeometry, HeadsetDisplay};
use openvrx_core::events::EventBus;
use openvrx_core::pose::Pose;
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::registry::{DeviceEntry, DeviceObserver, DeviceRegistry};
use openvrx_core::time::{shared_now_ns, SystemClock, Timestamp};
use openvrx_ipc::events;
use openvrx_ipc::shared::{
    AppEvent, DeviceBlock, DevicePose, HandBones, Placement, RoomOrigins, RuntimeBlock, SharedBlock, DEVICE_ACTIVE, DEVICE_CONNECTED,
    DEVICE_POSE_VALID, IN_USE_NS, MAX_COMPONENTS, MAX_DEVICES, RUNTIME_HEADSET_WORN,
};
use openvrx_room_setup::RoomSetup;

use crate::lock;

/// The button that opens the dashboard.
const SYSTEM_BUTTON: &str = "/input/system/click";
/// The sensor between the lenses.
const PROXIMITY_SENSOR: &str = "/proximity";
/// A longer press of the system button means something else to the driver
/// (turning the controller off, usually).
const SHORT_PRESS_NS: u64 = 500_000_000;
/// A device that moved or turned further than this is being used; less is
/// the noise of tracking.
const MOVED_M: f32 = 0.005;
const TURNED_RAD: f32 = 0.01;

/// What is known about the device at one index.
#[derive(Default)]
struct Slot {
    owner: Option<DeviceId>,
    /// The device was removed.  Its driver may not know yet.
    gone: bool,
    /// Programs can see it.
    present: bool,
    connected: bool,
    activated: bool,
    property_generation: u32,
    components: usize,
    /// The components that are poses, in order.
    offsets: Vec<u32>,
    display: Option<(Arc<dyn HeadsetDisplay>, Arc<DisplayGeometry>)>,
    battery: Option<BatteryStatus>,
    in_use: bool,
    /// Where it was when it last counted as moved.
    resting: Placement,
    system_pressed_ns: Option<u64>,
    /// What the proximity sensor says, if there is one.
    worn: Option<bool>,
}

impl Slot {
    fn learn_components(&mut self, device: &DeviceEntry) {
        let components = device.components().all();
        self.components = components.len();
        self.offsets = components.iter().enumerate().filter(|(_, c)| c.kind == ComponentKind::Pose).map(|(i, _)| i as u32).collect();
    }
}

/// Keeps the [`RuntimeBlock`] up to date.
pub struct StatePublisher {
    block: Arc<SharedBlock<RuntimeBlock>>,
    clock: SystemClock,
    slots: Vec<Mutex<Slot>>,
    /// The ring takes one writer at a time.
    ring: Mutex<()>,
    system_presses: AtomicU32,
    property_events: AtomicU64,
    /// The headset lay still for longer than the user allows; it then
    /// counts as not worn, as when its proximity sensor says so.
    headset_idle: AtomicBool,
}

fn class_number(device: &DeviceEntry) -> u32 {
    let property = device.property(prop::DEVICE_CLASS).and_then(|v| v.as_int32()).and_then(|v| u32::try_from(v).ok());
    property.unwrap_or(match device.descriptor().class {
        DeviceClass::HeadMountedDisplay => 1,
        DeviceClass::Controller => 2,
        DeviceClass::GenericTracker => 3,
        DeviceClass::TrackingReference => 4,
        DeviceClass::DisplayRedirect => 5,
        DeviceClass::Accessory | DeviceClass::Unclassified => 0,
    })
}

fn bones(from: &[BoneTransform]) -> HandBones {
    let mut hand = [BoneTransform::default(); BONE_COUNT];
    for (to, from) in hand.iter_mut().zip(from) {
        *to = *from;
    }
    HandBones(hand)
}

impl StatePublisher {
    /// Fill `block`, which no other process writes.
    pub fn new(block: Arc<SharedBlock<RuntimeBlock>>) -> Self {
        for device in &block.devices {
            device.battery.store((-1f32).to_bits(), Ordering::Relaxed);
        }
        block.daemon_pid.store(std::process::id(), Ordering::Relaxed);
        Self {
            block,
            clock: SystemClock::new(),
            slots: (0..MAX_DEVICES).map(|_| Mutex::default()).collect(),
            ring: Mutex::new(()),
            system_presses: AtomicU32::new(0),
            property_events: AtomicU64::new(0),
            headset_idle: AtomicBool::new(false),
        }
    }

    /// Whether the headset has lain still for too long.  Programs then see
    /// it as not worn: OpenVR's `ShouldApplicationPause` and OpenXR's user
    /// presence follow, from the next refresh on.
    pub fn set_headset_idle(&self, idle: bool) {
        self.headset_idle.store(idle, Ordering::Release);
    }

    /// The block.
    pub fn block(&self) -> &Arc<SharedBlock<RuntimeBlock>> {
        &self.block
    }

    /// The headset's display, or what the compositor says about it, is
    /// another one: programs have to ask again.
    pub fn display_changed(&self) {
        self.block.display_generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Show that the runtime is alive.
    pub fn beat(&self) {
        self.block.heartbeat_ns.store(shared_now_ns(), Ordering::Release);
    }

    /// Set or clear one of the `RUNTIME_*` flags.
    pub fn set_flag(&self, flag: u32, on: bool) {
        if on {
            self.block.flags.fetch_or(flag, Ordering::AcqRel);
        } else {
            self.block.flags.fetch_and(!flag, Ordering::AcqRel);
        }
    }

    /// Tell programs that something happened.
    pub fn announce(&self, event: AppEvent) {
        let _one_at_a_time = lock(&self.ring);
        self.block.events.push(AppEvent { at_ns: shared_now_ns(), ..event });
    }

    /// Something happened that has nothing to do with a device.
    pub fn announce_kind(&self, kind: u32) {
        self.announce(AppEvent { kind, device: u32::MAX, ..Default::default() });
    }

    fn announce_device(&self, kind: u32, device: u32) {
        self.announce(AppEvent { kind, device, ..Default::default() });
    }

    /// How often the system button was pressed briefly since the last call.
    pub fn take_system_presses(&self) -> u32 {
        self.system_presses.swap(0, Ordering::AcqRel)
    }

    /// Keep components from the scene application
    /// ([`DeviceBlock::taken`]): exactly these, by the index of their device
    /// and a bit for each.  Returns the indices at which nothing is
    /// connected, of which nothing can be taken.
    pub fn take_inputs(&self, taken: &[(u32, u64)]) -> Vec<u32> {
        let nowhere = taken.iter().filter(|(device, components)| *device as usize >= MAX_DEVICES && *components != 0);
        let mut missing: Vec<u32> = nowhere.map(|(device, _)| *device).collect();
        for (index, (slot, shared)) in (0u32..).zip(self.slots.iter().zip(&self.block.devices)) {
            let components = taken.iter().filter(|(device, _)| *device == index).fold(0, |all, (_, components)| all | components);
            // With the slot's lock, so that a device that goes at this moment
            // leaves nothing behind.
            let slot = lock(slot);
            let is_there = slot.connected && !slot.gone;
            shared.taken.store(if is_there { components } else { 0 }, Ordering::Release);
            if components != 0 && !is_there {
                missing.push(index);
            }
        }
        missing
    }

    /// Work on the slot of a device.  `None` when the device has no index,
    /// or another device has taken it over.
    fn with_slot<R>(&self, device: &DeviceEntry, work: impl FnOnce(&mut Slot, &DeviceBlock, u32) -> R) -> Option<R> {
        let index = device.tracked_index()?;
        let shared = self.block.devices.get(index as usize)?;
        let mut slot = lock(&self.slots[index as usize]);
        let id = device.id();
        match slot.owner {
            Some(owner) if owner == id => {
                if slot.gone {
                    return None;
                }
            }
            // An index is only given away once its last device was removed,
            // so the one that was registered later is the one it belongs to.
            Some(owner) if owner.0 > id.0 => return None,
            _ => {
                Self::clear(shared);
                *slot = Slot { owner: Some(id), ..Slot::default() };
                slot.learn_components(device);
                shared.component_count.store(slot.components.min(MAX_COMPONENTS) as u32, Ordering::Relaxed);
                slot.property_generation = device.property_generation();
                shared.used_ns.store(shared_now_ns(), Ordering::Relaxed);
                shared.generation.fetch_add(1, Ordering::AcqRel);
                if index == 0 {
                    self.display_changed();
                }
                shared.class.store(class_number(device), Ordering::Release);
            }
        }
        Some(work(&mut slot, shared, index))
    }

    /// Forget everything about an index.
    fn clear(shared: &DeviceBlock) {
        shared.class.store(0, Ordering::Release);
        shared.pose.store(DevicePose::default());
        shared.battery.store((-1f32).to_bits(), Ordering::Relaxed);
        shared.used_ns.store(0, Ordering::Relaxed);
        shared.taken.store(0, Ordering::Relaxed);
        shared.component_count.store(0, Ordering::Relaxed);
        for component in &shared.components {
            component.active.store(0, Ordering::Relaxed);
            component.value.store(0, Ordering::Relaxed);
            component.changed_ns.store(0, Ordering::Relaxed);
        }
        for hand in &shared.hands {
            hand.store(HandBones::default());
        }
        for offset in &shared.offsets {
            offset.store(BoneTransform::default());
        }
        shared.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn shared_time(&self, at: Timestamp) -> u64 {
        if at == Timestamp::ZERO {
            shared_now_ns()
        } else {
            self.clock.to_shared_ns(at)
        }
    }

    /// Publish the registry's newest pose.  Called with the slot's lock, so
    /// that the last one to publish has the newest.
    fn store_pose(&self, device: &DeviceEntry, shared: &DeviceBlock) -> DevicePose {
        let pose = device.pose();
        let pose = DevicePose::new(&pose, self.shared_time(pose.timestamp), device.connected(), device.activated());
        shared.pose.store(pose);
        pose
    }

    /// Catch up with everything that isn't published the moment it happens.
    pub fn refresh(&self, registry: &DeviceRegistry) {
        for device in registry.all() {
            self.refresh_device(&device, registry.events());
        }
        for (index, slot) in self.slots.iter().enumerate() {
            let mut slot = lock(slot);
            let removed = !slot.gone && slot.owner.is_some_and(|id| registry.get(id).is_none());
            if removed {
                slot.gone = true;
                let was_present = slot.present;
                Self::clear(&self.block.devices[index]);
                drop(slot);
                if was_present {
                    self.announce_device(events::DEVICE_DEACTIVATED, index as u32);
                }
            }
        }
        let headset = &self.block.devices[0];
        let connected = headset.class.load(Ordering::Acquire) != 0 && lock(&self.slots[0]).present;
        // Without a sensor there is no way to tell that nobody wears it.
        let idle = self.headset_idle.load(Ordering::Acquire);
        self.set_flag(RUNTIME_HEADSET_WORN, connected && !idle && lock(&self.slots[0]).worn.unwrap_or(true));
    }

    fn refresh_device(&self, device: &DeviceEntry, bus: &EventBus) {
        let now = shared_now_ns();
        let mut happened = Vec::new();
        let mut battery_changed = None;
        let index = self.with_slot(device, |slot, shared, index| {
            let (connected, activated) = (device.connected(), device.activated());
            if (connected, activated) != (slot.connected, slot.activated) {
                if connected != slot.connected {
                    // There is only a display to ask about while the headset
                    // is there, and programs remember the last answer.
                    shared.generation.fetch_add(1, Ordering::AcqRel);
                    if index == 0 {
                        self.display_changed();
                    }
                    // Nobody holds what isn't there.
                    shared.taken.store(0, Ordering::Release);
                }
                (slot.connected, slot.activated) = (connected, activated);
                self.store_pose(device, shared);
                let present = connected && activated;
                if present != slot.present {
                    slot.present = present;
                    happened.push(if present { events::DEVICE_ACTIVATED } else { events::DEVICE_DEACTIVATED });
                    if class_number(device) == 2 {
                        happened.push(events::DEVICE_ROLE_CHANGED);
                    }
                }
            } else {
                // It may have gone and come back since the last time.  Then
                // the pose that said so is still there, and a device that
                // lies still doesn't send another one.
                let told = shared.pose.load();
                if (told.has(DEVICE_CONNECTED), told.has(DEVICE_ACTIVE)) != (connected, activated) {
                    self.store_pose(device, shared);
                }
            }

            let display = device.display().map(|d| {
                let geometry = d.geometry();
                (d, geometry)
            });
            let same_display = match (&slot.display, &display) {
                (None, None) => true,
                (Some((a, ga)), Some((b, gb))) => Arc::ptr_eq(a, b) && (Arc::ptr_eq(ga, gb) || ga == gb),
                _ => false,
            };
            if !same_display {
                // Eyes that only move have an event of their own, and a
                // program that hears of the lenses makes its meshes again.
                let both = slot.display.as_ref().zip(display.as_ref());
                let only_places = both.is_some_and(|(a, b)| Arc::ptr_eq(&a.0, &b.0) && a.1.is_same_but_for_places(&b.1));
                if !only_places {
                    happened.push(events::LENS_DISTORTION_CHANGED);
                }
                if index == 0 {
                    self.display_changed();
                }
            }
            let property_generation = device.property_generation();
            let components = device.components().len();
            if property_generation != slot.property_generation || components != slot.components || !same_display {
                slot.property_generation = property_generation;
                slot.learn_components(device);
                slot.display = display;
                shared.component_count.store(components.min(MAX_COMPONENTS) as u32, Ordering::Release);
                let class = class_number(device);
                if shared.class.load(Ordering::Acquire) != class {
                    shared.class.store(class, Ordering::Release);
                }
                shared.generation.fetch_add(1, Ordering::AcqRel);
            }

            let battery = device.battery();
            if battery != slot.battery {
                let percent = |b: Option<BatteryStatus>| b.and_then(|b| b.level).map(|l| (l * 100.0).round() as i32);
                let charging = |b: Option<BatteryStatus>| b.is_some_and(|b| b.charging);
                if (percent(battery), charging(battery)) != (percent(slot.battery), charging(slot.battery)) {
                    battery_changed = battery;
                }
                slot.battery = battery;
                shared.battery.store(battery.and_then(|b| b.level).unwrap_or(-1.0).to_bits(), Ordering::Release);
            }

            if slot.worn == Some(true) {
                shared.used_ns.store(now, Ordering::Release);
            }
            let in_use = slot.present && now.saturating_sub(shared.used_ns.load(Ordering::Acquire)) <= IN_USE_NS;
            if in_use != slot.in_use {
                slot.in_use = in_use;
                happened.push(if in_use { events::USER_INTERACTION_STARTED } else { events::USER_INTERACTION_ENDED });
            }
            index
        });
        let Some(index) = index else { return };
        // Programs read batteries as properties.  Drivers of SteamVR set
        // them themselves; then this changes nothing.
        if let Some(battery) = battery_changed {
            if let Some(level) = battery.level {
                device.set_property(prop::DEVICE_PROVIDES_BATTERY_STATUS, PropertyValue::bool(true), bus);
                device.set_property(prop::DEVICE_BATTERY_PERCENTAGE, PropertyValue::float(level), bus);
            }
            device.set_property(prop::DEVICE_IS_CHARGING, PropertyValue::bool(battery.charging), bus);
        }
        for kind in happened {
            self.announce_device(kind, index);
        }
    }

    /// A property of a device changed.
    pub fn property_changed(&self, device: &DeviceEntry, property: u32) {
        let Some(index) = device.tracked_index() else { return };
        self.property_events.fetch_add(1, Ordering::Relaxed);
        let mut data = [0; 8];
        data[2] = property;
        self.announce(AppEvent { kind: events::PROPERTY_CHANGED, device: index, data, ..Default::default() });
        match property {
            prop::USER_IPD_METERS => {
                let ipd = device.property(property).and_then(|v| v.as_float()).unwrap_or_default();
                let mut data = [0; 8];
                data[0] = ipd.to_bits();
                self.announce(AppEvent { kind: events::IPD_CHANGED, device: index, data, ..Default::default() });
            }
            prop::CONTROLLER_ROLE_HINT => self.announce_device(events::DEVICE_ROLE_CHANGED, index),
            _ => {}
        }
    }

    /// Number of property changes announced so far.
    pub fn property_events(&self) -> u64 {
        self.property_events.load(Ordering::Relaxed)
    }

    /// Publish where the room's origins are.
    pub fn set_room(&self, room: &RoomSetup) {
        let old = self.block.room.load();
        let placement = |(position, orientation)| Placement::new(position, orientation);
        let new = RoomOrigins {
            standing: placement(room.standing_origin()),
            seated: placement(room.seated_origin_pose()),
            play_area: if room.is_room_scale() { room.play_area_size.to_array() } else { [0.0; 2] },
            generation: old.generation,
            reserved: 0,
        };
        if old.generation != 0 && new == old {
            // The boundary may be another one.
            self.announce_kind(events::CHAPERONE_DATA_CHANGED);
            return;
        }
        self.block.room.store(RoomOrigins { generation: old.generation.wrapping_add(1).max(1), ..new });
        if old.generation == 0 {
            return;
        }
        if old.standing != new.standing {
            self.announce_kind(events::CHAPERONE_UNIVERSE_CHANGED);
        }
        if old.standing != new.standing || old.play_area != new.play_area {
            self.announce_kind(events::CHAPERONE_DATA_CHANGED);
        }
        if old.seated != new.seated {
            self.announce_kind(events::SEATED_ORIGIN_RESET);
        }
    }

    /// The runtime ends: leave nothing behind that looks alive.
    pub fn close(&self) {
        self.block.flags.store(0, Ordering::Release);
        self.block.focused_session.store(0, Ordering::Release);
        for (slot, shared) in self.slots.iter().zip(&self.block.devices) {
            lock(slot).gone = true;
            if shared.class.load(Ordering::Acquire) != 0 {
                Self::clear(shared);
            }
        }
        self.block.heartbeat_ns.store(0, Ordering::Release);
    }
}

impl DeviceObserver for StatePublisher {
    fn pose_published(&self, device: &DeviceEntry, _pose: &Pose) {
        self.with_slot(device, |slot, shared, _| {
            let pose = self.store_pose(device, shared);
            if !pose.has(DEVICE_POSE_VALID) {
                return;
            }
            let moved = pose.placement.translation().distance(slot.resting.translation()) > MOVED_M
                || pose.placement.rotation().angle_between(slot.resting.rotation()) > TURNED_RAD;
            if moved {
                slot.resting = pose.placement;
                shared.used_ns.store(shared_now_ns(), Ordering::Release);
            }
        });
    }

    fn component_updated(&self, device: &DeviceEntry, index: u32, component: &Component) {
        self.with_slot(device, |slot, shared, _| {
            if index as usize >= slot.components {
                slot.learn_components(device);
                shared.component_count.store(slot.components.min(MAX_COMPONENTS) as u32, Ordering::Release);
                shared.generation.fetch_add(1, Ordering::AcqRel);
            }
            match component.kind {
                ComponentKind::Skeleton => {
                    if let Some(skeleton) = component.skeleton() {
                        shared.hands[0].store(bones(&skeleton.without_controller));
                        shared.hands[1].store(bones(&skeleton.with_controller));
                    }
                }
                ComponentKind::Pose => {
                    let number = slot.offsets.iter().position(|c| *c == index);
                    if let (Some(cell), Some(offset)) = (number.and_then(|n| shared.offsets.get(n)), component.offset()) {
                        cell.store(offset);
                    }
                }
                _ => {}
            }
            let now = shared_now_ns();
            let value = component.value();
            let mut changed = true;
            if let Some(cell) = shared.components.get(index as usize) {
                changed = cell.value.swap(value.to_bits(), Ordering::AcqRel) != value.to_bits();
                if changed {
                    cell.changed_ns.store(self.shared_time(component.changed()), Ordering::Release);
                }
                cell.active.store(1, Ordering::Release);
            }
            if component.path == PROXIMITY_SENSOR {
                slot.worn = Some(value > 0.5);
            }
            if !changed {
                return;
            }
            shared.used_ns.store(now, Ordering::Release);
            if component.path == SYSTEM_BUTTON {
                if value > 0.5 {
                    slot.system_pressed_ns = Some(now);
                } else if slot.system_pressed_ns.take().is_some_and(|at| now - at <= SHORT_PRESS_NS) {
                    self.system_presses.fetch_add(1, Ordering::AcqRel);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::device::DeviceDescriptor;
    use openvrx_core::pose::TrackingResult;
    use openvrx_core::registry::DeviceRegistry;
    use super::*;

    struct Fixture {
        registry: DeviceRegistry,
        publisher: Arc<StatePublisher>,
    }

    fn fixture(name: &str) -> Fixture {
        let block = SharedBlock::create(&format!("Local\\OpenVRX.test.publisher.{name}.{}", std::process::id())).unwrap();
        let registry = DeviceRegistry::new(EventBus::new());
        let publisher = Arc::new(StatePublisher::new(Arc::new(block)));
        registry.set_observer(Some(publisher.clone()));
        Fixture { registry, publisher }
    }

    impl Fixture {
        fn add(&self, serial: &str, class: DeviceClass) -> Arc<DeviceEntry> {
            let descriptor = DeviceDescriptor {
                id: DeviceId::INVALID,
                class,
                serial: serial.into(),
                model: "Test".into(),
                manufacturer: "Test".into(),
                tracking_system: "test".into(),
                provider: "test".into(),
                firmware: String::new(),
                interfaces: vec![],
                autospawn: true,
                handedness: None,
                appearance: Default::default(),
            };
            self.registry.register(descriptor, now()).unwrap()
        }

        fn kinds_after(&self, cursor: &mut u64) -> Vec<(u32, u32)> {
            let mut kinds = Vec::new();
            while let Some(event) = self.publisher.block.events.after(*cursor) {
                *cursor = event.number;
                kinds.push((event.kind, event.device));
            }
            kinds
        }
    }

    fn now() -> Timestamp {
        use openvrx_core::time::TimeSource;
        SystemClock::new().now()
    }

    fn valid_at(x: f32) -> Pose {
        Pose { position: glam::Vec3::new(x, 1.0, 0.0), timestamp: now(), ..Pose::identity_valid() }
    }

    #[test]
    fn poses_arrive_at_once_and_devices_come_and_go() {
        let f = fixture("poses");
        let shared = &f.publisher.block.devices;
        let mut cursor = 0;
        let tracker = f.add("T1", DeviceClass::GenericTracker);
        tracker.publish_pose(valid_at(0.5), now(), f.registry.events());
        assert_eq!(shared[1].class.load(Ordering::Acquire), 3, "before anybody called refresh");
        let pose = shared[1].pose.load();
        assert!(pose.has(DEVICE_CONNECTED | DEVICE_ACTIVE | DEVICE_POSE_VALID));
        assert_eq!(pose.placement.position[0], 0.5);
        assert!(shared_now_ns() - pose.timestamp_ns < 1_000_000_000, "on the shared clock");

        f.publisher.refresh(&f.registry);
        assert_eq!(f.kinds_after(&mut cursor), [(events::DEVICE_ACTIVATED, 1), (events::USER_INTERACTION_STARTED, 1)]);
        // The user turns it off in the app.
        tracker.set_activated(false, f.registry.events());
        f.publisher.refresh(&f.registry);
        assert!(!shared[1].pose.load().has(DEVICE_ACTIVE));
        assert_eq!(f.kinds_after(&mut cursor)[0], (events::DEVICE_DEACTIVATED, 1));
        tracker.set_activated(true, f.registry.events());
        f.publisher.refresh(&f.registry);
        f.kinds_after(&mut cursor);

        // Another device takes the index; the old driver doesn't notice.
        f.registry.remove(tracker.id(), now());
        let controller = f.add("C1", DeviceClass::Controller);
        assert_eq!(controller.tracked_index(), Some(1));
        controller.publish_pose(valid_at(2.0), now(), f.registry.events());
        tracker.publish_pose(valid_at(9.0), now(), f.registry.events());
        assert_eq!(shared[1].pose.load().placement.position[0], 2.0);
        assert_eq!(shared[1].class.load(Ordering::Acquire), 2);

        f.registry.remove(controller.id(), now());
        f.publisher.refresh(&f.registry);
        controller.publish_pose(valid_at(3.0), now(), f.registry.events());
        assert_eq!(shared[1].class.load(Ordering::Acquire), 0);
        assert_eq!(shared[1].pose.load(), DevicePose::default());
    }

    #[test]
    fn a_device_that_goes_takes_along_what_was_taken_of_it() {
        let f = fixture("taken");
        let taken = || [1, 2].map(|index| f.publisher.block.devices[index as usize].taken.load(Ordering::Acquire));
        assert_eq!(f.publisher.take_inputs(&[(1, 5)]), [1], "nobody is there");
        let (first, second) = (f.add("C1", DeviceClass::Controller), f.add("C2", DeviceClass::Controller));
        f.publisher.refresh(&f.registry);
        assert_eq!(f.publisher.take_inputs(&[(1, 1), (2, 8), (1, 4), (70, 0)]), [0u32; 0]);
        assert_eq!(taken(), [5, 8]);
        first.set_component(first.components().create("/input/a/click", ComponentKind::Boolean).0, 1.0, now());
        f.publisher.refresh(&f.registry);
        assert_eq!(taken(), [5, 8], "a new component changes nothing");

        f.registry.remove(first.id(), now());
        f.publisher.refresh(&f.registry);
        assert_eq!(taken(), [0, 8]);
        assert_eq!(f.add("C3", DeviceClass::Controller).tracked_index(), Some(1));
        f.publisher.refresh(&f.registry);
        assert_eq!(taken(), [0, 8], "the next one is whole");
        second.set_connected(false, now(), f.registry.events());
        f.publisher.refresh(&f.registry);
        assert_eq!(taken(), [0, 0]);
    }

    #[test]
    fn a_device_that_is_back_at_once_is_connected() {
        let f = fixture("back");
        let pose = || f.publisher.block.devices[1].pose.load();
        let controller = f.add("C1", DeviceClass::Controller);
        controller.publish_pose(valid_at(1.0), now(), f.registry.events());
        f.publisher.refresh(&f.registry);
        // Out and in again before anybody has looked, and no pose after it.
        controller.set_connected(false, now(), f.registry.events());
        assert!(!pose().has(DEVICE_CONNECTED));
        controller.set_connected(true, now(), f.registry.events());
        f.publisher.refresh(&f.registry);
        assert!(pose().has(DEVICE_CONNECTED | DEVICE_ACTIVE));
        assert!(!pose().has(DEVICE_POSE_VALID), "nobody knows where it is now");
    }

    #[test]
    fn buttons_are_published_with_their_components() {
        let f = fixture("buttons");
        let controller = f.add("C1", DeviceClass::Controller);
        let shared = &f.publisher.block.devices[1];
        let (trigger, _) = controller.components().create("/input/trigger/value", ComponentKind::ScalarOneSided);
        let (grip, _) = controller.components().create("/pose/raw", ComponentKind::Pose);
        let (system, _) = controller.components().create(SYSTEM_BUTTON, ComponentKind::Boolean);
        let before = shared.generation.load(Ordering::Acquire);
        controller.set_component(trigger, 0.75, now());
        assert_eq!(shared.component_count.load(Ordering::Acquire), 3);
        let cell = &shared.components[trigger as usize];
        assert_eq!(f32::from_bits(cell.value.load(Ordering::Acquire)), 0.75);
        assert_eq!(cell.active.load(Ordering::Acquire), 1);
        assert_eq!(shared.components[system as usize].active.load(Ordering::Acquire), 0, "never heard of");
        assert!(cell.changed_ns.load(Ordering::Acquire) > 0);
        assert!(shared.generation.load(Ordering::Acquire) > before);

        let offset = BoneTransform { position: [0.0, 0.1, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] };
        assert!(controller.set_component_offset(grip, offset, now()));
        assert!(!controller.set_component_offset(trigger, offset, now()), "not a pose");
        assert_eq!(shared.offsets[0].load(), offset);

        assert_eq!(f.publisher.take_system_presses(), 0);
        controller.set_component(system, 1.0, now());
        controller.set_component(system, 0.0, now());
        assert_eq!(f.publisher.take_system_presses(), 1);
        assert_eq!(f.publisher.take_system_presses(), 0);
    }

    #[test]
    fn the_headset_is_worn_when_its_sensor_says_so() {
        let f = fixture("worn");
        let headset = f.add("H1", DeviceClass::HeadMountedDisplay);
        let worn = || f.publisher.block.flags.load(Ordering::Acquire) & RUNTIME_HEADSET_WORN != 0;
        f.publisher.refresh(&f.registry);
        assert!(worn(), "no sensor");
        let (sensor, _) = headset.components().create(PROXIMITY_SENSOR, ComponentKind::Boolean);
        headset.set_component(sensor, 0.0, now());
        f.publisher.refresh(&f.registry);
        assert!(!worn());
        headset.set_component(sensor, 1.0, now());
        f.publisher.refresh(&f.registry);
        assert!(worn());
        headset.set_connected(false, now(), f.registry.events());
        f.publisher.refresh(&f.registry);
        assert!(!worn());
        assert_eq!(headset.pose().result, TrackingResult::OutOfRange);
    }

    #[test]
    fn a_headset_lying_still_too_long_counts_as_taken_off() {
        let f = fixture("idle");
        f.add("H1", DeviceClass::HeadMountedDisplay);
        let worn = || f.publisher.block.flags.load(Ordering::Acquire) & RUNTIME_HEADSET_WORN != 0;
        f.publisher.refresh(&f.registry);
        assert!(worn());
        f.publisher.set_headset_idle(true);
        f.publisher.refresh(&f.registry);
        assert!(!worn());
        f.publisher.set_headset_idle(false);
        f.publisher.refresh(&f.registry);
        assert!(worn());
    }

    #[test]
    fn programs_ask_again_when_the_headset_comes_or_goes() {
        let f = fixture("display");
        let headset = f.add("H1", DeviceClass::HeadMountedDisplay);
        let generation = || f.publisher.block.devices[0].generation.load(Ordering::Acquire);
        for connected in [true, false, true] {
            let before = generation();
            headset.set_connected(connected, now(), f.registry.events());
            f.publisher.refresh(&f.registry);
            assert!(generation() > before, "connected: {connected}");
            let after = generation();
            f.publisher.refresh(&f.registry);
            assert_eq!(generation(), after, "only once");
        }
    }

    #[test]
    fn programs_read_the_display_again_only_when_it_is_another_one() {
        let f = fixture("another-display");
        let headset = f.add("H1", DeviceClass::HeadMountedDisplay);
        let generation = || f.publisher.block.display_generation.load(Ordering::Acquire);
        let mut before = 0;
        let mut changed = || {
            f.publisher.refresh(&f.registry);
            std::mem::replace(&mut before, generation()) != generation()
        };
        assert!(changed(), "the headset is there");
        headset.set_property(prop::DISPLAY_FREQUENCY, PropertyValue::float(90.0), f.registry.events());
        assert!(!changed(), "a property is no display");
        headset.set_connected(!headset.connected(), now(), f.registry.events());
        assert!(changed(), "it is plugged in or out");
        f.add("C1", DeviceClass::Controller);
        assert!(!changed(), "a controller has none");
        f.publisher.display_changed();
        assert!(changed());
    }

    #[test]
    fn eyes_that_move_are_read_again_but_the_lenses_stay() {
        let f = fixture("moving-eyes");
        let headset = f.add("H1", DeviceClass::HeadMountedDisplay);
        let display = Arc::new(openvrx_sim::SimulatedDisplay::new([1440, 1600], 90.0));
        headset.publish_display(Some(Arc::clone(&display) as _), f.registry.events());
        f.publisher.refresh(&f.registry);
        let mut cursor = 0;
        f.kinds_after(&mut cursor);
        let mut after = |change: fn(&mut openvrx_core::display::DisplayGeometry)| {
            let before = f.publisher.block.display_generation.load(Ordering::Acquire);
            display.change(change);
            f.publisher.refresh(&f.registry);
            let lenses = f.kinds_after(&mut cursor).contains(&(events::LENS_DISTORTION_CHANGED, 0));
            (f.publisher.block.display_generation.load(Ordering::Acquire) > before, lenses)
        };
        assert_eq!(after(|g| g.eyes[0].eye_to_head[0][3] -= 0.001), (true, false));
        assert_eq!(after(|g| g.eyes[0].fov.left -= 0.1), (true, true));
        assert_eq!(after(|_| ()), (false, false));
    }

    #[test]
    fn batteries_become_properties_without_flooding_anybody() {
        let f = fixture("battery");
        let controller = f.add("C1", DeviceClass::Controller);
        let level = |level: f32| Some(BatteryStatus { level: Some(level), charging: false });
        controller.publish_battery(level(0.8));
        f.publisher.refresh(&f.registry);
        assert_eq!(controller.property(prop::DEVICE_BATTERY_PERCENTAGE).unwrap().as_float(), Some(0.8));
        assert_eq!(controller.property(prop::DEVICE_PROVIDES_BATTERY_STATUS).unwrap().as_bool(), Some(true));
        let generation = controller.property_generation();
        controller.publish_battery(level(0.801));
        f.publisher.refresh(&f.registry);
        assert_eq!(controller.property_generation(), generation, "not worth mentioning");
        assert_eq!(f32::from_bits(f.publisher.block.devices[1].battery.load(Ordering::Acquire)), 0.801);
    }

    #[test]
    fn moving_the_room_is_announced() {
        let f = fixture("room");
        let mut cursor = 0;
        let mut room = RoomSetup::default();
        f.publisher.set_room(&room);
        assert!(f.kinds_after(&mut cursor).is_empty(), "the first one is no change");
        assert_eq!(f.publisher.block.room.load().play_area, [0.0; 2], "never set up");
        room.floor_height = Some(-0.25);
        f.publisher.set_room(&room);
        let origins = f.publisher.block.room.load();
        assert_eq!(origins.standing.position[1], -0.25);
        assert_eq!(origins.play_area, [2.0, 2.0]);
        let kinds: Vec<u32> = f.kinds_after(&mut cursor).into_iter().map(|e| e.0).collect();
        assert_eq!(kinds, [events::CHAPERONE_UNIVERSE_CHANGED, events::CHAPERONE_DATA_CHANGED, events::SEATED_ORIGIN_RESET]);
        room.seated_origin = Some(openvrx_room_setup::SeatedOrigin { position: glam::Vec3::new(0.1, 1.0, 0.2), yaw: 0.5 });
        f.publisher.set_room(&room);
        assert_eq!(f.kinds_after(&mut cursor).into_iter().map(|e| e.0).collect::<Vec<_>>(), [events::SEATED_ORIGIN_RESET]);
        assert_eq!(f.publisher.block.room.load().generation, 3);
    }
}
