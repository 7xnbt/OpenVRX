//! The displays Windows knows.

use std::collections::BTreeMap;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use openvrx_core::display::{EdidId, PixelRect};
use windows_sys::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_MONITOR_SPECIALIZATION,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_GET_MONITOR_SPECIALIZATION, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_ROTATION_ROTATE270, DISPLAYCONFIG_ROTATION_ROTATE90, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ALL_PATHS, QDC_INCLUDE_HMD,
};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_SUCCESS, LUID};
use windows_sys::Win32::Graphics::Gdi::{DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_TARGET_IS_HMD};

use super::cfgmgr::{instance_of_interface, text, Node};
use crate::edid::{self, Edid};
use crate::panel::{Display, Reach};

/// The ways from a graphics card's outputs to its connectors, and the modes
/// in use.
struct Topology {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

impl Topology {
    fn read() -> io::Result<Self> {
        // Windows leaves headsets out unless asked for them. Versions that
        // don't know the flag refuse it.
        match Self::read_with(QDC_ALL_PATHS | QDC_INCLUDE_HMD) {
            Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => Self::read_with(QDC_ALL_PATHS),
            other => other,
        }
    }

    fn read_with(flags: u32) -> io::Result<Self> {
        let check = |result: u32| if result == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(result as i32)) };
        // A monitor can be plugged in between the two calls.
        for _ in 0..5 {
            let (mut paths, mut modes) = (0, 0);
            // SAFETY: both numbers are ours.
            check(unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) })?;
            // SAFETY: plain numbers, for which zero is a value like any other.
            let (no_path, no_mode): (DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_MODE_INFO) = unsafe { (zeroed(), zeroed()) };
            let mut topology = Self { paths: vec![no_path; paths as usize], modes: vec![no_mode; modes as usize] };
            // SAFETY: the two numbers are the lengths of the two buffers.
            let result =
                unsafe { QueryDisplayConfig(flags, &mut paths, topology.paths.as_mut_ptr(), &mut modes, topology.modes.as_mut_ptr(), null_mut()) };
            if result == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            check(result)?;
            topology.paths.truncate(paths as usize);
            topology.modes.truncate(modes as usize);
            return Ok(topology);
        }
        Err(io::Error::from_raw_os_error(ERROR_INSUFFICIENT_BUFFER as i32))
    }
}

fn is_active(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0
}

/// Every display that is connected, sorted by graphics card and connector.
pub(super) fn list() -> io::Result<Vec<Display>> {
    let topology = Topology::read()?;
    // A connector is in the list once for every output that could feed it. Only
    // one of these ways can be in use, and that's the one that says something.
    let mut connectors: BTreeMap<(i32, u32, u32), &DISPLAYCONFIG_PATH_INFO> = BTreeMap::new();
    for path in topology.paths.iter().filter(|path| path.targetInfo.targetAvailable != 0) {
        let target = &path.targetInfo;
        let best = connectors.entry((target.adapterId.HighPart, target.adapterId.LowPart, target.id)).or_insert(path);
        if is_active(path) {
            *best = path;
        }
    }
    Ok(connectors.into_values().map(|path| display(path, &topology)).collect())
}

/// Whether a display shows the same as another one ("Duplicate these displays"):
/// then both get their picture from one source.
fn is_copy(path: &DISPLAYCONFIG_PATH_INFO, paths: &[DISPLAYCONFIG_PATH_INFO]) -> bool {
    let source = |path: &DISPLAYCONFIG_PATH_INFO| (path.sourceInfo.adapterId.HighPart, path.sourceInfo.adapterId.LowPart, path.sourceInfo.id);
    is_active(path) && paths.iter().filter(|other| is_active(other) && source(other) == source(path)).count() > 1
}

fn display(path: &DISPLAYCONFIG_PATH_INFO, topology: &Topology) -> Display {
    let target = &path.targetInfo;
    let (reported, device) = target_name(target.adapterId, target.id);
    let instance = device.as_deref().and_then(instance_of_interface);
    // The name in the device's id comes from the display itself, also when
    // somebody has replaced its identification data since.
    let factory = instance.as_deref().and_then(|instance| edid::from_windows_name(instance.split('\\').nth(1)?));
    let edid = instance.as_deref().and_then(Node::find).and_then(Node::edid).and_then(|data| Edid::parse(&data));
    let id = factory.or(edid.map(|edid| edid.id)).or(reported);
    // Windows lists these only for those who ask for headsets, so they are never a
    // part of the desktop, also while a program shows something on one.
    let set_apart = target.statusFlags & DISPLAYCONFIG_TARGET_IS_HMD != 0;
    let is_headset = set_apart || is_specialized(target.adapterId, target.id);
    let reach = match desktop(path, &topology.modes) {
        Some(Reach::Desktop { monitor, .. }) if is_copy(path, &topology.paths) => Reach::Copy { monitor },
        Some(reach) if !set_apart => reach,
        _ if is_headset => Reach::Reserved { target: target.id },
        _ => Reach::Off,
    };
    Display {
        id,
        alias: edid.map(|edid| edid.id).or(reported).filter(|&alias| Some(alias) != id),
        container: edid.and_then(|edid| edid.container),
        headset: is_headset || edid.is_some_and(|edid| edid.headset),
        reach,
    }
}

