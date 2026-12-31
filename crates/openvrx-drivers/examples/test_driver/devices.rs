//! The devices the test driver pretends to have.

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::checks::{self, Checks};
use crate::motion::Motion;
use crate::sdk::{Event, Functions, Host, Object, Pose, TrackedPose, Vibration};
use crate::{camera, display, driver, headset_camera, lock, note, Driver};

/// The index of a device that wasn't activated.
const NOWHERE: u32 = u32::MAX;

/// What a device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Headset,
    /// A headset like ALVR's: it says neither what kind of controller it is
    /// nor where its input profile is.
    PlainHeadset,
    LeftHand,
    RightHand,
    /// A controller for either hand, like the Vive's.
    Wand,
    Tracker,
    /// A base station.
    Station,
    Redirect,
}

impl Kind {
    pub fn by_name(name: &str) -> Option<Self> {
        Some(match name {
            "headset" => Self::Headset,
            "plain-headset" => Self::PlainHeadset,
            "left" => Self::LeftHand,
            "right" => Self::RightHand,
            "wand" => Self::Wand,
            "tracker" => Self::Tracker,
            "station" => Self::Station,
            "redirect" => Self::Redirect,
            _ => return None,
        })
    }

    /// `ETrackedDeviceClass`
    fn class(self) -> i32 {
        match self {
            Self::Headset | Self::PlainHeadset => 1,
            Self::LeftHand | Self::RightHand | Self::Wand => 2,
            Self::Tracker => 3,
            Self::Station => 4,
            Self::Redirect => 5,
        }
    }
}

/// The components of a controller, by the handles the host gave them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Components {
    pub button: u64,
    pub trigger: u64,
    pub stick: u64,
    pub motor: u64,
    pub hand: u64,
    pub tip: u64,
}

/// A device.  All the host sees of it is the address of its functions at the
/// beginning.
#[repr(C)]
pub struct Device {
    functions: &'static Functions<6>,
    pub kind: Kind,
    pub serial: CString,
    index: AtomicU32,
    connected: AtomicBool,
    /// It rests, and sends no poses.
    silent: AtomicBool,
    /// How a test has it move, in place of the pose of its kind.
    motion: Mutex<Option<Motion>>,
    pub components: OnceLock<Components>,
}

/// `ITrackedDeviceServerDriver`.
static DEVICE_FUNCTIONS: Functions<6> = Functions([
    activate as *const (),
    deactivate as *const (),
    enter_standby as *const (),
    get_component as *const (),
    debug_request as *const (),
    get_pose as *const (),
]);

/// Tell the host about a new device.  Returns whether it was accepted.
pub fn add(driver: &Driver, kind: Kind, serial: &str) -> bool {
    let device: &'static Device = Box::leak(Box::new(Device {
        functions: &DEVICE_FUNCTIONS,
        kind,
        serial: CString::new(serial).unwrap_or_default(),
        index: AtomicU32::new(NOWHERE),
        connected: AtomicBool::new(true),
        silent: AtomicBool::new(false),
        motion: Mutex::new(None),
        components: OnceLock::new(),
    }));
    let accepted = driver.host.add_device(&device.serial, kind.class(), std::ptr::from_ref(device).cast_mut().cast());
    if accepted {
        lock(&driver.devices).push(device);
    }
    accepted
}

impl Device {
    pub fn index(&self) -> u32 {
        self.index.load(Ordering::SeqCst)
    }

    fn serial(&self) -> String {
        self.serial.to_string_lossy().into_owned()
    }

    /// Send the device's pose, if it has been activated.
    pub fn send_pose(&self, host: &Host) {
        if self.index() != NOWHERE && !self.silent.load(Ordering::SeqCst) {
            host.pose_updated(self.index(), &self.pose());
        }
    }

