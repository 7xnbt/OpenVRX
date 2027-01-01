//! A device of a driver, from the moment the driver adds it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openvrx_core::device::{BatteryStatus, DeviceAppearance, DeviceClass, DeviceDescriptor, DeviceId, DisplayMode, Handedness};
use openvrx_core::properties::{id as prop, PropertyStore, PropertyValue};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::time::SystemClock;
use openvrx_core::{Pose, TrackingResult};

use crate::camera::{self, Camera, Learned};
use crate::display::{dirty, Screen};
use crate::driver::{Driver, Run, Shared};
use crate::filters::DeviceFilter;
use crate::gaps;
use crate::openvr::driver_side::{call, CameraVtable, CAMERA};
use crate::openvr::numbers::{class, container, init_error_text};
use crate::openvr::{DriverPose, Pointer, ServerDeviceVtable};
use crate::pose;
use crate::sync::lock;

/// Properties that core has no name for.
mod more {
    /// `Prop_ForceSystemLayerUseAppPoses_Bool`
    pub const FORCE_SYSTEM_LAYER_USE_APP_POSES: u32 = 2096;
    /// `Prop_HmdAllowsClientToControlTextureIndex`
    pub const ALLOWS_CLIENT_TO_CONTROL_TEXTURE_INDEX: u32 = 2116;
    /// `Prop_ParentContainer`
    pub const PARENT_CONTAINER: u32 = 5151;
}

/// `Activate` hasn't been called yet.
const WAITING: u8 = 0;
/// `Activate` said that all is well.
const ACTIVE: u8 = 1;
/// `Activate` failed, or the driver is being stopped.
const GONE: u8 = 2;

/// How long a headset counts as connected after its driver said that it isn't.
/// Drivers that have trouble with their radio or their own pace say so for a
/// second or two, and come back.  Taking the picture away and building it up
/// again would be dark for longer than that, and some games end.
const HEADSET_STAYS: Duration = Duration::from_secs(10);

/// What a driver told about a device, as far as it isn't known elsewhere.
#[derive(Debug, Default)]
struct Told {
    /// The last pose from before it was activated.
    early: Option<Pose>,
    /// Since when the headset isn't connected, by what its driver says.
    away: Option<Instant>,
}

/// A device a driver added.
pub(crate) struct DriverDevice {
    /// The driver's object.  It's alive until the driver's `Cleanup`.
    pub object: Pointer<ServerDeviceVtable>,
    pub entry: Arc<DeviceEntry>,
    pub id: DeviceId,
    /// Its OpenVR index, by which the driver knows it.
    pub index: u32,
    pub class: DeviceClass,
    /// What it shows pictures with, if it does.
    pub screen: Screen,
    /// What the user's tracking filter does to its poses, if it has one.
    filter: Arc<DeviceFilter>,
    /// Its camera, while it is active and has one.
    camera: Mutex<Option<Camera>>,
    /// Only changed while `told` is locked.
    state: AtomicU8,
    /// Whoever takes in what the driver says about the device holds this lock,
    /// so that nothing of it comes after the end.
    told: Mutex<Told>,
}

impl DriverDevice {
    /// Whether the driver has activated it, and hasn't been stopped since.
    pub fn active(&self) -> bool {
        self.state.load(Ordering::Acquire) == ACTIVE
    }

    /// The container of its properties, by which events name it too.
    pub fn container(&self) -> u64 {
        container::of_device(self.index)
    }

