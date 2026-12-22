//! The device registry: the single source of truth for every tracked object in
//! the runtime.
//!
//! Providers run on their own threads and push updates as fast as hardware
//! produces them (500Hz+ for lighthouse).  Snapshots are read by the compositor,
//! the IPC layer and the UI at frame rate.  The registry therefore keeps a lock
//! free fast path for pose reads ([`DeviceRegistry::pose`]) while holding a
//! short `RwLock` only for structural changes (register/remove/update).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::components::{axis_kind, axis_path, button_path, BoneTransform, Component, ComponentKind, ComponentTable};
use crate::device::{BatteryStatus, DeviceClass, DeviceDescriptor, DeviceId, DeviceSnapshot, Handedness, InputState};
use crate::display::HeadsetDisplay;
use crate::events::{EventBus, RuntimeEvent};
use crate::pose::{Pose, TrackingResult};
use crate::properties::{id as prop, PropertyId, PropertyStore, PropertyValue};
use crate::time::{TimeSource, Timestamp};

/// Most devices OpenVR can describe at once (`k_unMaxTrackedDeviceCount`).
pub const MAX_TRACKED_DEVICES: usize = 64;

/// Hears about a device's state the moment it is published, on the thread
/// that publishes it: at up to a kilohertz per device, so it has to be quick
/// and must not call back into the device's provider.
///
/// This is how poses and buttons get to applications without waiting for
/// anybody's next turn.  Everything that happens rarely goes through the
/// [`EventBus`] instead.
pub trait DeviceObserver: Send + Sync {
    /// A pose was published.
    fn pose_published(&self, device: &DeviceEntry, pose: &Pose);
    /// The component `index` got a value (or a skeleton, or an offset).
    fn component_updated(&self, device: &DeviceEntry, index: u32, component: &Component);
}

/// The registry's observer, shared with every device.
type ObserverSlot = Arc<RwLock<Option<Arc<dyn DeviceObserver>>>>;

/// One registered device and its latest published state.
pub struct DeviceEntry {
    observer: ObserverSlot,
    descriptor: RwLock<DeviceDescriptor>,
    /// OpenVR's index of the device; the headset's is 0.
    tracked_index: Option<u32>,
    properties: RwLock<PropertyStore>,
    /// Counts property changes, so readers can tell when to look again.
    property_generation: AtomicU32,
    components: ComponentTable,
    display: RwLock<Option<Arc<dyn HeadsetDisplay>>>,
    pose: Mutex<Pose>,
    input: Mutex<InputState>,
    battery: Mutex<Option<BatteryStatus>>,
    connected: AtomicBool,
    /// The provider says itself when the device comes and goes, see
    /// [`DeviceEntry::set_connected`].
    reports_connection: AtomicBool,
    activated: AtomicBool,
    first_seen: Timestamp,
    last_update: AtomicU64,
    last_result: AtomicU8,
    /// Poses published since registration (update-rate measurement).
    pose_updates: AtomicU64,
    /// Display modes reported by the provider (headsets).
    display_modes: Mutex<Vec<crate::device::DisplayMode>>,
}

impl DeviceEntry {
    /// The immutable descriptor (cheap clone; small struct).
    pub fn descriptor(&self) -> DeviceDescriptor {
        self.descriptor.read().unwrap().clone()
    }

    /// The device id without cloning the whole descriptor.
    pub fn id(&self) -> DeviceId {
        self.descriptor.read().unwrap().id
    }

    /// Apply an update to the descriptor (reconnect, firmware report, ...).
    pub fn update_descriptor(&self, f: impl FnOnce(&mut DeviceDescriptor)) {
        let mut d = self.descriptor.write().unwrap();
        f(&mut d);
    }

    /// The latest published pose.
    pub fn pose(&self) -> Pose {
        *self.pose.lock().unwrap()
    }

    /// The latest published input sample.
    pub fn input(&self) -> InputState {
        self.input.lock().unwrap().clone()
    }

    /// The latest battery status when known.
    pub fn battery(&self) -> Option<BatteryStatus> {
        *self.battery.lock().unwrap()
    }

