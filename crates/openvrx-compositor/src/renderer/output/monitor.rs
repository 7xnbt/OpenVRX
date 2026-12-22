//! Full screen on a monitor: for headsets that Windows treats like one.
//!
//! The window has no frame and covers the monitor, which lets Windows hand
//! its images to the display directly, without putting the desktop together
//! first.  Unlike real full-screen mode, this changes nothing about the
//! user's desktop.

use openvrx_core::display::{DisplayGeometry, EdidId, PixelRect};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};

use super::host::{Host, Kind};
use super::surface::Surface;
use super::{Feedback, Moment, Output, Refused, Shown};
use crate::renderer::paint::{Canvas, Painter};

/// A monitor of the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    /// `\\.\DISPLAY3`.
    name: String,
    area: PixelRect,
    edid: Option<EdidId>,
    /// Time between two refreshes.
    refresh_ns: Option<u64>,
    /// LUID of the graphics card its cable is in.
    adapter: u64,
}

fn text(utf16: &[u16]) -> String {
    let end = utf16.iter().position(|c| *c == 0).unwrap_or(utf16.len());
    String::from_utf16_lossy(&utf16[..end])
}

/// Every monitor that is part of the desktop.
fn monitors() -> Result<Vec<Found>, Refused> {
    let failed = |code: i32| Refused::for_now(format!("Windows doesn't say which monitors there are (error {code})"));
    let (mut paths, mut modes);
    // Monitors can come and go between the two calls.
    let mut tries = 0;
    loop {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: the calls fill in the counts, then arrays of that size.
        let result = unsafe {
            let sizes = GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count);
            if sizes.is_err() {
                return Err(failed(sizes.0 as i32));
            }
            paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
            QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None)
        };
        paths.truncate(path_count as usize);
        modes.truncate(mode_count as usize);
        tries += 1;
        match result {
            r if r.is_ok() => break,
            r if tries == 5 => return Err(failed(r.0 as i32)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for path in &paths {
        // SAFETY: without `QDC_VIRTUAL_MODE_AWARE` the index is the valid
        // member of the union; it is checked before it is used, and so is
        // the kind of the mode.
        let area = unsafe {
            let mode = modes.get(path.sourceInfo.Anonymous.modeInfoIdx as usize);
            let Some(mode) = mode.filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE) else { continue };
            let source = mode.Anonymous.sourceMode;
            PixelRect { x: source.position.x, y: source.position.y, width: source.width, height: source.height }
        };
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: the headers say what the structs are and how large.
        let (named, identified) = unsafe { (DisplayConfigGetDeviceInfo(&mut source.header), DisplayConfigGetDeviceInfo(&mut target.header)) };
        if named != 0 {
            continue;
        }
        // SAFETY: the flags are valid in both members of the union.
        let has_edid = identified == 0 && unsafe { target.flags.Anonymous.value } & 4 != 0;
        let edid = has_edid.then_some(EdidId { vendor: target.edidManufactureId, product: target.edidProductCodeId });
        let rate = path.targetInfo.refreshRate;
        let refresh_ns = (1_000_000_000 * u64::from(rate.Denominator)).checked_div(u64::from(rate.Numerator)).filter(|ns| *ns > 0);
        let adapter = crate::gpu::luid_to_u64(path.targetInfo.adapterId);
        found.push(Found { name: text(&source.viewGdiDeviceName), area, edid, refresh_ns, adapter });
    }
    Ok(found)
}

/// The monitor that is the headset's panel.
///
/// What the driver says about its position and size counts most.  The
/// identification alone is never enough: people give an adapter or another
/// headset the one of a Vive.
fn panel_among<'a>(monitors: &'a [Found], geometry: &DisplayGeometry) -> Option<&'a Found> {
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

/// The monitor, covered by a window.
pub struct Monitor {
    name: String,
    refresh_ns: Option<u64>,
    // Goes before the window does.
    surface: Surface,
    host: Host,
}

impl Monitor {
    /// Use the monitor the user has chosen.
    pub fn open_named(name: &str) -> Result<Self, Refused> {
        let monitors = monitors()?;
        let found = monitors.iter().find(|m| m.name.eq_ignore_ascii_case(name));
        Self::open(found.ok_or_else(|| Refused::for_now(format!("There is no monitor {name}. Choose another output in the settings.")))?)
    }

    /// Use the monitor that is the headset's panel.  `Ok(None)` when no
    /// monitor of the desktop is.
    pub fn open_for(geometry: &DisplayGeometry) -> Result<Option<Self>, Refused> {
        let monitors = monitors()?;
        panel_among(&monitors, geometry).map(Self::open).transpose()
    }

