//! A driver for the tests of `openvrx-drivers`.
//!
//! It's a library like those that come with headsets: it exports
//! `HmdDriverFactory` and talks to its host through nothing but tables of
//! functions.  What it knows about them is in [`sdk`], taken from Valve's
//! headers and not from OpenVRX.
//!
//! It checks what the host answers, and writes a line to its log for each
//! thing: `ok: …` or `wrong: …`.  The tests read that log.  They tell a
//! device what to do next with requests ([`devices::obey`]), and the driver
//! as a whole with these settings in its section:
//!
//! | setting | what it does |
//! | --- | --- |
//! | `devices` | which devices it has, separated by spaces: `headset`, `left`, `right`, `tracker`, `redirect` |
//! | `display` | how the headset shows pictures: `panel`, `direct`, `virtual` or `none` |
//! | `rates` | refresh rates the headset offers, separated by spaces; without them it has one |
//! | `init_seconds` | how long `Init` takes |
//! | `init_error` | what `Init` returns |
//! | `init_ends_process` | `Init` ends the whole process, as a crash would |
//! | `activate_error` | what `Activate` of the tracker returns |
//! | `hook` | it replaces a function of the host: `removed` puts it back in `Cleanup`, `kept` doesn't |
//! | `stray_thread` | a thread goes on after `Cleanup` |

mod camera;
mod checks;
mod devices;
mod display;
mod headset_camera;
mod hooks;
mod motion;
mod sdk;

use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use devices::{Device, Kind};
use sdk::{Functions, Host, Object};

/// The driver while it runs.
pub struct Driver {
    pub host: Host,
    /// The section with its settings.
    pub section: String,
    pub devices: Mutex<Vec<&'static Device>>,
    /// What `PollNextEvent` returned, in words.
    pub events: Mutex<Vec<String>>,
    ending: AtomicBool,
    poses: Mutex<Option<JoinHandle<()>>>,
}

static DRIVER: Mutex<Option<Arc<Driver>>> = Mutex::new(None);

/// The driver, if `Init` succeeded and `Cleanup` wasn't called yet.
pub fn driver() -> Option<Arc<Driver>> {
    lock(&DRIVER).clone()
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `IServerTrackedDeviceProvider`.
static PROVIDER_FUNCTIONS: Functions<7> = Functions([
    init as *const (),
    cleanup as *const (),
    get_interface_versions as *const (),
    run_frame as *const (),
    should_block_standby_mode as *const (),
    enter_standby as *const (),
    leave_standby as *const (),
]);

/// The object behind it.
static PROVIDER: &Functions<7> = &PROVIDER_FUNCTIONS;

/// # Safety
/// `name` must be a text or null, `error` a place or null.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn HmdDriverFactory(name: *const c_char, error: *mut i32) -> *mut c_void {
    headset_camera::loaded();
    if !name.is_null() && CStr::from_ptr(name) == c"IServerTrackedDeviceProvider_004" {
        return (&raw const PROVIDER).cast_mut().cast();
    }
    if !error.is_null() {
        *error = 105;
    }
    null_mut()
}

// SAFETY, for the functions below: the host calls them in the order the
// header lays down, with what the header says.

unsafe extern "system" fn init(_this: Object, context: Object) -> i32 {
    let host = match Host::new(context) {
        Ok(host) => host,
        Err(error) => return error,
    };
    let name = host.text_property(host.handle(), 1000);
    let section = format!("driver_{name}");
    if host.bool(&section, "init_ends_process").0 {
        std::process::exit(3);
    }
    std::thread::sleep(Duration::from_secs_f32(host.float(&section, "init_seconds").0.max(0.0)));
    let error = host.int32(&section, "init_error").0;
    if error != 0 {
        return error;
    }
    checks::driver(&host, &name, &section);
    let driver = Arc::new(Driver {
        host,
        section,
        devices: Mutex::default(),
        events: Mutex::default(),
        ending: AtomicBool::new(false),
        poses: Mutex::default(),
    });
    *lock(&DRIVER) = Some(Arc::clone(&driver));

    for word in host.string(&driver.section, "devices").0.split_whitespace() {
        let Some(kind) = Kind::by_name(word) else {
            host.log(&format!("wrong: there is no kind of device `{word}`"));
            continue;
        };
        devices::add(&driver, kind, &format!("{name}-{word}"));
    }
    match host.string(&driver.section, "hook").0.as_str() {
        "removed" => hooks::watch_poses(&host),
        "kept" => hooks::watch_refreshes(&host),
        _ => {}
    }
    if host.bool(&driver.section, "stray_thread").0 {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_millis(50));
        });
    }
    let sender = Arc::clone(&driver);
    *lock(&driver.poses) = Some(std::thread::spawn(move || send_poses(&sender)));
    host.log("started");
    0
}

/// Poses come from a thread of the driver's own, as in most drivers.
fn send_poses(driver: &Driver) {
    while !driver.ending.load(Ordering::SeqCst) {
        let devices = lock(&driver.devices).clone();
        for device in devices {
            device.send_pose(&driver.host);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

unsafe extern "system" fn cleanup(_this: Object) {
    let Some(driver) = lock(&DRIVER).take() else { return };
    driver.ending.store(true, Ordering::SeqCst);
    let thread = lock(&driver.poses).take();
    if thread.is_some_and(|thread| thread.join().is_err()) {
        driver.host.log("wrong: the thread with the poses panicked");
    }
    hooks::stop_watching_poses(&driver.host);
    note(&driver.host, "Cleanup");
}

unsafe extern "system" fn get_interface_versions(_this: Object) -> *const *const c_char {
    struct List([*const c_char; 4]);
    // SAFETY: the texts are constants.
    unsafe impl Sync for List {}
    static LIST: List = List([
        c"IServerTrackedDeviceProvider_004".as_ptr(),
        c"ITrackedDeviceServerDriver_005".as_ptr(),
        c"IVRDisplayComponent_003".as_ptr(),
        std::ptr::null(),
    ]);
    LIST.0.as_ptr()
}

unsafe extern "system" fn run_frame(_this: Object) {
    let Some(driver) = driver() else { return };
    while let Some(event) = driver.host.next_event() {
        let text = devices::in_words(&driver, &event);
        lock(&driver.events).push(text);
    }
}

unsafe extern "system" fn should_block_standby_mode(_this: Object) -> bool {
    false
}

unsafe extern "system" fn enter_standby(_this: Object) {
    if let Some(driver) = driver() {
        note(&driver.host, "EnterStandby");
    }
}

unsafe extern "system" fn leave_standby(_this: Object) {}

/// Write down that something happened, and when: the tests compare the times
/// of several drivers.
pub fn note(host: &Host, what: &str) {
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    host.log(&format!("{time} {what}"));
}