    /// True while the provider reports the device as present.
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Report that the device came or went.  A provider that does this is
    /// trusted: its devices aren't taken for dead when they are quiet, as
    /// drivers are that only send poses when something moved.
    pub fn set_connected(&self, connected: bool, at: Timestamp, bus: &EventBus) {
        self.reports_connection.store(true, Ordering::Release);
        self.last_update.store(at.as_ns(), Ordering::Release);
        if self.connected.swap(connected, Ordering::AcqRel) != connected {
            if !connected {
                self.publish_pose(Pose::default().with_result(TrackingResult::OutOfRange), at, bus);
            }
            bus.publish(RuntimeEvent::DeviceUpdated { device: self.id(), at });
        }
    }

    /// True when the provider reports connection changes itself.
    pub fn reports_connection(&self) -> bool {
        self.reports_connection.load(Ordering::Acquire)
    }

    /// True while applications may consume the device.
    pub fn activated(&self) -> bool {
        self.activated.load(Ordering::Acquire)
    }

    /// Set activation state and emit an event.
    pub fn set_activated(&self, active: bool, bus: &EventBus) {
        self.activated.store(active, Ordering::Release);
        let event = if active {
            RuntimeEvent::DeviceActivated {
                device: self.id(),
            }
        } else {
            RuntimeEvent::DeviceDeactivated {
                device: self.id(),
            }
        };
        bus.publish(event);
    }

    /// When the device was registered.
    pub fn first_seen(&self) -> Timestamp {
        self.first_seen
    }

    /// When the provider last pushed an update for this device.
    pub fn last_update(&self) -> Timestamp {
        Timestamp::from_ns(self.last_update.load(Ordering::Acquire))
    }

    /// Publish an input sample.  The named channels also update the
    /// device's components, which is where applications read them.
    pub fn publish_input(&self, input: InputState, at: Timestamp) {
        for (name, pressed) in &input.buttons {
            let (index, component) = self.components.create(&button_path(name), ComponentKind::Boolean);
            component.set(f32::from(u8::from(*pressed)), at);
            self.notify_component(index, &component);
        }
        for (name, value) in &input.axes {
            let path = axis_path(name);
            let (index, component) = self.components.create(&path, axis_kind(&path));
            component.set(*value, at);
            self.notify_component(index, &component);
        }
        *self.input.lock().unwrap() = input;
        self.last_update.store(at.as_ns(), Ordering::Release);
    }

    /// Set the value of the component `index`.  Returns whether there is
    /// such a component.
    pub fn set_component(&self, index: u32, value: f32, at: Timestamp) -> bool {
        let Some(component) = self.components.get(index) else {
            return false;
        };
        component.set(value, at);
        self.touch(at);
        self.notify_component(index, &component);
        true
    }

    /// Set one version of the hand skeleton `index`.  Returns whether there
    /// is such a component.
    pub fn set_skeleton(&self, index: u32, with_controller: bool, bones: &[BoneTransform], at: Timestamp) -> bool {
        let Some(component) = self.components.get(index).filter(|c| c.kind == ComponentKind::Skeleton) else {
            return false;
        };
        component.set_skeleton(with_controller, bones, at);
        self.touch(at);
        self.notify_component(index, &component);
        true
    }

    /// Set where the pose component `index` is relative to the device.
    /// Returns whether there is such a component.
    pub fn set_component_offset(&self, index: u32, offset: BoneTransform, at: Timestamp) -> bool {
        let Some(component) = self.components.get(index).filter(|c| c.kind == ComponentKind::Pose) else {
            return false;
        };
        component.set_offset(offset, at);
        self.touch(at);
        self.notify_component(index, &component);
        true
    }

    fn notify_component(&self, index: u32, component: &Component) {
        if let Some(observer) = self.observer.read().unwrap().as_ref() {
            observer.component_updated(self, index, component);
        }
    }

    /// Note that the provider is alive although nothing about the device
    /// changed: a controller lying still may send no poses.
    pub fn touch(&self, at: Timestamp) {
        self.last_update.store(at.as_ns(), Ordering::Release);
    }

    /// OpenVR's index of the device: 0 for the headset, then upwards.
    /// `None` when all [`MAX_TRACKED_DEVICES`] were taken.
    pub fn tracked_index(&self) -> Option<u32> {
        self.tracked_index
    }

    /// One property.
    pub fn property(&self, property: PropertyId) -> Option<PropertyValue> {
        self.properties.read().unwrap().get(property).cloned()
    }

