//! The monitors of the desktop, and which of them is the headset's panel.
//!
//! A headset that Windows treats like a monitor can be used by anybody's
//! graphics card, but only while the desktop reaches onto it, in its own
//! resolution and the right way up.  Whatever else is found is told to the
//! user, who can change it in Windows' settings.

use openvrx_core::display::{DisplayGeometry, EdidId, PixelRect};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_ROTATION_ROTATE180, DISPLAYCONFIG_ROTATION_ROTATE270, DISPLAYCONFIG_ROTATION_ROTATE90,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS, QUERY_DISPLAY_CONFIG_FLAGS,
};

use super::Refused;

/// A monitor of the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    /// `\\.\DISPLAY3`.
    pub name: String,
    /// Where on the desktop it is.
    pub area: PixelRect,
    /// Who made it.
    pub edid: Option<EdidId>,
    /// Time between two refreshes.
    pub refresh_ns: Option<u64>,
    /// LUID of the graphics card its cable is in.
    pub adapter: u64,
    /// Another monitor shows the same ("Duplicate these displays").
    pub shared: bool,
    /// Windows shows the picture upside down on it.
    pub upside_down: bool,
}

fn text(utf16: &[u16]) -> String {
    let end = utf16.iter().position(|c| *c == 0).unwrap_or(utf16.len());
    String::from_utf16_lossy(&utf16[..end])
}

type Paths = Vec<DISPLAYCONFIG_PATH_INFO>;
type Modes = Vec<DISPLAYCONFIG_MODE_INFO>;

/// The ways from graphics cards to displays, and their modes.
fn query(which: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<(Paths, Modes), Refused> {
    let failed = |code: i32| Refused::for_now(format!("Windows doesn't say which monitors there are (error {code})"));
    // Monitors can come and go between the two calls.
    let mut tries = 0;
    loop {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: the calls fill in the counts, then arrays of that size.
        let (result, mut paths, mut modes) = unsafe {
            let sizes = GetDisplayConfigBufferSizes(which, &mut path_count, &mut mode_count);
            if sizes.is_err() {
                return Err(failed(sizes.0 as i32));
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
            (QueryDisplayConfig(which, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None), paths, modes)
        };
        paths.truncate(path_count as usize);
        modes.truncate(mode_count as usize);
        tries += 1;
        match result {
            r if r.is_ok() => return Ok((paths, modes)),
            r if tries == 5 => return Err(failed(r.0 as i32)),
            _ => {}
        }
    }
}

/// Who made the display at the end of a way.
fn edid(path: &DISPLAYCONFIG_PATH_INFO) -> Option<EdidId> {
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: the header says what the struct is and how large.
    let identified = unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0;
    // SAFETY: the flags are valid in both members of the union.
    let has_edid = identified && unsafe { target.flags.Anonymous.value } & 4 != 0;
    has_edid.then_some(EdidId { vendor: target.edidManufactureId, product: target.edidProductCodeId })
}

/// Every monitor that is part of the desktop.
pub(super) fn monitors() -> Result<Vec<Found>, Refused> {
    let (paths, modes) = query(QDC_ONLY_ACTIVE_PATHS)?;
    let start = |path: &DISPLAYCONFIG_PATH_INFO| (crate::gpu::luid_to_u64(path.sourceInfo.adapterId), path.sourceInfo.id);
    let mut found = Vec::new();
    for path in &paths {
        // SAFETY: without `QDC_VIRTUAL_MODE_AWARE` the index is the valid
        // member of the union; it is checked before it is used, and so is
        // the kind of the mode.
        let source = unsafe {
            let mode = modes.get(path.sourceInfo.Anonymous.modeInfoIdx as usize);
            let Some(mode) = mode.filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE) else { continue };
            mode.Anonymous.sourceMode
        };
        // The size is the picture's before Windows turns it for the display.
        let turned = [DISPLAYCONFIG_ROTATION_ROTATE90, DISPLAYCONFIG_ROTATION_ROTATE270].contains(&path.targetInfo.rotation);
        let (width, height) = if turned { (source.height, source.width) } else { (source.width, source.height) };
        let mut named = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: the header says what the struct is and how large.
        if unsafe { DisplayConfigGetDeviceInfo(&mut named.header) } != 0 {
            continue;
        }
        let rate = path.targetInfo.refreshRate;
        found.push(Found {
            name: text(&named.viewGdiDeviceName),
            area: PixelRect { x: source.position.x, y: source.position.y, width, height },
            edid: edid(path),
            refresh_ns: (1_000_000_000 * u64::from(rate.Denominator)).checked_div(u64::from(rate.Numerator)).filter(|ns| *ns > 0),
            adapter: crate::gpu::luid_to_u64(path.targetInfo.adapterId),
            shared: paths.iter().filter(|other| start(other) == start(path)).count() > 1,
            upside_down: path.targetInfo.rotation == DISPLAYCONFIG_ROTATION_ROTATE180,
        });
    }
    Ok(found)
}

/// The displays that are connected, whether the desktop uses them or not.
fn connected() -> Result<Vec<EdidId>, Refused> {
    let (paths, _) = query(QDC_ALL_PATHS)?;
    // A display is in the list once for every way that could lead to it.
    let mut seen = Vec::new();
    let mut there = Vec::new();
    for path in paths.iter().filter(|path| path.targetInfo.targetAvailable.as_bool()) {
        let end = (crate::gpu::luid_to_u64(path.targetInfo.adapterId), path.targetInfo.id);
        if !seen.contains(&end) {
            seen.push(end);
            there.extend(edid(path));
        }
    }
    Ok(there)
}

/// The monitor that is the headset's panel.
///
/// What the driver says about its position and size counts most.  The
/// identification alone is never enough: people give an adapter or another
/// headset the one of a Vive.
pub(super) fn panel_among<'a>(monitors: &'a [Found], geometry: &DisplayGeometry) -> Option<&'a Found> {
    let same_size = |m: &&Found| {
        let (a, b) = ([m.area.width, m.area.height], [geometry.window.width, geometry.window.height]);
        // A panel that is mounted sideways may be turned by Windows.
        a == b || a == [b[1], b[0]]
    };
    let contradicts = |m: &&Found| geometry.edid.is_some() && m.edid.is_some() && geometry.edid != m.edid;
    let mut there = monitors.iter().filter(|m| m.area == geometry.window && !contradicts(m));
    if let (true, Some(found)) = (geometry.on_desktop, there.next()) {
        return Some(found);
    }
    let mut like_it = monitors.iter().filter(|m| same_size(m) && geometry.edid.is_some() && m.edid == geometry.edid);
    // Two of them: one is somebody else's.
    like_it.next().filter(|_| like_it.next().is_none())
}