    /// A pose with something else in every field.  The tests know what the
    /// host has to make of it.
    fn pose(&self) -> Pose {
        const HALF: f64 = std::f64::consts::FRAC_1_SQRT_2;
        let still = Pose {
            time_offset: 0.0,
            world_from_driver_rotation: [1.0, 0.0, 0.0, 0.0],
            world_from_driver_translation: [0.0; 3],
            driver_from_head_rotation: [1.0, 0.0, 0.0, 0.0],
            driver_from_head_translation: [0.0; 3],
            position: [0.0, 1.7, 0.0],
            velocity: [0.0; 3],
            acceleration: [0.0; 3],
            rotation: [1.0, 0.0, 0.0, 0.0],
            angular_velocity: [0.0; 3],
            angular_acceleration: [0.0; 3],
            result: 200,
            valid: true,
            drifts: false,
            head_model: false,
            connected: self.connected.load(Ordering::SeqCst),
        };
        if let Some(motion) = &*lock(&self.motion) {
            return motion.pose(still);
        }
        match self.kind {
            Kind::LeftHand | Kind::RightHand => Pose {
                // A quarter turn about y, in the order w, x, y, z.
                world_from_driver_rotation: [HALF, 0.0, HALF, 0.0],
                world_from_driver_translation: [10.0, 0.0, 0.0],
                // A quarter turn about z.
                driver_from_head_rotation: [HALF, 0.0, 0.0, HALF],
                driver_from_head_translation: [0.0, 0.0, 0.5],
                position: [0.0, 1.0, -2.0],
                velocity: [0.0, 0.0, -1.0],
                acceleration: [7.0, 8.0, 9.0],
                angular_velocity: [0.0, 2.0, 0.0],
                angular_acceleration: [7.0, 8.0, 9.0],
                ..still
            },
            // Half a metre to the right of the headset, which looks down -z.
            Kind::Wand => Pose { position: [0.5, 1.2, -0.3], ..still },
            Kind::Tracker => Pose { result: 201, valid: false, ..still },
            Kind::Headset | Kind::PlainHeadset | Kind::Station | Kind::Redirect => still,
        }
    }
}

/// # Safety
/// `this` must be a pointer to one of the devices above, which are never
/// freed.
unsafe fn device(this: Object) -> &'static Device {
    &*this.cast::<Device>()
}

// SAFETY, for the functions below: the host passes the object it got from
// `add`, and what the header says.

unsafe extern "system" fn activate(this: Object, index: u32) -> i32 {
    let Some(driver) = driver() else { return 200 };
    let (host, device) = (&driver.host, device(this));
    if device.kind == Kind::Tracker {
        let error = host.int32(&driver.section, "activate_error").0;
        if error != 0 {
            return error;
        }
    }
    device.index.store(index, Ordering::SeqCst);
    let container = host.container(index);
    checks::container(host, container, &device.serial());
    match device.kind {
        Kind::Headset => {
            display::describe(host, container, &host.string(&driver.section, "rates").0);
            // Like Oasis: an input profile, and no kind of controller.
            host.set_text(container, 1037, "{mine}/input/headset_profile.json");
        }
        Kind::PlainHeadset => {
            display::describe(host, container, &host.string(&driver.section, "rates").0);
            for (property, text) in [
                (1000, "oculus"),
                (1001, "Miramar"),
                (5001, "{oculus}/icons/quest_headset_off.png"),
                (5002, "{oculus}/icons/quest_headset_searching.gif"),
                (5004, "{oculus}/icons/quest_headset_ready.png"),
                (5009, "{oculus}/icons/quest_headset_standby_alert.gif"),
            ] {
                host.set_text(container, property, text);
            }
        }
        Kind::LeftHand => activate_hand(host, container, device, 1),
        Kind::RightHand => activate_hand(host, container, device, 2),
        // `TrackedControllerRole_Invalid`: it fits both.
        Kind::Wand => activate_hand(host, container, device, 0),
        Kind::Tracker | Kind::Station | Kind::Redirect => {}
    }
    note(host, &format!("Activate {}", device.serial()));
    0
}