    /// A headset's distance between the lenses in metres, as its
    /// `Prop_UserIpdMeters_Float` says; `None` for other devices.
    pub fn ipd(&self) -> Option<f32> {
        if self.descriptor.read().unwrap().class != DeviceClass::HeadMountedDisplay {
            return None;
        }
        self.with_properties(|properties| properties.float(prop::USER_IPD_METERS)).filter(|metres| metres.is_finite() && *metres > 0.0)
    }

    /// All properties.
    pub fn properties(&self) -> PropertyStore {
        self.properties.read().unwrap().clone()
    }

    /// Read properties without copying them.
    pub fn with_properties<R>(&self, read: impl FnOnce(&PropertyStore) -> R) -> R {
        read(&self.properties.read().unwrap())
    }

    /// Goes up whenever a property changes.
    pub fn property_generation(&self) -> u32 {
        self.property_generation.load(Ordering::Acquire)
    }

    /// Set a property; subscribers hear about it when that changed it.
    pub fn set_property(&self, property: PropertyId, value: PropertyValue, bus: &EventBus) {
        if self.properties.write().unwrap().set(property, value) {
            self.property_generation.fetch_add(1, Ordering::AcqRel);
            bus.publish(RuntimeEvent::PropertyChanged { device: self.id(), property });
        }
    }

    /// Remove a property.
    pub fn erase_property(&self, property: PropertyId, bus: &EventBus) {
        if self.properties.write().unwrap().erase(property) {
            self.property_generation.fetch_add(1, Ordering::AcqRel);
            bus.publish(RuntimeEvent::PropertyChanged { device: self.id(), property });
        }
    }

    /// Buttons, axes, skeletons and haptic outputs.
    pub fn components(&self) -> &ComponentTable {
        &self.components
    }

    /// The display, for headsets whose driver supplied one.
    pub fn display(&self) -> Option<Arc<dyn HeadsetDisplay>> {
        self.display.read().unwrap().clone()
    }

    /// Publish or withdraw the display.  Publishing the same one again
    /// announces that its geometry changed.
    pub fn publish_display(&self, display: Option<Arc<dyn HeadsetDisplay>>, bus: &EventBus) {
        *self.display.write().unwrap() = display;
        bus.publish(RuntimeEvent::DisplayChanged { device: self.id() });
    }

    /// Publish a pose, emitting a tracking-state event on transitions.
    ///
    /// A pose that isn't a number anywhere would spread through every
    /// matrix of every application, so such a one counts as an error of the
    /// tracker and the last good placement stays.
    pub fn publish_pose(&self, mut pose: Pose, at: Timestamp, bus: &EventBus) {
        {
            let mut slot = self.pose.lock().unwrap();
            if !pose.is_finite() {
                pose = Pose {
                    position: slot.position,
                    orientation: slot.orientation,
                    timestamp: pose.timestamp,
                    result: TrackingResult::Error,
                    ..Pose::default()
                };
            }
            *slot = pose;
        }
        if let Some(observer) = self.observer.read().unwrap().as_ref() {
            observer.pose_published(self, &pose);
        }
        self.pose_updates.fetch_add(1, Ordering::Relaxed);
        self.last_update.store(at.as_ns(), Ordering::Release);
        let previous = TrackingResult::from_u8(self.last_result.swap(pose.result.to_discriminant(), Ordering::AcqRel));
        if previous != pose.result {
            bus.publish(RuntimeEvent::TrackingStateChanged {
                device: self.id(),
                result: pose.result,
                at,
            });
        }
    }

    /// Publish a battery status.
    pub fn publish_battery(&self, battery: Option<BatteryStatus>) {
        *self.battery.lock().unwrap() = battery;
    }

    /// Number of poses published since registration.
    pub fn pose_updates(&self) -> u64 {
        self.pose_updates.load(Ordering::Relaxed)
    }

    /// Replace the display modes the device reports.
    pub fn publish_display_modes(&self, modes: Vec<crate::device::DisplayMode>) {
        *self.display_modes.lock().unwrap() = modes;
    }

    /// Display modes the device reports.
    pub fn display_modes(&self) -> Vec<crate::device::DisplayMode> {
        self.display_modes.lock().unwrap().clone()
    }
}