    /// A pose from the driver, on whatever thread it likes.  It's used as the
    /// driver reported it, unless the user chose one of OpenVRX's tracking
    /// filters for the device (see [`crate::filters`]).
    pub fn pose(&self, shared: &Shared, driver: &Driver, run: &Run, pose: &DriverPose) {
        let (now, bus) = (run.context.now(), run.context.events());
        let mut connected = pose.device_is_connected != 0;
        let pose = pose::from_driver(pose, now);
        let usable = pose.is_finite();
        if connected && !usable {
            driver.complain("TrackedDevicePoseUpdated", || format!("device {} has a pose that isn't made of numbers; it's ignored", self.index));
        }
        let mut told = lock(&self.told);
        let state = self.state.load(Ordering::Acquire);
        if state == GONE {
            return;
        }
        if connected {
            self.is_back(&mut told);
        } else if state == ACTIVE && self.stays(&mut told) {
            if !usable || !pose.result.is_valid() {
                self.rest(run, |last| last.with_result(TrackingResult::OutOfRange));
                return;
            }
            connected = true;
        }
        if connected != self.entry.connected() {
            self.entry.set_connected(connected, now, bus);
        }
        if !connected || !usable {
            return;
        }
        let pose = shared.bridge.apply(shared, self.id, pose, now);
        // Dropped as a jump: the device stays where it was.
        let Some(pose) = self.filter.apply(pose, now) else { return };
        if state == ACTIVE {
            if self.class == DeviceClass::HeadMountedDisplay {
                // The pictures of its camera belong where the head was.
                run.context.registry().camera().head_moved(SystemClock::new().to_shared_ns(pose.timestamp), &pose);
            }
            self.entry.publish_pose(pose, now, bus);
        } else {
            told.early = Some(pose);
        }
    }

    /// Publish another pose for a device whose driver says nothing about it at
    /// the moment.  `change` gets the one that is published now.
    pub fn move_silent(&self, run: &Run, change: impl FnOnce(Pose) -> Pose) {
        let _no_pose_now = lock(&self.told);
        if self.active() && self.entry.connected() {
            self.rest(run, change);
        }
    }

    /// Publish that it is there now, as far as anybody knows, and rests.
    fn rest(&self, run: &Run, change: impl FnOnce(Pose) -> Pose) {
        let now = run.context.now();
        let pose = Pose { timestamp: now, linear_velocity: glam::Vec3::ZERO, angular_velocity: glam::Vec3::ZERO, ..change(self.entry.pose()) };
        self.entry.publish_pose(pose, now, run.context.events());
    }

    /// Whether a headset that is connected goes on counting as such, though
    /// its driver says that it isn't.
    fn stays(&self, told: &mut Told) -> bool {
        if self.class != DeviceClass::HeadMountedDisplay || !self.entry.connected() {
            return false;
        }
        let since = *told.away.get_or_insert_with(|| {
            let serial = self.entry.descriptor().serial;
            tracing::info!(serial, "the driver says the headset isn't connected; its picture stays for now");
            Instant::now()
        });
        since.elapsed() < HEADSET_STAYS
    }

    fn is_back(&self, told: &mut Told) {
        if let Some(since) = told.away.take() {
            tracing::info!(serial = self.entry.descriptor().serial, away_ms = since.elapsed().as_millis(), "the driver says the headset is connected again");
        }
    }

    /// Take a headset for gone that stayed away, also if its driver doesn't
    /// say so again.
    pub fn look_whether_away(&self, run: &Run) {
        let told = lock(&self.told);
        if told.away.is_some_and(|since| since.elapsed() >= HEADSET_STAYS) && self.active() && self.entry.connected() {
            tracing::warn!(serial = self.entry.descriptor().serial, "the headset didn't come back; it counts as disconnected");
            self.entry.set_connected(false, run.context.now(), run.context.events());
        }
    }

    /// From now on applications see the device.
    fn set_active(&self, run: &Run) {
        {
            let mut told = lock(&self.told);
            if let Some(pose) = told.early.take() {
                self.entry.publish_pose(pose, run.context.now(), run.context.events());
            }
            self.state.store(ACTIVE, Ordering::Release);
        }
        self.entry.set_activated(true, run.context.events());
    }

    /// From now on they don't, and nothing the driver says about it counts.
    fn set_gone(&self, run: &Run) {
        let was_active = {
            let _no_pose_now = lock(&self.told);
            self.entry.set_connected(false, run.context.now(), run.context.events());
            self.state.swap(GONE, Ordering::AcqRel) == ACTIVE
        };
        if was_active {
            self.entry.set_activated(false, run.context.events());
        }
    }
}