fn activate_hand(host: &Host, container: u64, device: &Device, role: i32) {
    let checks = Checks::new(host);
    for (property, text) in [
        (1000, "test"),
        (1001, "Test Controller"),
        (1003, "{test}controller"),
        (1005, "OpenVRX"),
        (1006, "1.2.3"),
        (5004, "{test}/icons/ready.png"),
        (7000, "test_controller"),
    ] {
        checks.equal("setting a text", host.set_text(container, property, text), 0);
    }
    checks.equal("setting the hand", host.set_property(container, 3007, 2, &role.to_le_bytes()), 0);
    checks.equal("setting whether there's a battery", host.set_property(container, 1026, 4, &[1]), 0);
    // `Prop_DeviceCanPowerOff_Bool`: it goes off in `EnterStandby`.
    checks.equal("setting that it can be turned off", host.set_property(container, 1027, 4, &[1]), 0);
    checks.equal("setting how full it is", host.set_property(container, 1012, 1, &0.5f32.to_le_bytes()), 0);

    let components = checks::components(host, container);
    let updates = [
        host.update_boolean(components.button, true, 0.0),
        host.update_scalar(components.trigger, 0.75, 0.0),
        host.update_scalar(components.stick, -0.5, 0.0),
        host.update_skeleton(components.hand, 0, &hand(0.01)),
        host.update_skeleton(components.hand, 1, &hand(0.02)),
        // A quarter turn about x, and a place.
        host.update_pose(components.tip, &[[1.0, 0.0, 0.0, 0.01], [0.0, 0.0, -1.0, 0.02], [0.0, 1.0, 0.0, 0.03]], 0.0),
    ];
    checks.equal("the first values", updates, [0; 6]);
    if device.components.set(components).is_err() {
        host.log("wrong: the device was activated twice");
    }
}