impl TrackingResult {
    /// Stable discriminant used by the atomic fast path.
    pub(crate) fn to_discriminant(self) -> u8 {
        match self {
            TrackingResult::Uninitialized => 0,
            TrackingResult::Calibrating => 1,
            TrackingResult::Valid => 2,
            TrackingResult::Limited => 3,
            TrackingResult::Lost => 4,
            TrackingResult::OutOfRange => 5,
            TrackingResult::Error => 6,
        }
    }
    /// Inverse of [`TrackingResult::to_discriminant`].
    pub(crate) fn from_u8(v: u8) -> TrackingResult {
        match v {
            0 => TrackingResult::Uninitialized,
            1 => TrackingResult::Calibrating,
            2 => TrackingResult::Valid,
            3 => TrackingResult::Limited,
            4 => TrackingResult::Lost,
            5 => TrackingResult::OutOfRange,
            _ => TrackingResult::Error,
        }
    }
}

/// The properties every device has, whoever provides it.  Drivers add to
/// and override them.
fn base_properties(d: &DeviceDescriptor) -> PropertyStore {
    let class = match d.class {
        DeviceClass::HeadMountedDisplay => 1,
        DeviceClass::Controller => 2,
        DeviceClass::GenericTracker => 3,
        DeviceClass::TrackingReference => 4,
        DeviceClass::DisplayRedirect => 5,
        DeviceClass::Accessory | DeviceClass::Unclassified => 0,
    };
    let mut store: PropertyStore = [
        (prop::TRACKING_SYSTEM_NAME, PropertyValue::string(&d.tracking_system)),
        (prop::MODEL_NUMBER, PropertyValue::string(&d.model)),
        (prop::SERIAL_NUMBER, PropertyValue::string(&d.serial)),
        (prop::MANUFACTURER_NAME, PropertyValue::string(&d.manufacturer)),
        (prop::DEVICE_CLASS, PropertyValue::int32(class)),
    ]
    .into_iter()
    .collect();
    if !d.firmware.is_empty() {
        store.set(prop::TRACKING_FIRMWARE_VERSION, PropertyValue::string(&d.firmware));
    }
    if let Some(model) = &d.appearance.render_model {
        store.set(prop::RENDER_MODEL_NAME, PropertyValue::string(model));
    }
    if let Some(hand) = d.handedness {
        let role = match hand {
            Handedness::Left => 1,
            Handedness::Right => 2,
            Handedness::Any => 0,
        };
        store.set(prop::CONTROLLER_ROLE_HINT, PropertyValue::int32(role));
    }
    store
}

/// Registry of all devices, serial number index and activation state.
pub struct DeviceRegistry {
    /// The pictures of the headset's camera.
    camera: Arc<crate::camera::CameraFeed>,
    observer: ObserverSlot,
    inner: RwLock<RegistryInner>,
    next_id: AtomicU64,
    events: EventBus,
}

#[derive(Default)]
struct RegistryInner {
    devices: HashMap<DeviceId, Arc<DeviceEntry>>,
    by_serial: HashMap<String, DeviceId>,
    order: Vec<DeviceId>,
    /// Who has which OpenVR index.
    by_index: Vec<Option<DeviceId>>,
}

impl RegistryInner {
    /// Take the OpenVR index for a new device.  Applications assume that the
    /// headset is number 0, so nothing else ever gets that one.
    fn take_index(&mut self, id: DeviceId, class: DeviceClass) -> Option<u32> {
        self.by_index.resize(MAX_TRACKED_DEVICES, None);
        let first = usize::from(class != DeviceClass::HeadMountedDisplay);
        let index = (first..MAX_TRACKED_DEVICES).find(|i| self.by_index[*i].is_none())?;
        self.by_index[index] = Some(id);
        Some(index as u32)
    }
}

impl DeviceRegistry {
    /// Create an empty registry publishing to `events`.
    pub fn new(events: EventBus) -> Self {
        Self {
            camera: Arc::default(),
            observer: ObserverSlot::default(),
            inner: RwLock::new(RegistryInner::default()),
            next_id: AtomicU64::new(0),
            events,
        }
    }

    /// The pictures of the headset's camera, and who wants them.
    pub fn camera(&self) -> &Arc<crate::camera::CameraFeed> {
        &self.camera
    }

