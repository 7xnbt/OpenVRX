//! What the log says about the start of a driver.  The log belongs to the whole
//! process, so this is the only test in it.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::io::{self, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use common::{library, wait_until, Place};
use openvrx_core::crash_report;

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static WATCHED: AtomicU32 = AtomicU32::new(0);
/// Lines about missing interfaces when the driver's code had just run.
static MISSED: AtomicU32 = AtomicU32::new(0);
/// What such a line says.
const MISSES: &str = "OpenVRX doesn't have";

struct ToLog;

impl Write for ToLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        LOG.lock().unwrap_or_else(PoisonError::into_inner).extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn lines_with(text: &str) -> Vec<String> {
    let log = String::from_utf8_lossy(&LOG.lock().unwrap_or_else(PoisonError::into_inner)).into_owned();
    log.lines().filter(|line| line.contains(text)).map(str::to_owned).collect()
}

#[test]
fn a_start_says_which_driver_it_is_and_at_once_what_it_misses() {
    tracing_subscriber::fmt().with_ansi(false).with_writer(|| ToLog).init();
    crash_report::watch_with(|| {
        WATCHED.fetch_add(1, Ordering::Relaxed);
        MISSED.store(lines_with(MISSES).len() as u32, Ordering::Relaxed);
    });
    let place = Place::new("a_start_says_which_driver_it_is_and_at_once_what_it_misses");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.run("mine");
    wait_until("the start in the log", || !lines_with("a driver was started").is_empty());

    let which = lines_with("a driver is about to start");
    assert_eq!(which.len(), 1, "{which:?}");
    let size = std::fs::metadata(place.path().join("drivers/mine").join(library("mine"))).unwrap().len();
    assert!(which[0].contains("INFO") && which[0].contains(&format!("size={size} changed=20")) && which[0].contains(" UTC"), "{which:?}");
    // The driver asks for three of these.  If it crashed over one, nothing
    // that comes after its code would be logged.
    let missed = lines_with(MISSES);
    assert_eq!((missed.len(), MISSED.load(Ordering::Relaxed)), (3, 3), "{missed:?}");
    assert!(missed.iter().all(|line| line.contains("INFO")), "{missed:?}");
    assert!(["IVRNothing_001", "IVRServerDriverHost_004"].iter().all(|name| missed.iter().any(|line| line.contains(name))), "{missed:?}");
    // It may have asked to be told of crashes when it was loaded and in `Init`.
    assert_eq!(WATCHED.load(Ordering::Relaxed), 2);
}
