//! Help for the tests with real libraries.
//!
//! The driver they load is `examples/test_driver`, which `cargo test` builds
//! along with the tests.  Each test has a folder of its own with copies of
//! it, so that one test's libraries have nothing to do with another's.

// Every file in `tests` is a program of its own, and none uses all of this.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_core::crash_report::CrashReport;
use openvrx_core::registry::DeviceEntry;
use openvrx_core::Runtime;
use openvrx_drivers::{DriverHost, DriverPlaces, DriverState, DriverStatus, HostEvent, HostOptions, SettingValue};

/// How long a test waits for something that should happen at once.
const PATIENCE: Duration = Duration::from_secs(20);

/// Wait until something is true.
#[track_caller]
pub fn wait_until(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "this didn't happen: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The library of the test driver, next to this program.
fn test_driver() -> PathBuf {
    let this = std::env::current_exe().unwrap();
    let name = if cfg!(windows) { "test_driver.dll" } else { "libtest_driver.so" };
    let file = this.parent().and_then(Path::parent).unwrap().join("examples").join(name);
    assert!(file.is_file(), "{} is missing; `cargo build --example test_driver` makes it", file.display());
    file
}

/// Where a driver's library is in its folder.
pub fn library(name: &str) -> String {
    if cfg!(windows) {
        format!("bin/win64/driver_{name}.dll")
    } else {
        format!("bin/linux64/driver_{name}.so")
    }
}

/// A folder for one test, with drivers in it.
pub struct Place(PathBuf);

impl Place {
    /// An empty one.  The name must be that of the test.
    pub fn new(name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("openvrx-drivers").join(name);
        // Libraries that stay loaded can't be deleted until the program that
        // loaded them has ended, so the last run may have left something.
        if path.exists() {
            std::fs::remove_dir_all(&path).unwrap();
        }
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// One that another process made.
    pub fn existing(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Install the test driver under this name, with these manifest entries
    /// besides its name.
    pub fn install(&self, name: &str, manifest: &str) -> PathBuf {
        let root = self.install_without_library(name, manifest);
        let library = root.join(library(name));
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::copy(test_driver(), library).unwrap();
        root
    }

    /// The same with the library left out.
    pub fn install_without_library(&self, name: &str, manifest: &str) -> PathBuf {
        let root = self.path().join("drivers").join(name);
        let comma = if manifest.is_empty() { "" } else { ", " };
        for (file, text) in [
            ("driver.vrdrivermanifest", format!("{{ \"name\": \"{name}\"{comma}{manifest} }}")),
            ("resources/greeting.txt", "good day".to_owned()),
            ("resources/texts/greeting.txt", "good morning".to_owned()),
            ("resources/input/headset_profile.json", "{ \"jsonid\": \"input_profile\", \"controller_type\": \"test_headset\" }".to_owned()),
            ("resources/settings/default.vrsettings", format!("{{ \"driver_{name}\": {{ \"greeting\": \"hello\" }} }}")),
        ] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        root
    }

    /// A host with the drivers of this folder, and a runtime for them.
    pub fn start(&self) -> Started {
        self.start_after(Vec::new())
    }

    /// The same after earlier runs that wrote these reports.
    pub fn start_after(&self, crashes: Vec<CrashReport>) -> Started {
        let (sender, events) = mpsc::channel();
        let options = HostOptions {
            places: DriverPlaces { own: vec![self.path().join("drivers")], ..DriverPlaces::default() },
            data_dir: self.path().join("data"),
            events: Some(sender),
            crashes,
        };
        Started::new(options, events)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // What a library that stays loaded keeps in place is removed by the
        // next run; see `new`.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A running host.  It ends when this is dropped.
pub struct Started {
    pub host: Arc<DriverHost>,
    pub runtime: Runtime,
    events: Receiver<HostEvent>,
}

impl Started {
    pub fn new(options: HostOptions, events: Receiver<HostEvent>) -> Self {
        let host = DriverHost::new(options).unwrap();
        let runtime = Runtime::new();
        runtime.start().unwrap();
        Self { host, runtime, events }
    }

    /// Set a setting in a driver's section.
    pub fn set(&self, driver: &str, key: &str, value: impl Into<SettingValue>) {
        self.host.set_setting(&format!("driver_{driver}"), key, value.into()).unwrap();
    }

    /// Have a driver started, and don't wait.
    pub fn add(&self, driver: &str) {
        self.runtime.add_provider(self.host.provider(driver).unwrap());
    }

    /// Start a driver and wait until it runs.
    #[track_caller]
    pub fn run(&self, driver: &str) {
        self.add(driver);
        self.wait_for(driver, DriverState::Running);
    }

    #[track_caller]
    pub fn wait_for(&self, driver: &str, state: DriverState) {
        wait_until(&format!("`{driver}` is {state:?}; it is {:?}", self.status(driver)), || self.status(driver).state == state);
    }

    pub fn status(&self, driver: &str) -> DriverStatus {
        self.host.drivers().into_iter().find(|status| status.name == driver).unwrap()
    }

    /// The device with this serial number, once it has been activated.
    #[track_caller]
    pub fn device(&self, serial: &str) -> Arc<DeviceEntry> {
        let find = || self.runtime.registry().get_by_serial(serial).filter(|device| device.activated());
        wait_until(&format!("there is a device {serial}"), || find().is_some());
        find().unwrap()
    }

    /// Have the test driver do something for one of its devices.
    #[track_caller]
    pub fn ask(&self, device: &DeviceEntry, request: &str) -> String {
        self.host.debug_request(device.id(), request).unwrap()
    }

    /// The lines a driver wrote.
    pub fn log(&self, driver: &str) -> Vec<String> {
        self.host.recent_log(driver).unwrap()
    }

    /// Everything the driver checked was right, and it checked something.
    #[track_caller]
    pub fn assert_checked(&self, driver: &str, at_least: usize) {
        // The driver may still be writing its last lines.
        let checked = || self.log(driver).iter().filter(|line| line.starts_with("ok:")).count();
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while checked() < at_least && std::time::Instant::now() < patience {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let log = self.log(driver);
        let wrong: Vec<&String> = log.iter().filter(|line| line.starts_with("wrong:")).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        let right = log.iter().filter(|line| line.starts_with("ok:")).count();
        assert!(right >= at_least, "only {right} things were checked: {log:#?}");
    }

    /// What the host told the program since the last time.
    pub fn events(&self) -> Vec<HostEvent> {
        self.events.try_iter().collect()
    }

    /// When the driver wrote that this happened; see `note` in the test
    /// driver.
    #[track_caller]
    pub fn time_of(&self, driver: &str, what: &str) -> u128 {
        let log = self.log(driver);
        let time = log.iter().rev().find_map(|line| line.split_once(' ').filter(|(_, rest)| *rest == what)?.0.parse().ok());
        time.unwrap_or_else(|| panic!("`{what}` isn't in {log:#?}"))
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        self.host.shutdown();
        self.runtime.shutdown();
    }
}

/// Whether two numbers are the same but for rounding.
pub fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

/// The same for several.
#[track_caller]
pub fn assert_near<const N: usize>(got: [f32; N], expected: [f32; N]) {
    assert!(got.iter().zip(&expected).all(|(a, b)| near(*a, *b)), "{got:?} instead of {expected:?}");
}