/// The monitor that is the headset's panel, if it can be used as it is.
/// `Ok(None)` when Windows has no display like it.
pub(super) fn panel(headset: &str, geometry: &DisplayGeometry) -> Result<Option<Found>, Refused> {
    let monitors = monitors()?;
    if let Some(found) = panel_among(&monitors, geometry) {
        return usable(headset, found, geometry).map(|()| Some(found.clone()));
    }
    match geometry.edid {
        Some(edid) => out_of_use(headset, geometry, edid, &monitors, &connected()?).map_or(Ok(None), Err),
        None => Ok(None),
    }
}

/// Whether a window on the headset's monitor would look right in the headset.
fn usable(headset: &str, found: &Found, geometry: &DisplayGeometry) -> Result<(), Refused> {
    // The window would cover the other monitor as well.
    if found.shared {
        return Err(Refused::for_now(format!(
            "Windows shows the same on the display of the {headset} as on another monitor. Press Windows+P and choose \"Extend\"."
        )));
    }
    if [found.area.width, found.area.height] != [geometry.window.width, geometry.window.height] {
        return Err(Refused::for_now(format!(
            "Windows has turned the picture on the display of the {headset} on its side. In Windows' display settings, select {} \
             and choose the other \"Display orientation\", so that it has {} x {} pixels.",
            found.name, geometry.window.width, geometry.window.height
        )));
    }
    // Turned by half, it has the right size all the same.
    if found.upside_down {
        return Err(Refused::for_now(format!(
            "Windows shows the picture on the display of the {headset} upside down. In Windows' display settings, select {} and choose \
             \"Landscape\" as \"Display orientation\".",
            found.name
        )));
    }
    Ok(())
}

/// What is wrong when a display names itself like the headset's, but no
/// monitor can be its panel.
fn out_of_use(headset: &str, geometry: &DisplayGeometry, edid: EdidId, monitors: &[Found], connected: &[EdidId]) -> Option<Refused> {
    let (width, height) = (geometry.window.width, geometry.window.height);
    let mut like_it = monitors.iter().filter(|m| m.edid == Some(edid));
    let problem = match (like_it.next(), like_it.next()) {
        (Some(_), Some(_)) => format!(
            "Windows shows several monitors that call themselves the display of the {headset}, and nothing tells which one it is. \
             Unplug the others, or choose the monitor in OpenVRX's settings under \"Picture\"."
        ),
        (Some(one), None) if one.shared => format!(
            "Windows shows the same on the display of the {headset} as on another monitor. Press Windows+P and choose \"Extend\"."
        ),
        (Some(one), None) => format!(
            "{} calls itself the display of the {headset}, but Windows runs it with {} x {} pixels instead of {width} x {height}. \
             If it is the headset, choose that resolution for it in Windows' display settings.",
            one.name, one.area.width, one.area.height
        ),
        (None, _) if connected.contains(&edid) => format!(
            "The display of the {headset} is connected, but Windows doesn't use it. Press Windows+P and choose \"Extend\"."
        ),
        (None, _) => return None,
    };
    Some(Refused::for_now(problem))
}

#[cfg(test)]
mod tests {
    use super::super::monitor::tests::panel as geometry;
    use super::*;

    const VIVE: EdidId = EdidId { vendor: 0xD222, product: 0xAA01 };
    const DESK: EdidId = EdidId { vendor: 1, product: 2 };