    /// Have `observer` hear about every pose and component value from now
    /// on.  There is one; a new one replaces it.
    pub fn set_observer(&self, observer: Option<Arc<dyn DeviceObserver>>) {
        *self.observer.write().unwrap() = observer;
    }

    /// Register a new device.  The descriptor id is overwritten with the
    /// registry-assigned one.  When the serial is already present the existing
    /// entry is refreshed and returned (hardware reconnect).
    pub fn register(
        &self,
        mut descriptor: DeviceDescriptor,
        at: Timestamp,
    ) -> crate::error::OpenResult<Arc<DeviceEntry>> {
        // One lock for looking and inserting: drivers register from threads
        // of their own, and two of them may report the same device.
        let mut guard = self.inner.write().unwrap();
        let existing = guard.by_serial.get(&descriptor.serial).and_then(|id| guard.devices.get(id)).cloned();
        // Reconnect path: same serial, refreshed descriptor.
        if let Some(entry) = existing {
            drop(guard);
            let refreshed = std::mem::replace(&mut descriptor, entry.descriptor());
            entry.update_descriptor(|d| {
                d.model = refreshed.model;
                d.manufacturer = refreshed.manufacturer;
                d.tracking_system = refreshed.tracking_system;
                d.provider = refreshed.provider;
                d.firmware = refreshed.firmware;
                d.interfaces = refreshed.interfaces;
                d.handedness = refreshed.handedness;
                d.autospawn = refreshed.autospawn;
                d.appearance = refreshed.appearance;
            });
            for (property, value) in base_properties(&entry.descriptor()).iter() {
                entry.set_property(property, value.clone(), &self.events);
            }
            entry.touch(at);
            entry.connected.store(true, Ordering::Release);
            self.events.publish(RuntimeEvent::DeviceUpdated { device: entry.id(), at });
            return Ok(entry);
        }

        let id = DeviceId(self.next_id.fetch_add(1, Ordering::Relaxed) as u32);
        descriptor.id = id;
        let autospawn = descriptor.autospawn;
        let serial = descriptor.serial.clone();
        let tracked_index = guard.take_index(id, descriptor.class);
        if tracked_index.is_none() {
            tracing::warn!(serial = descriptor.serial, "no OpenVR device index is free; OpenVR applications won't see this device");
        }
        let entry = Arc::new(DeviceEntry {
            observer: Arc::clone(&self.observer),
            properties: RwLock::new(base_properties(&descriptor)),
            property_generation: AtomicU32::new(1),
            components: ComponentTable::default(),
            display: RwLock::new(None),
            tracked_index,
            descriptor: RwLock::new(descriptor),
            pose: Mutex::new(Pose::default()),
            input: Mutex::new(InputState::default()),
            battery: Mutex::new(None),
            connected: AtomicBool::new(true),
            reports_connection: AtomicBool::new(false),
            activated: AtomicBool::new(autospawn),
            first_seen: at,
            last_update: AtomicU64::new(at.as_ns()),
            last_result: AtomicU8::new(0),
            pose_updates: AtomicU64::new(0),
            display_modes: Mutex::new(Vec::new()),
        });
        guard.by_serial.insert(serial, id);
        guard.order.push(id);
        guard.devices.insert(id, Arc::clone(&entry));
        drop(guard);
        self.events.publish(RuntimeEvent::DeviceAdded { device: id, at });
        if autospawn {
            self.events.publish(RuntimeEvent::DeviceActivated { device: id });
        }
        Ok(entry)
    }

    /// Look up by runtime id.
    pub fn get(&self, id: DeviceId) -> Option<Arc<DeviceEntry>> {
        self.inner.read().unwrap().devices.get(&id).cloned()
    }

    /// Look up by hardware serial.
    pub fn get_by_serial(&self, serial: &str) -> Option<Arc<DeviceEntry>> {
        let inner = self.inner.read().unwrap();
        inner
            .by_serial
            .get(serial)
            .and_then(|id| inner.devices.get(id).cloned())
    }

    /// Look up by OpenVR's device index.
    pub fn get_by_index(&self, index: u32) -> Option<Arc<DeviceEntry>> {
        let inner = self.inner.read().unwrap();
        let id = (*inner.by_index.get(index as usize)?)?;
        inner.devices.get(&id).cloned()
    }