/// Core's name for an `ETrackedDeviceClass`.
fn class_of(number: i32) -> Option<DeviceClass> {
    Some(match number {
        class::HEADSET => DeviceClass::HeadMountedDisplay,
        class::CONTROLLER => DeviceClass::Controller,
        class::GENERIC_TRACKER => DeviceClass::GenericTracker,
        class::TRACKING_REFERENCE => DeviceClass::TrackingReference,
        class::DISPLAY_REDIRECT => DeviceClass::DisplayRedirect,
        _ => return None,
    })
}

/// A driver adds a device.  It's in the registry when this returns, and is
/// activated later on the drivers' thread: the driver may be in the middle
/// of its `Init`, or hold a lock of its own.
pub(crate) fn add(shared: &Shared, driver: &Driver, serial: &str, number: i32, object: *mut c_void) -> Result<(), String> {
    let object = Pointer::new(object).ok_or("there is no object for it")?;
    let class = class_of(number).ok_or_else(|| format!("there is no device class {number}"))?;
    if serial.is_empty() {
        return Err("it has no serial number".into());
    }
    let _one_at_a_time = lock(&shared.adding);
    let run = driver.run().filter(|run| !run.ending()).ok_or("the driver is being stopped")?;
    let registry = run.context.registry();
    if let Some(other) = registry.get_by_serial(serial) {
        return Err(format!("the serial number `{serial}` is taken by a device of `{}`", other.descriptor().provider));
    }
    if class == DeviceClass::HeadMountedDisplay {
        if let Some(other) = registry.get_by_index(0) {
            return Err(format!("there is a headset already, from `{}`; only one can be used at a time", other.descriptor().provider));
        }
    }
    let name = driver.name();
    let entry = run
        .context
        .register_device(DeviceDescriptor {
            id: DeviceId::INVALID,
            class,
            serial: serial.to_owned(),
            model: String::new(),
            manufacturer: String::new(),
            tracking_system: name.to_owned(),
            provider: name.to_owned(),
            firmware: String::new(),
            interfaces: Vec::new(),
            // Applications see it once it's activated.
            autospawn: false,
            handedness: None,
            appearance: DeviceAppearance::default(),
        })
        .map_err(|error| error.to_string())?;
    let id = entry.id();
    let Some(index) = entry.tracked_index() else {
        run.context.unregister_device(id);
        return Err("there are too many devices already".into());
    };
    first_properties(shared, driver, &run, &entry);
    entry.set_connected(true, run.context.now(), run.context.events());
    describe(&entry);
    tracing::info!(driver = name, serial, ?class, index, "a driver added a device");
    let device =
        DriverDevice {
            object,
            entry,
            id,
            index,
            class,
            screen: Screen::default(),
            filter: shared.filters.add(id, class, serial),
            camera: Mutex::new(None),
            state: AtomicU8::new(WAITING),
            told: Mutex::default(),
        };
    run.add(Arc::new(device));
    Ok(())
}

/// What a device's properties are before its driver has set any, as in
/// SteamVR.
fn first_properties(shared: &Shared, driver: &Driver, run: &Run, entry: &DeviceEntry) {
    let bus = run.context.events();
    // Core sets these to what it knows, which is nothing yet.
    entry.erase_property(prop::MODEL_NUMBER, bus);
    entry.erase_property(prop::MANUFACTURER_NAME, bus);
    entry.set_property(prop::ACTUAL_TRACKING_SYSTEM_NAME, PropertyValue::string(driver.name()), bus);
    entry.set_property(prop::PARENT_DRIVER, PropertyValue::uint64(driver.handle()), bus);
    entry.set_property(more::PARENT_CONTAINER, PropertyValue::uint64(driver.handle()), bus);
    let section = driver.installed.settings_section();
    for (key, property) in [
        ("hmdAllowsClientToControlTextureIndex", more::ALLOWS_CLIENT_TO_CONTROL_TEXTURE_INDEX),
        ("forceSystemLayerUseAppPoses", more::FORCE_SYSTEM_LAYER_USE_APP_POSES),
    ] {
        if let Some(value) = shared.settings.bool(&section, key) {
            entry.set_property(property, PropertyValue::bool(value), bus);
        }
    }
}