/// Where on the desktop a display is. `None` when it isn't a part of it.
fn desktop(path: &DISPLAYCONFIG_PATH_INFO, modes: &[DISPLAYCONFIG_MODE_INFO]) -> Option<Reach> {
    if !is_active(path) {
        return None;
    }
    // SAFETY: without "virtual mode aware" in the query this is always the number of a mode.
    let number = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
    let mode = modes.get(number as usize).filter(|mode| mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)?;
    // SAFETY: `infoType` says that it's the mode of a source.
    let source = unsafe { mode.Anonymous.sourceMode };
    // The size is the picture's before it's turned. The desktop has it turned (checked
    // with a monitor on its side).
    let turned = matches!(path.targetInfo.rotation, DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270);
    let (width, height) = if turned { (source.height, source.width) } else { (source.width, source.height) };
    let rate = path.targetInfo.refreshRate;
    Some(Reach::Desktop {
        monitor: source_name(path.sourceInfo.adapterId, path.sourceInfo.id)?,
        bounds: PixelRect { x: source.position.x, y: source.position.y, width, height },
        refresh_hz: if rate.Denominator == 0 { 0.0 } else { (f64::from(rate.Numerator) / f64::from(rate.Denominator)) as f32 },
    })
}

/// Ask Windows for one of its structures about a source or a target.
///
/// # Safety
///
/// `T` must be the structure that belongs to `kind`. All of them start with the
/// header and consist of plain numbers.
unsafe fn device_info<T>(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, adapter: LUID, id: u32) -> Option<T> {
    // SAFETY: zero is a valid value for plain numbers.
    let mut info: T = unsafe { zeroed() };
    let header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size_of::<T>() as u32, adapterId: adapter, id };
    let start = (&raw mut info).cast::<DISPLAYCONFIG_DEVICE_INFO_HEADER>();
    // SAFETY: the structure starts with a header, and that says how long the structure is.
    let result = unsafe {
        start.write(header);
        DisplayConfigGetDeviceInfo(start)
    };
    (result == ERROR_SUCCESS as i32).then_some(info)
}

/// What Windows takes the display for, and the path of its device.
fn target_name(adapter: LUID, id: u32) -> (Option<EdidId>, Option<String>) {
    /// The manufacturer and product number are valid.
    const HAS_IDS: u32 = 1 << 2;
    // SAFETY: the structure belongs to the request.
    let Some(info) = (unsafe { device_info::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, adapter, id) }) else {
        return (None, None);
    };
    // SAFETY: the same bits seen as one number.
    let flags = unsafe { info.flags.Anonymous.value };
    let reported = (flags & HAS_IDS != 0).then_some(EdidId { vendor: info.edidManufactureId, product: info.edidProductCodeId });
    let path = text(&info.monitorDevicePath);
    (reported, (!path.is_empty()).then_some(path))
}

/// The name of a screen, `\\.\DISPLAY1`.
fn source_name(adapter: LUID, id: u32) -> Option<String> {
    // SAFETY: the structure belongs to the request.
    let info = unsafe { device_info::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, adapter, id) }?;
    Some(text(&info.viewGdiDeviceName))
}

/// Whether the user or the display's own data made it one that the desktop
/// keeps off. Versions of Windows without this have none.
fn is_specialized(adapter: LUID, id: u32) -> bool {
    const ENABLED: u32 = 1;
    // SAFETY: the structure belongs to the request.
    let info = unsafe { device_info::<DISPLAYCONFIG_GET_MONITOR_SPECIALIZATION>(DISPLAYCONFIG_DEVICE_INFO_GET_MONITOR_SPECIALIZATION, adapter, id) };
    // SAFETY: the same bits seen as one number.
    info.is_some_and(|info| unsafe { info.Anonymous.value } & ENABLED != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monitors_of_this_pc_are_found() {
        let displays = list().unwrap();
        let on_desktop: Vec<&Display> = displays.iter().filter(|display| matches!(display.reach, Reach::Desktop { .. })).collect();
        if on_desktop.is_empty() {
            eprintln!("skipped: this PC has no monitor in use");
            return;
        }
        for display in on_desktop {
            let Reach::Desktop { monitor, bounds, refresh_hz } = &display.reach else { unreachable!() };
            assert!(monitor.starts_with(r"\\.\DISPLAY"), "{monitor}");
            assert!(bounds.width >= 320 && bounds.height >= 200, "{bounds:?}");
            assert!((1.0..1000.0).contains(refresh_hz), "{refresh_hz}");
        }
    }

    #[test]
    fn two_displays_with_one_source_show_the_same() {
        let path = |source: u32, flags: u32| {
            // SAFETY: plain numbers, for which zero is a value like any other.
            let mut path: DISPLAYCONFIG_PATH_INFO = unsafe { zeroed() };
            (path.sourceInfo.id, path.flags) = (source, flags);
            path
        };
        let on = DISPLAYCONFIG_PATH_ACTIVE;
        // A source also has ways to other displays that aren't in use.
        let extended = [path(0, on), path(0, 0), path(1, on)];
        assert!(extended.iter().all(|path| !is_copy(path, &extended)));
        let duplicated = [path(0, on), path(0, on), path(1, on)];
        assert_eq!(duplicated.map(|path| is_copy(&path, &duplicated)), [true, true, false]);
    }

    #[test]
    fn the_list_stays_while_nothing_changes() {
        // Somebody may really change a monitor between two of them, but not every time.
        assert!((0..5).any(|_| list().unwrap() == list().unwrap()));
    }
}