    /// All devices in registration order.
    pub fn all(&self) -> Vec<Arc<DeviceEntry>> {
        let inner = self.inner.read().unwrap();
        inner
            .order
            .iter()
            .filter_map(|id| inner.devices.get(id).cloned())
            .collect()
    }

    /// Serialized snapshot list for IPC/UI consumers.
    pub fn snapshot(&self) -> Vec<DeviceSnapshot> {
        self.all()
            .iter()
            .map(|entry| DeviceSnapshot {
                connected: entry.connected(),
                pose: entry.pose(),
                input: entry.input(),
                battery: entry.battery(),
                first_seen: entry.first_seen(),
                last_update: entry.last_update(),
                activated: entry.activated(),
                pose_updates: entry.pose_updates(),
                display_modes: entry.display_modes(),
                quality: None,
                can_power_off: entry.with_properties(|properties| properties.bool(prop::DEVICE_CAN_POWER_OFF)).unwrap_or(false),
                ipd: entry.ipd(),
                descriptor: entry.descriptor(),
            })
            .collect()
    }

    /// Fast pose read for the compositor: avoids cloning the descriptor.
    pub fn pose(&self, id: DeviceId) -> Option<Pose> {
        self.get(id).map(|e| e.pose())
    }

    /// Number of registered devices.
    pub fn len(&self) -> usize {
        self.inner.read().unwrap().devices.len()
    }

    /// True when no devices are registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Mark a device as disconnected (keeps the entry for the UI).
    pub fn mark_disconnected(&self, id: DeviceId, at: Timestamp) {
        if let Some(entry) = self.get(id) {
            entry.connected.store(false, Ordering::Release);
            entry.publish_pose(Pose::default().with_result(TrackingResult::OutOfRange), at, &self.events);
            self.events.publish(RuntimeEvent::DeviceUpdated { device: id, at });
        }
    }

    /// Fully remove a device from the registry.
    pub fn remove(&self, id: DeviceId, at: Timestamp) {
        let mut guard = self.inner.write().unwrap();
        if let Some(entry) = guard.devices.remove(&id) {
            let serial = entry.descriptor().serial;
            guard.by_serial.remove(&serial);
            guard.order.retain(|d| *d != id);
            if let Some(slot) = entry.tracked_index().and_then(|i| guard.by_index.get_mut(i as usize)) {
                *slot = None;
            }
            drop(guard);
            self.events.publish(RuntimeEvent::DeviceRemoved { device: id, at });
        }
    }

    /// Event bus the registry publishes to.
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// Timestamp helper for providers that do not carry their own clock.
    pub fn stamp(&self, time: &dyn TimeSource) -> Timestamp {
        time.now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceClass;

    fn descriptor(serial: &str) -> DeviceDescriptor {
        DeviceDescriptor {
            id: DeviceId::INVALID,
            class: DeviceClass::Controller,
            serial: serial.into(),
            model: "Test".into(),
            manufacturer: "OpenVRX".into(),
            tracking_system: "sim".into(),
            provider: "sim".into(),
            firmware: "0".into(),
            interfaces: vec!["controller".into()],
            autospawn: true,
            handedness: None,
            appearance: Default::default(),
        }
    }

    #[test]
    fn register_assigns_sequential_ids() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reg = DeviceRegistry::new(bus);
        let a = reg.register(descriptor("A"), Timestamp::from_ns(1)).unwrap();
        let b = reg.register(descriptor("B"), Timestamp::from_ns(1)).unwrap();
        assert_eq!(a.id(), DeviceId(0));
        assert_eq!(b.id(), DeviceId(1));
        assert_eq!(reg.len(), 2);
        let event = rx.try_recv().unwrap();
        assert!(matches!(event, RuntimeEvent::DeviceAdded { .. }));
    }