/// Have the driver take the device into use.  Runs on the drivers' thread.
pub(crate) fn activate(shared: &Shared, driver: &Driver, run: &Run, device: &Arc<DriverDevice>) {
    // SAFETY: the driver is running, so its object is alive, and no lock is
    // held.
    let code = unsafe { call!(device.object, activate, device.index) };
    if code != 0 {
        let reason = init_error_text(code).map_or_else(|| format!("error {code}"), |text| format!("{text} (error {code})"));
        let serial = device.entry.descriptor().serial;
        device.set_gone(run);
        run.remove(shared, device);
        driver.set_problem(shared, &serial, Some(format!("the device {serial} couldn't be activated: {reason}")));
        return;
    }
    let bus = run.context.events();
    // SAFETY: as above.
    let parts = unsafe { device.screen.find_parts(device.object) };
    let has = |property, yes: bool| device.entry.set_property(property, PropertyValue::bool(yes), bus);
    has(prop::HAS_DISPLAY_COMPONENT, parts.display.is_some());
    has(prop::HAS_DRIVER_DIRECT_MODE_COMPONENT, parts.direct_mode.is_some());
    has(prop::HAS_VIRTUAL_DISPLAY_COMPONENT, parts.virtual_display.is_some());
    // OpenVRX shows the camera itself; programs can't get at it through
    // `IVRTrackedCamera` yet, so they are told there is none.
    has(prop::HAS_CAMERA_COMPONENT, false);
    let interfaces = parts.names();
    device.entry.update_descriptor(|descriptor| descriptor.interfaces = interfaces);
    // Programs learn of the device next, and some look at its kind just then.
    // A tracker's role is looked at as well, also if its driver gave no kind.
    shared.roles.settle(shared, run, &device.entry, device.index);
    device.set_active(run);
    match device.class {
        DeviceClass::HeadMountedDisplay => {
            choose_refresh_rate(shared, run, device);
            device.screen.look_again(dirty::ALL);
            start_camera(shared, run, device);
            remember_headset(shared, device);
        }
        // It shows the picture of the headset, which has to learn of it.
        DeviceClass::DisplayRedirect => look_again_at_headset(shared, dirty::OUTPUT),
        // The user may have chosen another role just before it was in use.
        DeviceClass::GenericTracker => shared.roles.apply(shared, run, &device.entry, device.index),
        _ => {}
    }
}

/// Watch the headset's camera, if its driver has one.  Runs on the drivers'
/// thread.
fn start_camera(shared: &Shared, run: &Run, device: &DriverDevice) {
    // SAFETY: the device was just activated, so its object is alive, and no
    // lock is held.
    let component = unsafe { call!(device.object, get_component, CAMERA.as_ptr()) };
    let feed = Arc::clone(run.context.registry().camera());
    let Some(component) = Pointer::<CameraVtable>::new(component) else {
        let descriptor = device.entry.descriptor();
        let reason = no_camera(&descriptor.provider);
        tracing::info!(driver = %descriptor.provider, serial = descriptor.serial, "the headset's driver offers no camera: {reason}");
        feed.set_absent(Some(reason));
        return;
    };
    let name = CAMERA.to_string_lossy().into_owned();
    device.entry.update_descriptor(|descriptor| {
        if !descriptor.interfaces.contains(&name) {
            descriptor.interfaces.push(name);
        }
    });
    let descriptor = device.entry.descriptor();
    // Seconds from the arrival back to the picture, for cameras whose clock
    // the driver doesn't know.  `lighthouse` has it for the Vive's.
    let offset = shared.settings.float(&format!("driver_{}", descriptor.provider), "cameraFrameCaptureOffsetTime");
    let on_its_way_ms = offset.map(|offset| f64::from(offset) * -1000.0).filter(|ms| (1.0..100.0).contains(ms));
    // The pictures themselves may have told it better the last time.
    let headset = format!("{} {}", descriptor.provider, descriptor.model);
    let kept = camera::recall(&shared.settings, &headset);
    let supposed = kept.unwrap_or(Learned { delay: on_its_way_ms.unwrap_or(camera::ON_ITS_WAY_MS), readout: 0.0, off: camera::GUESSED_OFF });
    tracing::info!(headset, by_its_driver_ms = on_its_way_ms, ?kept, "how long the camera's pictures are supposed to be on their way");
    let keep = camera::keeper(Arc::clone(&shared.settings), headset);
    let serial = descriptor.serial;
    // SAFETY: the camera is stopped in `deactivate`, before the driver hears
    // that the device isn't used any more.
    let camera = device.entry.with_properties(|properties| unsafe { Camera::start(component, feed, properties, serial, supposed, keep) });
    *lock(&device.camera) = Some(camera);
}