    fn monitor(name: &str, x: i32, size: [u32; 2], edid: Option<EdidId>) -> Found {
        let area = PixelRect { x, y: 0, width: size[0], height: size[1] };
        Found { name: name.into(), area, edid, refresh_ns: None, adapter: 0, shared: false, upside_down: false }
    }

    #[test]
    fn the_panel_is_where_the_driver_says() {
        let desk = monitor("a", 0, [2560, 1440], Some(DESK));
        let headset = monitor("b", 2560, [2160, 1200], Some(VIVE));
        let monitors = [desk, headset];
        let name = |geometry: &DisplayGeometry| panel_among(&monitors, geometry).map(|m| m.name.as_str());
        assert_eq!(name(&geometry(2560, Some(VIVE), true)), Some("b"));
        assert_eq!(name(&geometry(2560, None, true)), Some("b"));
        // The driver is wrong about the position, but the monitor is the
        // only one like it.
        assert_eq!(name(&geometry(0, Some(VIVE), true)), Some("b"));
        assert_eq!(name(&geometry(0, Some(VIVE), false)), Some("b"));
        // Nothing to go by.
        assert_eq!(name(&geometry(0, None, true)), None);
    }

    #[test]
    fn an_identification_alone_is_not_enough() {
        // Another headset that calls itself a Vive, with another size.
        let other = [monitor("a", 2560, [2880, 1440], Some(VIVE))];
        assert_eq!(panel_among(&other, &geometry(0, Some(VIVE), true)), None);
        // Two that look the same.
        let twins = [monitor("a", 2560, [2160, 1200], Some(VIVE)), monitor("b", 5000, [2160, 1200], Some(VIVE))];
        assert_eq!(panel_among(&twins, &geometry(0, Some(VIVE), true)), None);
        assert_eq!(panel_among(&twins, &geometry(5000, Some(VIVE), true)).map(|m| m.name.as_str()), Some("b"));
        // Something else stands where the panel should be.
        let wrong = [monitor("a", 0, [2160, 1200], Some(DESK))];
        assert_eq!(panel_among(&wrong, &geometry(0, Some(VIVE), true)), None);
    }

    #[test]
    fn a_monitor_that_would_look_wrong_comes_with_the_way_out() {
        let geometry = geometry(2560, Some(VIVE), true);
        let good = monitor("b", 2560, [2160, 1200], Some(VIVE));
        assert_eq!(usable("Vive", &good, &geometry), Ok(()));
        let said = |found: &Found| usable("Vive", found, &geometry).expect_err("it would look wrong");
        let turned = said(&monitor(r"\\.\DISPLAY3", 2560, [1200, 2160], Some(VIVE)));
        assert!(turned.problem.contains("Display orientation") && turned.problem.contains(r"\\.\DISPLAY3"), "{}", turned.problem);
        let flipped = said(&Found { upside_down: true, ..good.clone() });
        assert!(flipped.retry && flipped.problem.contains("upside down"), "{}", flipped.problem);
        let shared = said(&Found { shared: true, ..good });
        assert!(shared.problem.contains("\"Extend\""), "{}", shared.problem);
        // The user can change both while OpenVRX runs.
        assert!(turned.retry && shared.retry);
    }

    #[test]
    fn a_display_windows_does_not_use_is_told_from_one_that_is_not_there() {
        let geometry = geometry(2560, Some(VIVE), true);
        let desk = monitor("a", 0, [2560, 1440], Some(DESK));
        let said = |monitors: &[Found], connected: &[EdidId]| out_of_use("Vive", &geometry, VIVE, monitors, connected).map(|r| r.problem);
        // Not connected, or hidden by a graphics driver.
        assert_eq!(said(std::slice::from_ref(&desk), &[DESK]), None);
        let idle = said(std::slice::from_ref(&desk), &[DESK, VIVE]).expect("a problem");
        assert!(idle.contains("doesn't use it") && idle.contains("\"Extend\""), "{idle}");
        let small = said(&[desk.clone(), monitor("b", 2560, [1920, 1080], Some(VIVE))], &[DESK, VIVE]).expect("a problem");
        assert!(small.contains("1920 x 1080 pixels instead of 2160 x 1200"), "{small}");
        let twin = Found { shared: true, ..monitor("a", 0, [1920, 1080], Some(VIVE)) };
        assert!(said(&[twin], &[VIVE]).expect("a problem").contains("another monitor"));
        let two = [monitor("b", 2560, [2160, 1200], Some(VIVE)), monitor("c", 5000, [2160, 1200], Some(VIVE))];
        assert!(said(&two, &[VIVE, VIVE]).expect("a problem").contains("several"));
    }

    #[test]
    fn this_desktops_monitors_have_names_and_sizes() {
        let found = monitors().expect("Windows knows its monitors");
        if found.is_empty() {
            eprintln!("skipped: there is no monitor");
        }
        let connected = connected().expect("Windows knows what is connected");
        for monitor in &found {
            assert!(monitor.name.starts_with(r"\\.\") && monitor.area.width > 0, "{monitor:?}");
            assert!(monitor.edid.is_none_or(|edid| connected.contains(&edid)), "{monitor:?}");
        }
    }
}
