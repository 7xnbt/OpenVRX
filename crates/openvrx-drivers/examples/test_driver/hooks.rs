//! Replacing functions of the host, to see what other drivers do.
//!
//! Several real drivers do this: they change the poses of devices that belong
//! to another driver.  They rely on all drivers sharing one table.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

#[cfg(windows)]
use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_READWRITE};

use crate::sdk::{Host, Object, Pose};

/// `TrackedDevicePoseUpdated`
const POSE: usize = 1;
/// `VsyncEvent`
const REFRESH: usize = 2;

/// The functions that were there before.
static POSE_BEFORE: AtomicUsize = AtomicUsize::new(0);
static REFRESH_BEFORE: AtomicUsize = AtomicUsize::new(0);
/// How many poses went past.
static POSES: AtomicU32 = AtomicU32::new(0);

/// Put another function into the table of `IVRServerDriverHost`.  Returns
/// the one that was there.
#[cfg(not(windows))]
fn replace(host: &Host, place: usize, function: usize) -> usize {
    // SAFETY: the object begins with the address of its table, which has
    // that many functions; the page is made writable first.
    unsafe {
        let entry = (*host.server.cast::<*mut usize>()).add(place);
        let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
        let start = entry as usize / page * page;
        // It stays writable: nothing else says how it was before.
        if libc::mprotect(start as *mut c_void, page, libc::PROT_READ | libc::PROT_WRITE) != 0 {
            host.log("wrong: the host's table can't be changed");
            return 0;
        }
        let old = entry.read_volatile();
        entry.write_volatile(function);
        old
    }
}

/// Put another function into the table of `IVRServerDriverHost`.  Returns
/// the one that was there.
#[cfg(windows)]
fn replace(host: &Host, place: usize, function: usize) -> usize {
    // SAFETY: the object begins with the address of its table, which has
    // that many functions; the page is made writable first.
    unsafe {
        let entry = (*host.server.cast::<*mut usize>()).add(place);
        let mut before = 0;
        if VirtualProtect(entry.cast::<c_void>(), size_of::<usize>(), PAGE_READWRITE, &mut before) == 0 {
            host.log("wrong: the host's table can't be changed");
            return 0;
        }
        let old = entry.read_volatile();
        entry.write_volatile(function);
        VirtualProtect(entry.cast::<c_void>(), size_of::<usize>(), before, &mut before);
        old
    }
}

/// Count the poses of all drivers, until [`stop_watching_poses`].
pub fn watch_poses(host: &Host) {
    POSE_BEFORE.store(replace(host, POSE, pose_updated as *const () as usize), Ordering::SeqCst);
}

/// Put the function back, if it was replaced.
pub fn stop_watching_poses(host: &Host) {
    let before = POSE_BEFORE.load(Ordering::SeqCst);
    if before == 0 {
        return;
    }
    replace(host, POSE, before);
    // Another driver's thread may be in the function below.
    std::thread::sleep(Duration::from_millis(50));
    host.log(&format!("saw {} poses", POSES.load(Ordering::SeqCst)));
}

/// Replace a function and never put it back.
pub fn watch_refreshes(host: &Host) {
    REFRESH_BEFORE.store(replace(host, REFRESH, refresh as *const () as usize), Ordering::SeqCst);
}

// SAFETY, for both: they get what their host gets, and pass it on to the
// function that was there before them.

unsafe extern "system" fn pose_updated(this: Object, device: u32, pose: *const Pose, size: u32) {
    POSES.fetch_add(1, Ordering::SeqCst);
    while POSE_BEFORE.load(Ordering::SeqCst) == 0 {
        // It's in the table already, but not yet written down here.
        std::thread::yield_now();
    }
    let before: unsafe extern "system" fn(Object, u32, *const Pose, u32) = std::mem::transmute(POSE_BEFORE.load(Ordering::SeqCst));
    before(this, device, pose, size);
}

unsafe extern "system" fn refresh(this: Object, seconds_from_now: f64) {
    while REFRESH_BEFORE.load(Ordering::SeqCst) == 0 {
        std::thread::yield_now();
    }
    let before: unsafe extern "system" fn(Object, f64) = std::mem::transmute(REFRESH_BEFORE.load(Ordering::SeqCst));
    before(this, seconds_from_now);
}