/// Note which driver's headset was used, in `LastKnown`, as SteamVR does.
/// Steam Link's driver (`vrlink`) reads `ActualHMDDriver` to tell whether to
/// wait for its headset, and the choice of drivers starts it when no other
/// headset is there (see `select`).  The serial number is left out.
fn remember_headset(shared: &Shared, device: &DriverDevice) {
    let descriptor = device.entry.descriptor();
    let values = [("ActualHMDDriver", &descriptor.provider), ("HMDManufacturer", &descriptor.manufacturer), ("HMDModel", &descriptor.model)];
    for (key, value) in values.into_iter().filter(|(_, value)| !value.is_empty()) {
        if let Err(error) = shared.change_setting(LAST_KNOWN, key, Some(value.as_str().into())) {
            tracing::warn!(%error, key, "the headset that was used can't be noted");
        }
    }
}

/// The section of the settings with the headset that was used last.
pub(crate) const LAST_KNOWN: &str = "LastKnown";

/// Why a headset has no camera, in words for the user, from the name of its
/// driver.
fn no_camera(driver: &str) -> String {
    match driver {
        // It asks `driver_lighthouse/trackedCamera` and opens the camera
        // while the headset is activated; what went wrong is in its log.
        "lighthouse" => "The lighthouse driver didn't open the headset's camera. Its reason is in OpenVRX's log, in the lines \
                         that start with InitTrackedCamera."
            .to_owned(),
        // Sony's driver (and the PlayStation VR2 Toolkit in front of it) has
        // no camera component at all: SteamVR can't show one either.
        "playstation_vr2" => "The PlayStation VR2's driver for PC doesn't share the headset's cameras, with SteamVR or with \
                              OpenVRX, so there are no pictures to show."
            .to_owned(),
        other => format!("The headset's driver ({other}) offers no camera."),
    }
}

/// Some drivers, such as the one of Windows Mixed Reality headsets (Oasis),
/// don't say how often their display refreshes: they expect to be told, by
/// this property, as SteamVR does it.
fn choose_refresh_rate(shared: &Shared, run: &Run, device: &DriverDevice) {
    let properties = device.entry.properties();
    if gaps::refresh_rate(properties.float(prop::DISPLAY_FREQUENCY)).is_some() {
        return;
    }
    let possible = properties.get(prop::DISPLAY_AVAILABLE_FRAME_RATES).and_then(PropertyValue::as_floats).unwrap_or_default();
    let nearest = |wanted: f32| {
        let distance = |rate: &f32| (rate - wanted).abs();
        let possible = possible.iter().filter_map(|rate| gaps::refresh_rate(Some(*rate)));
        possible.min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(wanted)
    };
    let own = nearest(gaps::USUAL_HZ);
    let rate = gaps::refresh_rate(shared.settings.float("steamvr", "preferredRefreshRate")).map_or(own, nearest);
    // The user may go back to no choice while the headset runs.
    device.screen.rate_chosen(own, rate);
    tracing::info!(driver = %device.entry.descriptor().provider, rate, "the display's refresh rate was chosen for the driver");
    device.entry.set_property(prop::DISPLAY_FREQUENCY, PropertyValue::float(rate), run.context.events());
}