/// A hand whose bones are so many metres from one another, each turned half
/// way about another axis.
fn hand(distance: f32) -> [[f32; 8]; 31] {
    std::array::from_fn(|bone| {
        let mut transform = [bone as f32 * distance, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
        // w, x, y or z.
        transform[4 + bone % 4] = 1.0;
        transform
    })
}

unsafe extern "system" fn deactivate(this: Object) {
    let device = device(this);
    device.index.store(NOWHERE, Ordering::SeqCst);
    if let Some(driver) = driver() {
        note(&driver.host, &format!("Deactivate {}", device.serial()));
    }
}

unsafe extern "system" fn enter_standby(this: Object) {
    let device = device(this);
    // Like a controller of `lighthouse`, a hand goes off: its poses say it
    // isn't connected any more.  Others ignore the request.
    if matches!(device.kind, Kind::LeftHand | Kind::RightHand | Kind::Wand) {
        device.connected.store(false, Ordering::SeqCst);
    }
    if let Some(driver) = driver() {
        note(&driver.host, &format!("Standby {}", device.serial()));
    }
}

unsafe extern "system" fn get_component(this: Object, name: *const c_char) -> *mut c_void {
    let Some(driver) = driver().filter(|_| !name.is_null()) else { return null_mut() };
    let name = CStr::from_ptr(name);
    if matches!(device(this).kind, Kind::Headset | Kind::PlainHeadset) && name.to_bytes() == b"IVRCameraComponent_003" {
        return match driver.host.string(&driver.section, "camera").0.as_str() {
            "rgb24" => camera::component(),
            "empty" => camera::without_pixels(),
            "silent" => camera::silent(),
            "stuck" => camera::stuck(),
            "queue" => camera::with_queue(&driver.host),
            "lighthouse" => camera::like_lighthouse(&driver.host),
            kind @ ("vive" | "index" | "index-jpeg") => headset_camera::component(&driver.host, device(this).index(), kind),
            _ => null_mut(),
        };
    }
    let way = match device(this).kind {
        Kind::Headset | Kind::PlainHeadset => driver.host.string(&driver.section, "display").0,
        // It shows the headset's picture somewhere else.
        Kind::Redirect => "virtual".to_owned(),
        _ => return null_mut(),
    };
    display::component(&way, name)
}

unsafe extern "system" fn debug_request(this: Object, request: *const c_char, buffer: *mut c_char, size: u32) {
    let Some(driver) = driver().filter(|_| !request.is_null() && !buffer.is_null() && size > 0) else { return };
    let answer = obey(&driver, device(this), &CStr::from_ptr(request).to_string_lossy());
    let length = answer.len().min(size as usize - 1);
    std::ptr::copy_nonoverlapping(answer.as_ptr().cast(), buffer, length);
    *buffer.add(length) = 0;
}

/// Hosts don't ask for this any more.
#[cfg(windows)]
unsafe extern "system" fn get_pose(this: Object, result: *mut Pose) -> *mut Pose {
    result.write(device(this).pose());
    result
}

/// The same on Linux, where the compiler places a structure as C++ does.
#[cfg(not(windows))]
unsafe extern "system" fn get_pose(this: Object) -> Pose {
    device(this).pose()
}

/// Do what a test asks for.
pub fn obey(driver: &Driver, device: &Device, request: &str) -> String {
    let host = &driver.host;
    let (command, rest) = request.split_once(' ').unwrap_or((request, ""));
    let number = || rest.parse::<f32>().unwrap_or_default();
    let container = host.container(device.index());
    let components = device.components.get().copied().unwrap_or_default();
    let code = match command {
        // What has happened since the last time this was asked.
        "events" => return std::mem::take(&mut *lock(&driver.events)).join("\n"),
        // The poses of the first devices, as other drivers see them.
        "poses" => {
            let matrix = [[9.0; 4]; 3];
            let nothing = TrackedPose { matrix, velocity: [9.0; 3], angular_velocity: [9.0; 3], result: 9, valid: true, connected: true };
            let mut poses = [nothing; 4];
            host.raw_poses(0.0, &mut poses);
            return poses.iter().map(|pose| format!("{pose:?}")).collect::<Vec<_>>().join("\n");
        }
        "exiting" => return host.is_exiting().to_string(),
        "add" => {
            let (kind, serial) = rest.split_once(' ').unwrap_or((rest, rest));
            let added = Kind::by_name(kind).is_some_and(|kind| add(driver, kind, serial));
            return if added { "added" } else { "refused" }.to_owned();
        }
        "connected" => {
            device.connected.store(number() != 0.0, Ordering::SeqCst);
            0
        }
        "silent" => {
            device.silent.store(number() != 0.0, Ordering::SeqCst);
            0
        }
        // See the module `motion`; without anything the pose of its kind again.
        "motion" => {
            let motion = Motion::by_words(rest);
            let code = i32::from(motion.is_none() && !rest.is_empty());
            *lock(&device.motion) = motion;
            code
        }
        "press" => host.update_boolean(components.button, number() != 0.0, 0.0),
        "pull" => host.update_scalar(components.trigger, number(), 0.0),
        // A text property: its number, then the text, which may have spaces.
        "text" => {
            let (property, text) = rest.split_once(' ').unwrap_or((rest, ""));
            host.set_text(container, property.parse().unwrap_or_default(), text)
        }
        // A thumbstick with both axes, made when it's first moved: x and y.
        "stick" => {
            let [x, y] = [0, 1].map(|place| rest.split(' ').nth(place).and_then(|word| word.parse::<f32>().ok()).unwrap_or_default());
            let (stick_x, stick_y) = thumbstick(host, container);
            host.update_scalar(stick_x, x, 0.0).max(host.update_scalar(stick_y, y, 0.0))
        }
        // Its x alone.
        "stick-x" => host.update_scalar(thumbstick(host, container).0, number(), 0.0),
        "battery" => host.set_property(container, 1012, 1, &number().to_le_bytes()),
        "ipd" => host.set_property(container, 2003, 1, &number().to_le_bytes()),
        // 0 is none, as drivers of the first Vive leave it.
        "edid" => {
            let id = (number() as i32).to_le_bytes();
            host.set_property(container, 2011, 2, &id).max(host.set_property(container, 2015, 2, &id))
        }
        // How the picture is to be compressed on the cable: version, slices
        // and bits per pixel times 16, as the PS VR2's driver says it.
        "dsc" => {
            let numbers: Vec<i32> = rest.split(' ').map(|word| word.parse().unwrap_or_default()).collect();
            let set = |property, place: usize| host.set_property(container, property, 2, &numbers.get(place).copied().unwrap_or_default().to_le_bytes());
            set(2110, 0).max(set(2111, 1)).max(set(2112, 2))
        }
        // The panel's delay and its refresh rate.
        "photons" => host.set_property(container, 2001, 1, &number().to_le_bytes()),
        "hz" => host.set_property(container, 2002, 1, &number().to_le_bytes()),
        // Programs draw with eyes that aren't turned, as the Index's driver
        // says it.
        "straight" => host.set_property(container, 2094, 4, &[u8::from(number() != 0.0)]),
        // The graphics card it works with, by its LUID.
        "graphics-card" => host.set_property(container, 2045, 3, &rest.parse::<u64>().unwrap_or_default().to_le_bytes()),
        "setting" => host.set_float(&driver.section, "asked", number()),
        "camera" => return camera::calls(),
        "camera-empty" => {
            camera::send_empty();
            0
        }
        "camera-delay" => {
            headset_camera::delay(number() as u32);
            0
        }
        "camera-busy" => {
            headset_camera::busy(number() != 0.0);
            0
        }
        "camera-pixels" => {
            camera::send_pixels();
            0
        }
        "restart" => {
            host.request_restart("a new mode", "C:\\mode.exe", "-fast", "C:\\");
            0
        }
        // `VREvent_DriverRequestedQuit`
        "quit" => {
            host.vendor_event(device.index(), 704, &[0; 6], 0.0);
            0
        }
        _ => return display::obey(host, device, command, rest),
    };
    format!("error {code}")
}

/// The axes of a device's thumbstick.  Making a component again gives the
/// one that was made before.
fn thumbstick(host: &Host, container: u64) -> (u64, u64) {
    (host.create_scalar(container, "/input/thumbstick/x", true).0, host.create_scalar(container, "/input/thumbstick/y", true).0)
}

/// An event from `PollNextEvent`, for the tests to read.
pub fn in_words(driver: &Driver, event: &Event) -> String {
    let about = event.device as i32;
    // A copy: where the event is packed, nothing may point into it.
    let data = event.data;
    match event.kind {
        // `VREvent_Input_HapticVibration`
        1700 => {
            // SAFETY: the data of an event is larger than this, and any
            // bits are numbers.
            let vibration: Vibration = unsafe { data.as_ptr().cast::<Vibration>().read() };
            let devices = lock(&driver.devices).clone();
            let device = devices.iter().find(|device| driver.host.container(device.index()) == vibration.container);
            let motor = device.and_then(|device| device.components.get()).is_some_and(|components| components.motor == vibration.component);
            let name = device.map_or_else(|| "nobody".to_owned(), |device| device.serial());
            format!("vibrate {name} {motor} {} {} {}", vibration.seconds, vibration.frequency, vibration.amplitude)
        }
        // `VREvent_PropertyChanged`: the container and the property.
        111 => format!("property {about} {:#x} {}", data[0], data[1] as u32),
        // `VREvent_IpdChanged`
        105 => format!("ipd {}", f32::from_bits(data[0] as u32)),
        // `VREvent_StatusUpdate`: the state of VR as a whole.
        900 => format!("status {}", data[0] as u32),
        kind => format!("event {kind} {about}"),
    }
}