    #[test]
    fn reconnect_same_serial_reuses_entry() {
        let reg = DeviceRegistry::new(EventBus::new());
        let first = reg.register(descriptor("S"), Timestamp::from_ns(1)).unwrap();
        let id = first.id();
        let second = reg
            .register(
                DeviceDescriptor {
                    model: "Renamed".into(),
                    ..descriptor("S")
                },
                Timestamp::from_ns(2),
            )
            .unwrap();
        assert_eq!(second.id(), id);
        assert_eq!(second.descriptor().model, "Renamed");
        reg.mark_disconnected(id, Timestamp::from_ns(3));
        assert!(!reg.get(id).unwrap().connected());
        assert!(reg.get(id).unwrap().pose().result.is_lost());
    }

    #[test]
    fn pose_updates_and_result_events() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reg = DeviceRegistry::new(bus.clone());
        let entry = reg.register(descriptor("P"), Timestamp::from_ns(1)).unwrap();
        entry.publish_pose(
            Pose::identity_valid().with_result(TrackingResult::Valid),
            Timestamp::from_ns(5),
            &bus,
        );
        assert_eq!(reg.pose(entry.id()).unwrap().result, TrackingResult::Valid);
        let mut saw_state_change = false;
        for _ in 0..4 {
            if let Ok(event) = rx.try_recv() {
                if matches!(event, RuntimeEvent::TrackingStateChanged { .. }) {
                    saw_state_change = true;
                    break;
                }
            }
        }
        assert!(saw_state_change, "pose update must emit a tracking state event");
    }

    #[test]
    fn snapshots_expose_state() {
        let reg = DeviceRegistry::new(EventBus::new());
        reg.register(descriptor("X"), Timestamp::from_ns(1)).unwrap();
        let snaps = reg.snapshot();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].descriptor.serial, "X");
        assert!(snaps[0].connected);
        assert!(!snaps[0].can_power_off, "only when its driver says so");
        assert_eq!(snaps[0].ipd, None);
    }

    #[test]
    fn snapshots_tell_whether_a_device_can_be_turned_off_and_a_headsets_ipd() {
        let bus = EventBus::new();
        let reg = DeviceRegistry::new(bus.clone());
        let controller = reg.register(descriptor("C"), Timestamp::ZERO).unwrap();
        controller.set_property(prop::DEVICE_CAN_POWER_OFF, PropertyValue::bool(true), &bus);
        controller.set_property(prop::USER_IPD_METERS, PropertyValue::float(0.07), &bus);
        let headset = reg.register(DeviceDescriptor { class: DeviceClass::HeadMountedDisplay, ..descriptor("H") }, Timestamp::ZERO).unwrap();
        assert_eq!(headset.ipd(), None, "nothing reported yet");
        headset.set_property(prop::USER_IPD_METERS, PropertyValue::float(0.0635), &bus);
        let snaps = reg.snapshot();
        let of = |serial: &str| snaps.iter().find(|s| s.descriptor.serial == serial).unwrap();
        assert!(of("C").can_power_off);
        assert_eq!(of("C").ipd, None, "only headsets have one");
        assert!(!of("H").can_power_off);
        assert_eq!(of("H").ipd, Some(0.0635));
        headset.set_property(prop::USER_IPD_METERS, PropertyValue::float(f32::NAN), &bus);
        assert_eq!(headset.ipd(), None, "nonsense is no distance");
    }

    #[test]
    fn the_headset_is_openvr_device_0() {
        let reg = DeviceRegistry::new(EventBus::new());
        let controller = reg.register(descriptor("C"), Timestamp::ZERO).unwrap();
        let headset = DeviceDescriptor { class: DeviceClass::HeadMountedDisplay, ..descriptor("H") };
        let headset = reg.register(headset, Timestamp::ZERO).unwrap();
        let tracker = DeviceDescriptor { class: DeviceClass::GenericTracker, ..descriptor("T") };
        let tracker = reg.register(tracker, Timestamp::ZERO).unwrap();
        assert_eq!(controller.tracked_index(), Some(1));
        assert_eq!(headset.tracked_index(), Some(0));
        assert_eq!(tracker.tracked_index(), Some(2));
        assert_eq!(reg.get_by_index(0).unwrap().id(), headset.id());
        // A freed number is used again.
        reg.remove(controller.id(), Timestamp::ZERO);
        assert!(reg.get_by_index(1).is_none());
        let next = reg.register(descriptor("D"), Timestamp::ZERO).unwrap();
        assert_eq!(next.tracked_index(), Some(1));
    }

    #[test]
    fn two_drivers_reporting_one_device_share_it() {
        let reg = Arc::new(DeviceRegistry::new(EventBus::new()));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let reg = Arc::clone(&reg);
                std::thread::spawn(move || reg.register(descriptor("SAME"), Timestamp::ZERO).unwrap().id())
            })
            .collect();
        let ids: Vec<DeviceId> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(reg.len(), 1);
        assert!(ids.iter().all(|id| *id == ids[0]));
    }

    #[test]
    fn broken_numbers_never_reach_the_pose() {
        let bus = EventBus::new();
        let reg = DeviceRegistry::new(bus.clone());
        let entry = reg.register(descriptor("NAN"), Timestamp::ZERO).unwrap();
        let good = Pose { position: glam::Vec3::new(1.0, 2.0, 3.0), ..Pose::identity_valid() };
        entry.publish_pose(good, Timestamp::from_ns(1), &bus);
        entry.publish_pose(Pose { position: glam::Vec3::NAN, ..good }, Timestamp::from_ns(2), &bus);
        assert_eq!(entry.pose().position, good.position);
        assert_eq!(entry.pose().result, TrackingResult::Error);
        // Some drivers send an all-zero rotation.
        entry.publish_pose(Pose { orientation: glam::Quat::from_xyzw(0.0, 0.0, 0.0, 0.0), ..good }, Timestamp::from_ns(3), &bus);
        assert_eq!(entry.pose().orientation, good.orientation);
    }

    #[test]
    fn a_device_can_come_back() {
        let bus = EventBus::new();
        let reg = DeviceRegistry::new(bus.clone());
        let entry = reg.register(descriptor("BACK"), Timestamp::ZERO).unwrap();
        assert!(!entry.reports_connection());
        entry.publish_pose(Pose::identity_valid(), Timestamp::from_ns(1), &bus);
        entry.set_connected(false, Timestamp::from_ns(2), &bus);
        assert!(!entry.connected() && entry.reports_connection());
        assert_eq!(entry.pose().result, TrackingResult::OutOfRange);
        entry.set_connected(true, Timestamp::from_ns(3), &bus);
        assert!(entry.connected());
    }

    #[test]
    fn devices_have_basic_properties_from_the_start() {
        let bus = EventBus::new();
        let reg = DeviceRegistry::new(bus.clone());
        let entry = reg
            .register(DeviceDescriptor { handedness: Some(Handedness::Right), ..descriptor("LHR-1") }, Timestamp::ZERO)
            .unwrap();
        entry.with_properties(|p| {
            assert_eq!(p.string(prop::SERIAL_NUMBER), Some("LHR-1"));
            assert_eq!(p.int32(prop::DEVICE_CLASS), Some(2));
            assert_eq!(p.int32(prop::CONTROLLER_ROLE_HINT), Some(2));
        });
        let mut rx = bus.subscribe();
        let before = entry.property_generation();
        entry.set_property(prop::RENDER_MODEL_NAME, PropertyValue::string("{htc}vr_tracker"), &bus);
        entry.set_property(prop::RENDER_MODEL_NAME, PropertyValue::string("{htc}vr_tracker"), &bus);
        assert_eq!(entry.property_generation(), before + 1);
        assert_eq!(
            rx.try_recv().unwrap(),
            RuntimeEvent::PropertyChanged { device: entry.id(), property: prop::RENDER_MODEL_NAME }
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn named_inputs_become_components() {
        let reg = DeviceRegistry::new(EventBus::new());
        let entry = reg.register(descriptor("I"), Timestamp::ZERO).unwrap();
        let mut input = InputState::default();
        input.axes.insert("trigger".into(), 0.6);
        input.buttons.insert("menu".into(), true);
        entry.publish_input(input, Timestamp::from_ns(7));
        assert_eq!(entry.components().find("/input/trigger/value").unwrap().value(), 0.6);
        assert!(entry.components().find("/input/application_menu/click").unwrap().pressed());
    }

    #[test]
    fn removal_clears_index() {
        let reg = DeviceRegistry::new(EventBus::new());
        let e = reg.register(descriptor("R"), Timestamp::from_ns(1)).unwrap();
        reg.remove(e.id(), Timestamp::from_ns(2));
        assert!(reg.is_empty());
        assert!(reg.get_by_serial("R").is_none());
    }
}