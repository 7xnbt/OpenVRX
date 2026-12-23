//! Full screen on a monitor: for headsets that Windows treats like one.
//!
//! The window has no frame and covers the monitor, which lets Windows hand
//! its images to the display directly, without putting the desktop together
//! first.  Unlike real full-screen mode, this changes nothing about the
//! user's desktop.

use openvrx_core::display::DisplayGeometry;

use super::desktop::{self, Found};
use super::host::{Host, Kind};
use super::surface::{self, Surface};
use super::{Feedback, Moment, Output, Refused, Shown};
use crate::gpu::Rank;
use crate::renderer::paint::{Canvas, Painter};

/// A refresh rate that is so far from the panel's isn't the panel's.
const WRONG_HZ: f64 = 5.0;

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
        let monitors = desktop::monitors()?;
        let found = monitors.iter().find(|m| m.name.eq_ignore_ascii_case(name));
        Self::open(found.ok_or_else(|| Refused::for_now(format!("There is no monitor {name}. Choose another output in the settings.")))?)
    }

    /// Use the monitor that is the headset's panel.  `Ok(None)` when no
    /// monitor of the desktop is; an error when one is, but the way Windows
    /// uses it is of no use.
    pub fn open_for(headset: &str, geometry: &DisplayGeometry) -> Result<Option<Self>, Refused> {
        let Some(found) = desktop::panel(headset, geometry)? else { return Ok(None) };
        let hz = found.refresh_ns.map(|ns| 1e9 / ns as f64);
        if let Some(hz) = hz.filter(|hz| (hz - f64::from(geometry.mode_hz())).abs() > WRONG_HZ) {
            let wanted = geometry.mode_hz();
            tracing::warn!(
                "Windows runs {} at {hz:.0} Hz, not at the {wanted:.0} Hz of the {headset}; its display settings can change that",
                found.name
            );
        }
        Self::open(&found).map(Some)
    }

    /// The graphics card of the monitor that is the headset's panel, if one
    /// is.  Only looks.
    pub fn adapter_of(geometry: &DisplayGeometry) -> Result<Option<u64>, Refused> {
        Ok(desktop::panel_among(&desktop::monitors()?, geometry).map(|found| found.adapter))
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

    fn deepest(&self) -> u32 {
        surface::DEEPEST
    }

    fn rank(&self) -> Rank {
        Rank::Realtime
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, _: &Moment) -> Result<(), Refused> {
        if self.host.is_closed() {
            return Err(Refused::for_now(format!("the window on {} was closed", self.name)));
        }
        Ok(self.surface.draw(&self.host, painter, canvas)?)
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        self.surface.present(moment.vsync, moment.under_way)
    }

    fn feedback(&mut self, period_ns: u64) -> Option<Feedback> {
        self.surface.feedback(period_ns)
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::{AtomicI32, Ordering};

    use super::super::desktop::monitors;
    use super::*;
    use crate::gpu::AdapterChoice;
    use crate::renderer::paint::tests::bench::{display, Bench};
    use crate::renderer::schedule::Schedule;
    use crate::renderer::wait::Sleeper;
    use openvrx_core::display::{DistortionGrid, EdidId, EyeGeometry, Fov, PixelRect};
    use openvrx_core::time::shared_now_ns;
    use openvrx_ipc::shared::Placement;
    use windows::core::HSTRING;
    use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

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
            straight_cameras: false,
            wanted_hz: None,
        }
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
            let moment = Moment { vsync: turn.vsync, lights_up_ns: turn.vsync.time_ns, head: Placement::default(), under_way: schedule.pictures_under_way() };
            output.draw(&bench.painter, &bench.canvas, &moment).expect("drawing works");
            shown += u32::from(output.present(&moment).expect("the window takes pictures") == Shown::Yes);
            if let Some(Feedback { vsync_ns: Some(at_ns), late: was_late, behind: by, .. }) = output.feedback(schedule.period_ns()) {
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
}