    /// The graphics card of the monitor that is the headset's panel, if one
    /// is.  Only looks.
    pub fn adapter_of(geometry: &DisplayGeometry) -> Result<Option<u64>, Refused> {
        Ok(panel_among(&monitors()?, geometry).map(|found| found.adapter))
    }

    fn open(found: &Found) -> Result<Self, Refused> {
        // No test covers more than a corner of somebody's desktop.
        #[cfg(test)]
        let found = &tests::corner(found);
        let host = Host::open(Kind::Cover(found.area)).map_err(|e| Refused::for_good(format!("no window can be opened: {e}")))?;
        Ok(Self { name: found.name.clone(), refresh_ns: found.refresh_ns, surface: Surface::new(true), host })
    }
}

impl Output for Monitor {
    fn name(&self) -> String {
        format!("Monitor {}", self.name)
    }

    /// Windows knows better than the headset's driver: it may have been told
    /// to run the panel at another rate than the driver expects.
    fn refresh_ns(&self) -> Option<u64> {
        self.refresh_ns
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, _: &Moment) -> Result<(), Refused> {
        if self.host.is_closed() {
            return Err(Refused::for_now(format!("the window on {} was closed", self.name)));
        }
        Ok(self.surface.draw(&self.host, painter, canvas)?)
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        self.surface.present(moment.vsync)
    }