/// The device isn't used any more.  Runs on the drivers' thread.
pub(crate) fn deactivate(shared: &Shared, run: &Run, device: &DriverDevice) {
    // The camera's thread calls the driver: it ends first.
    let camera = lock(&device.camera).take();
    if let Some(camera) = camera {
        camera.stop();
    } else if device.class == DeviceClass::HeadMountedDisplay && device.active() {
        // Why it had none says nothing about the next headset.
        run.context.registry().camera().set_absent(None);
    }
    let was_active = device.active();
    device.set_gone(run);
    if was_active {
        // SAFETY: the driver hasn't been told to clean up yet, so its object
        // is alive, and no lock is held.
        unsafe { call!(device.object, deactivate) };
    }
    if device.class == DeviceClass::DisplayRedirect {
        look_again_at_headset(shared, dirty::OUTPUT);
    }
}

/// Have the drivers' thread look at the headset's display again.
pub(crate) fn look_again_at_headset(shared: &Shared, what: u8) {
    if let Some((_, _, headset)) = shared.device(0) {
        headset.screen.look_again(what);
    }
}

/// A property of a device was changed by a driver.  The parts of OpenVRX
/// that don't speak in properties have to hear of it too.
pub(crate) fn property_changed(shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32, property: u32) {
    match property {
        prop::INPUT_PROFILE_PATH => type_from_profile(shared, run, entry, index),
        prop::TRACKING_SYSTEM_NAME
        | prop::MODEL_NUMBER
        | prop::RENDER_MODEL_NAME
        | prop::MANUFACTURER_NAME
        | prop::TRACKING_FIRMWARE_VERSION
        | prop::FIRMWARE_VERSION
        | prop::RESOURCE_ROOT
        | prop::CONTROLLER_ROLE_HINT
        | prop::NAMED_ICON_PATH_OFF..=prop::NAMED_ICON_PATH_STANDBY_ALERT => describe(entry),
        prop::DEVICE_PROVIDES_BATTERY_STATUS | prop::DEVICE_BATTERY_PERCENTAGE | prop::DEVICE_IS_CHARGING => {
            entry.publish_battery(entry.with_properties(battery));
        }
        _ => {}
    }
    // What a tracker's name in the settings is made of, and so its role.
    if matches!(property, prop::RESOURCE_ROOT | prop::REGISTERED_DEVICE_TYPE) {
        shared.roles.apply(shared, run, entry, index);
    }
    let again = dirty::by_property(property);
    if again != 0 {
        if let Some((_, _, device)) = shared.device(index) {
            device.screen.look_again(again);
            // It shows the picture of the headset, on the card it names.
            if device.class == DeviceClass::DisplayRedirect && again & dirty::OUTPUT != 0 && device.active() {
                look_again_at_headset(shared, dirty::OUTPUT);
            }
        }
    }
}

/// Many drivers don't say what kind of controller a device is
/// (`Prop_ControllerType_String`), only where its input profile is: SteamVR
/// takes the kind from the profile's `controller_type`.  Oasis does this for
/// its headsets, and the OpenVR plugin of Unity leaves out every device
/// without a kind, so such a game doesn't follow the head.
///
/// The driver's own kind stays: this is only for devices that have none.
/// Those without a profile get one in [`crate::roles::TrackerRoles::settle`].
/// The kind from the profile counts as the driver's own; a tracker's role
/// stands in for either (see [`crate::roles`]).
fn type_from_profile(shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32) {
    let profile = entry.with_properties(|properties| properties.string(prop::INPUT_PROFILE_PATH).map(str::to_owned));
    let Some(profile) = profile.filter(|profile| !profile.trim().is_empty()) else { return };
    if shared.roles.has_own_type(entry) {
        return;
    }
    let serial = entry.descriptor().serial;
    let Some(path) = crate::interfaces::resources::resource_path(shared, profile.trim(), "") else {
        tracing::warn!(serial, profile, "the input profile of the device belongs to no driver that is installed");
        return;
    };
    match controller_type_in(&path) {
        Ok(kind) => {
            tracing::info!(serial, kind, profile = %path.display(), "the device's kind of controller comes from its input profile");
            shared.roles.set_own_type(shared, run, entry, index, &kind);
        }
        Err(problem) => tracing::warn!(serial, profile = %path.display(), "the device's kind of controller is unknown: {problem}"),
    }
}

/// The `controller_type` of an input profile.
fn controller_type_in(path: &std::path::Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("the input profile can't be read: {error}"))?;
    let text = text.trim_start_matches('\u{feff}');
    let json: serde_json::Value = serde_json::from_str(text).map_err(|error| format!("the input profile isn't JSON: {error}"))?;
    json.get("controller_type")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "the input profile has no `controller_type`".to_owned())
}

/// The battery, for devices that have one.
fn battery(properties: &PropertyStore) -> Option<BatteryStatus> {
    let level = properties.float(prop::DEVICE_BATTERY_PERCENTAGE).filter(|level| level.is_finite());
    let provides = properties.bool(prop::DEVICE_PROVIDES_BATTERY_STATUS);
    if provides == Some(false) || (provides.is_none() && level.is_none()) {
        return None;
    }
    Some(BatteryStatus { level: level.map(|level| level.clamp(0.0, 1.0)), charging: properties.bool(prop::DEVICE_IS_CHARGING).unwrap_or(false) })
}

/// The properties with the files of a device's status icons, and their names
/// in the tables of drivers.
const STATUS_ICONS: [(u32, &str); 9] = [
    (prop::NAMED_ICON_PATH_OFF, "Prop_NamedIconPathDeviceOff_String"),
    (prop::NAMED_ICON_PATH_SEARCHING, "Prop_NamedIconPathDeviceSearching_String"),
    (prop::NAMED_ICON_PATH_SEARCHING_ALERT, "Prop_NamedIconPathDeviceSearchingAlert_String"),
    (prop::NAMED_ICON_PATH_READY, "Prop_NamedIconPathDeviceReady_String"),
    (prop::NAMED_ICON_PATH_READY_ALERT, "Prop_NamedIconPathDeviceReadyAlert_String"),
    (prop::NAMED_ICON_PATH_NOT_READY, "Prop_NamedIconPathDeviceNotReady_String"),
    (prop::NAMED_ICON_PATH_STANDBY, "Prop_NamedIconPathDeviceStandby_String"),
    (prop::NAMED_ICON_PATH_ALERT_LOW, "Prop_NamedIconPathDeviceAlertLow_String"),
    (prop::NAMED_ICON_PATH_STANDBY_ALERT, "Prop_NamedIconPathDeviceStandbyAlert_String"),
];

/// Bring the descriptor in line with the properties.
fn describe(entry: &DeviceEntry) {
    let properties = entry.properties();
    let text = |property| properties.string(property).map(str::to_owned);
    let firmware = text(prop::TRACKING_FIRMWARE_VERSION).or_else(|| properties.uint64(prop::FIRMWARE_VERSION).map(|number| number.to_string()));
    let hand = match properties.int32(prop::CONTROLLER_ROLE_HINT) {
        Some(1) => Some(Handedness::Left),
        Some(2) => Some(Handedness::Right),
        // It fits both, like the controllers of the Vive.
        Some(0) => Some(Handedness::Any),
        // Treadmills, styluses, and what doesn't want to be a hand.
        _ => None,
    };
    // Icons are named `{driver}/icons/...`.  The driver in the braces is
    // often one that has nothing but pictures: `lighthouse` uses `{htc}`.
    let icon = properties.string(prop::NAMED_ICON_PATH_READY).or_else(|| properties.string(prop::NAMED_ICON_PATH_OFF));
    let icon_driver = icon.and_then(|path| path.strip_prefix('{')?.split_once('}')).map(|(driver, _)| driver.to_owned());
    entry.update_descriptor(|descriptor| {
        descriptor.model = text(prop::MODEL_NUMBER).unwrap_or_default();
        descriptor.manufacturer = text(prop::MANUFACTURER_NAME).unwrap_or_default();
        descriptor.firmware = firmware.unwrap_or_default();
        if let Some(system) = text(prop::TRACKING_SYSTEM_NAME) {
            descriptor.tracking_system = system;
        }
        descriptor.handedness = hand;
        descriptor.appearance = DeviceAppearance {
            render_model: text(prop::RENDER_MODEL_NAME),
            icon_driver: icon_driver.or_else(|| text(prop::RESOURCE_ROOT)).or_else(|| Some(descriptor.provider.clone())),
            icon_key: text(prop::MODEL_NUMBER),
            // An empty one is none: it's how a driver says so in its table.
            status_icons: STATUS_ICONS
                .into_iter()
                .filter_map(|(property, name)| Some((name.to_owned(), text(property).filter(|path| !path.trim().is_empty())?)))
                .collect(),
        };
    });
}