    fn feedback(&mut self, period_ns: u64) -> Option<Feedback> {
        self.surface.feedback(period_ns)
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::{AtomicI32, Ordering};

    use super::*;
    use crate::gpu::AdapterChoice;
    use crate::renderer::paint::tests::bench::{display, Bench};
    use crate::renderer::schedule::Schedule;
    use crate::renderer::wait::Sleeper;
    use openvrx_core::display::{DistortionGrid, EyeGeometry, Fov};
    use openvrx_core::time::shared_now_ns;
    use openvrx_ipc::shared::Placement;
    use windows::core::HSTRING;
    use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    const VIVE: EdidId = EdidId { vendor: 0xD222, product: 0xAA01 };

    fn monitor(name: &str, x: i32, size: [u32; 2], edid: Option<EdidId>) -> Found {
        Found { name: name.into(), area: PixelRect { x, y: 0, width: size[0], height: size[1] }, edid, refresh_ns: None, adapter: 0 }
    }

    /// Name of a monitor of this PC, and the time between two refreshes.
    pub fn first_monitor() -> Option<(String, u64)> {
        let found = monitors().expect("Windows knows its monitors");
        found.iter().find_map(|m| Some((m.name.clone(), m.refresh_ns?)))
    }

    /// A small part of the monitor, at its upper edge and never the same, so
    /// that tests don't cover each other's windows.
    pub(super) fn corner(found: &Found) -> Found {
        static TAKEN: AtomicI32 = AtomicI32::new(0);
        const SIDE: i32 = 64;
        let x = found.area.x + found.area.width as i32 - SIDE * (1 + TAKEN.fetch_add(1, Ordering::Relaxed));
        Found { area: PixelRect { x, y: found.area.y, width: SIDE as u32, height: SIDE as u32 }, ..found.clone() }
    }

    /// A headset's display.
    pub fn panel(x: i32, edid: Option<EdidId>, on_desktop: bool) -> DisplayGeometry {
        let eye = EyeGeometry {
            viewport: PixelRect { x: 0, y: 0, width: 1080, height: 1200 },
            fov: Fov::symmetric(50.0),
            eye_to_head: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
            distortion: DistortionGrid::identity(),
            hidden_area: Vec::new(),
        };
        DisplayGeometry {
            window: PixelRect { x, y: 0, width: 2160, height: 1200 },
            on_desktop,
            real: true,
            recommended_size: [1512, 1680],
            eyes: [eye.clone(), eye],
            refresh_hz: 90.0,
            vsync_to_photons_secs: 0.011,
            edid,
            dsc: None,
        }
    }

    #[test]
    fn the_panel_is_where_the_driver_says() {
        let desk = monitor("a", 0, [2560, 1440], Some(EdidId { vendor: 1, product: 2 }));
        let headset = monitor("b", 2560, [2160, 1200], Some(VIVE));
        let monitors = [desk, headset];
        let name = |geometry: &DisplayGeometry| panel_among(&monitors, geometry).map(|m| m.name.as_str());
        assert_eq!(name(&panel(2560, Some(VIVE), true)), Some("b"));
        assert_eq!(name(&panel(2560, None, true)), Some("b"));
        // The driver is wrong about the position, but the monitor is the
        // only one like it.
        assert_eq!(name(&panel(0, Some(VIVE), true)), Some("b"));
        assert_eq!(name(&panel(0, Some(VIVE), false)), Some("b"));
        // Nothing to go by.
        assert_eq!(name(&panel(0, None, true)), None);
    }

    #[test]
    fn an_identification_alone_is_not_enough() {
        // Another headset that calls itself a Vive, with another size.
        let other = [monitor("a", 2560, [2880, 1440], Some(VIVE))];
        assert_eq!(panel_among(&other, &panel(0, Some(VIVE), true)), None);
        // Two that look the same.
        let twins = [monitor("a", 2560, [2160, 1200], Some(VIVE)), monitor("b", 5000, [2160, 1200], Some(VIVE))];
        assert_eq!(panel_among(&twins, &panel(0, Some(VIVE), true)), None);
        assert_eq!(panel_among(&twins, &panel(5000, Some(VIVE), true)).map(|m| m.name.as_str()), Some("b"));
        // Something else stands where the panel should be.
        let wrong = [monitor("a", 0, [2160, 1200], Some(EdidId { vendor: 1, product: 2 }))];
        assert_eq!(panel_among(&wrong, &panel(0, Some(VIVE), true)), None);
    }

    /// Covers a small corner of the desktop for about a second.
    #[test]
    fn pictures_follow_the_refreshes_of_a_monitor() {
        let found = monitors().expect("Windows knows its monitors");
        let Some(monitor) = found.first() else { return eprintln!("skipped: there is no monitor") };
        let bench = match Bench::on(AdapterChoice::First, display()) {
            Ok(bench) => bench,
            Err(e) => return eprintln!("skipped: there is no graphics card to try it on ({e})"),
        };
        let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: the call fills in the struct.
        let known = unsafe { EnumDisplaySettingsW(&HSTRING::from(&monitor.name), ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
        let mut output = Monitor::open(monitor).expect("a window opens");
        let Some(refresh_ns) = output.refresh_ns() else { return eprintln!("skipped: the monitor has no refresh rate") };
        let hz = 1e9 / refresh_ns as f64;
        // Zero and one stand for a rate of the hardware's own.
        if known && mode.dmDisplayFrequency > 1 {
            assert!((hz - f64::from(mode.dmDisplayFrequency)).abs() < 1.0, "{hz} Hz or {}", mode.dmDisplayFrequency);
        }
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
        let sleeper = Sleeper::new();
        let mut schedule = Schedule::new(shared_now_ns());
        schedule.set_refresh(refresh_ns);
        let (mut planned, mut errors, mut late, mut shown, mut behind) = (Vec::new(), Vec::new(), 0, 0, 0);
        for _ in 0..hz as u32 {
            let turn = schedule.next(shared_now_ns());
            sleeper.until(turn.start_ns);
            planned.push(turn.vsync.time_ns);
            let moment = Moment { vsync: turn.vsync, lights_up_ns: turn.vsync.time_ns, head: Placement::default() };
            output.draw(&bench.painter, &bench.canvas, &moment).expect("drawing works");
            shown += u32::from(output.present(&moment).expect("the window takes pictures") == Shown::Yes);
            if let Some(Feedback { vsync_ns: Some(at_ns), late: was_late, behind: by }) = output.feedback(schedule.period_ns()) {
                // How well that refresh was known before it was reported.
                errors.extend(planned.iter().map(|p| p.abs_diff(at_ns)).min());
                schedule.observe(at_ns);
                late += u32::from(was_late);
                behind = by;
            }
            // SAFETY: plain call.
            assert_ne!(unsafe { GetForegroundWindow() }, output.host.window(), "it never becomes the active window");
        }
        let count = errors.len();
        let mut last = errors.split_off(count / 2);
        last.sort_unstable();
        let usual = last.get(last.len() / 2).copied().unwrap_or(u64::MAX);
        eprintln!(
            "{shown} of {} pictures shown, {count} refreshes reported, {:.2} Hz, usually known to {} us, {behind} refreshes behind, {late} later",
            planned.len(),
            1e9 / schedule.period_ns() as f64,
            usual / 1000,
        );
        assert!(count * 2 > planned.len(), "the monitor hardly says anything");
        assert!(shown as usize * 2 > planned.len(), "it hardly takes a picture");
        assert!(usual < schedule.period_ns() / 10, "the refreshes are when they were expected");
        // Windows needs one or two to put the desktop together.
        assert!(behind <= 3, "pictures are said to appear {behind} refreshes too late");
    }

    #[test]
    fn this_desktops_monitors_have_names_and_sizes() {
        let found = monitors().expect("Windows knows its monitors");
        if found.is_empty() {
            eprintln!("skipped: there is no monitor");
        }
        for monitor in &found {
            assert!(monitor.name.starts_with(r"\\.\") && monitor.area.width > 0, "{monitor:?}");
        }
    }
}