/// The modes a headset offers: one size at every refresh rate.
pub(crate) fn display_modes(properties: &PropertyStore, size: [u32; 2]) -> Vec<DisplayMode> {
    let rates = properties
        .get(prop::DISPLAY_AVAILABLE_FRAME_RATES)
        .and_then(PropertyValue::as_floats)
        .filter(|rates| !rates.is_empty())
        .or_else(|| properties.float(prop::DISPLAY_FREQUENCY).map(|rate| vec![rate]))
        .unwrap_or_default();
    rates
        .into_iter()
        .filter(|rate| rate.is_finite() && *rate > 0.0)
        .map(|rate| DisplayMode { width: size[0], height: size[1], refresh_mhz: (rate * 1000.0).round() as u32 })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batteries_are_only_known_when_the_driver_says_so() {
        let store = |values: &[(u32, PropertyValue)]| values.iter().cloned().collect::<PropertyStore>();
        assert_eq!(battery(&store(&[])), None);
        assert_eq!(battery(&store(&[(prop::DEVICE_IS_CHARGING, PropertyValue::bool(true))])), None);
        let half = (prop::DEVICE_BATTERY_PERCENTAGE, PropertyValue::float(0.5));
        assert_eq!(battery(&store(std::slice::from_ref(&half))), Some(BatteryStatus { level: Some(0.5), charging: false }));
        let none = (prop::DEVICE_PROVIDES_BATTERY_STATUS, PropertyValue::bool(false));
        assert_eq!(battery(&store(&[half, none])), None);
        let has_one = (prop::DEVICE_PROVIDES_BATTERY_STATUS, PropertyValue::bool(true));
        assert_eq!(battery(&store(std::slice::from_ref(&has_one))), Some(BatteryStatus { level: None, charging: false }));
        let nonsense = (prop::DEVICE_BATTERY_PERCENTAGE, PropertyValue::float(f32::NAN));
        assert_eq!(battery(&store(&[has_one, nonsense])), Some(BatteryStatus { level: None, charging: false }));
    }

    #[test]
    fn every_refresh_rate_is_a_mode() {
        let mut store = PropertyStore::new();
        assert!(display_modes(&store, [1080, 1200]).is_empty());
        store.set(prop::DISPLAY_FREQUENCY, PropertyValue::float(90.0));
        assert_eq!(display_modes(&store, [1080, 1200]), [DisplayMode { width: 1080, height: 1200, refresh_mhz: 90_000 }]);
        store.set(prop::DISPLAY_AVAILABLE_FRAME_RATES, PropertyValue::floats(&[72.0, 119.88, f32::NAN]));
        let rates: Vec<u32> = display_modes(&store, [1080, 1200]).iter().map(|mode| mode.refresh_mhz).collect();
        assert_eq!(rates, [72_000, 119_880]);
    }

    #[test]
    fn unknown_classes_are_no_devices() {
        assert_eq!(class_of(1), Some(DeviceClass::HeadMountedDisplay));
        assert_eq!(class_of(5), Some(DeviceClass::DisplayRedirect));
        for wrong in [0, 6, 254, -1] {
            assert_eq!(class_of(wrong), None);
        }
    }
}
