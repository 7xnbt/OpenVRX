//! The monitors and the space on them, from the X server.  Desktops that use
//! Wayland have one too (XWayland), and OpenVRX prefers it: under Wayland
//! itself a program can't place its windows, so menus and notifications would
//! turn up anywhere.

use std::ffi::CStr;
use std::sync::{Mutex, PoisonError};

use egui::{Pos2, Rect};
use x11rb::connection::Connection as _;
use x11rb::protocol::randr::{ConnectionExt as _, ModeFlag, ModeInfo};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

use crate::platform::Monitor;

type Failure = Box<dyn std::error::Error>;

struct Display {
    connection: RustConnection,
    root: Window,
}

impl Display {
    fn open() -> Result<Display, Failure> {
        let (connection, screen) = x11rb::connect(None)?;
        let root = connection.setup().roots.get(screen).ok_or("the X server has no such screen")?.root;
        // Says that this program knows monitors, which came with 1.5.
        connection.randr_query_version(1, 5)?.reply()?;
        Ok(Display { connection, root })
    }

    /// Each monitor and its place on the desktop, in pixels.
    fn monitors(&self) -> Result<Vec<(Monitor, Rect)>, Failure> {
        let answer = self.connection.randr_get_monitors(self.root, true)?.reply()?;
        let first = answer.monitors.iter().position(|m| m.primary).unwrap_or(0);
        let mut found = Vec::new();
        for (i, monitor) in answer.monitors.iter().enumerate() {
            let name = self.connection.get_atom_name(monitor.name)?.reply()?.name;
            let size = [u32::from(monitor.width), u32::from(monitor.height)];
            let place = Rect::from_min_size(Pos2::new(monitor.x.into(), monitor.y.into()), egui::vec2(size[0] as f32, size[1] as f32));
            // Some desktops call none the main one; the first does then.
            found.push((Monitor { name: String::from_utf8_lossy(&name).into_owned(), size, main: i == first }, place));
        }
        Ok(found)
    }

    /// A list of numbers that the window manager keeps at the root window.
    fn numbers(&self, name: &str) -> Result<Vec<u32>, Failure> {
        let atom = self.connection.intern_atom(true, name.as_bytes())?.reply()?.atom;
        // Without a window manager nobody has used the name.
        if atom == x11rb::NONE {
            return Ok(Vec::new());
        }
        let property = self.connection.get_property(false, self.root, atom, AtomEnum::CARDINAL, 0, 1024)?.reply()?;
        Ok(property.value32().map(Iterator::collect).unwrap_or_default())
    }

    /// The desktop without panels, over all monitors.
    fn work_area(&self) -> Result<Option<Rect>, Failure> {
        // Four numbers for each virtual desktop.
        let areas = self.numbers("_NET_WORKAREA")?;
        let desktop = self.numbers("_NET_CURRENT_DESKTOP")?.first().map_or(0, |desktop| *desktop as usize);
        let area = areas.chunks_exact(4).nth(desktop).or_else(|| areas.chunks_exact(4).next());
        Ok(area.map(|a| Rect::from_min_size(Pos2::new(a[0] as f32, a[1] as f32), egui::vec2(a[2] as f32, a[3] as f32))))
    }

    /// The middle of this process's window with a title.
    fn own_window(&self, title: &str) -> Result<Option<Pos2>, Failure> {
        let (x, own) = (&self.connection, std::process::id());
        let [name, pid] = ["_NET_WM_NAME", "_NET_WM_PID"].map(|name| x.intern_atom(true, name.as_bytes()));
        let (name, pid) = (name?.reply()?.atom, pid?.reply()?.atom);
        for window in self.numbers("_NET_CLIENT_LIST")? {
            // It may have been closed since the list was made: an error is
            // about this window, not about the server.
            let whose = x.get_property(false, window, pid, AtomEnum::CARDINAL, 0, 1)?.reply().ok();
            if whose.and_then(|answer| answer.value32()?.next()) != Some(own) {
                continue;
            }
            let called = x.get_property(false, window, name, AtomEnum::ANY, 0, 256)?.reply().ok();
            if called.is_none_or(|answer| answer.value != title.as_bytes()) {
                continue;
            }
            let Ok(size) = x.get_geometry(window)?.reply() else { continue };
            let Ok(corner) = x.translate_coordinates(window, self.root, 0, 0)?.reply() else { continue };
            let half = egui::vec2(size.width.into(), size.height.into()) / 2.0;
            return Ok(Some(Pos2::new(corner.dst_x.into(), corner.dst_y.into()) + half));
        }
        Ok(None)
    }

    /// The refresh rate of each monitor that is on, with its place.
    fn rates(&self) -> Result<Vec<(Rect, f32)>, Failure> {
        let x = &self.connection;
        let there = x.randr_get_screen_resources_current(self.root)?.reply()?;
        let mut found = Vec::new();
        for crtc in there.crtcs {
            let on = x.randr_get_crtc_info(crtc, there.config_timestamp)?.reply()?;
            if let Some(rate) = there.modes.iter().find(|mode| mode.id == on.mode).and_then(rate) {
                let size = egui::vec2(on.width.into(), on.height.into());
                found.push((Rect::from_min_size(Pos2::new(on.x.into(), on.y.into()), size), rate));
            }
        }
        Ok(found)
    }
}

/// Pictures a second in this mode, if it says so.
fn rate(mode: &ModeInfo) -> Option<f32> {
    let mut lines = f64::from(mode.vtotal);
    if mode.mode_flags.contains(ModeFlag::INTERLACE) {
        lines /= 2.0;
    }
    if mode.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
        lines *= 2.0;
    }
    let pixels = f64::from(mode.htotal) * lines;
    (pixels > 0.0 && mode.dot_clock > 0).then(|| (f64::from(mode.dot_clock) / pixels) as f32)
}

/// Ask the X server, over one connection that is kept.
fn ask<T>(question: impl FnOnce(&Display) -> Result<T, Failure>) -> Option<T> {
    static DISPLAY: Mutex<Option<Display>> = Mutex::new(None);
    let mut display = DISPLAY.lock().unwrap_or_else(PoisonError::into_inner);
    if display.is_none() {
        std::env::var_os("DISPLAY").filter(|name| !name.is_empty())?;
        *display = Display::open().inspect_err(|error| tracing::debug!(%error, "the X server can't be asked about monitors")).ok();
    }
    let answer = question(display.as_ref()?);
    answer
        .inspect_err(|error| {
            tracing::warn!(%error, "the X server doesn't tell about its monitors");
            // Tried again next time.
            *display = None;
        })
        .ok()
}

/// The monitors of the desktop.  Empty without an X server.
pub fn monitors() -> Vec<Monitor> {
    ask(Display::monitors).unwrap_or_default().into_iter().map(|(monitor, _)| monitor).collect()
}

/// The area windows should stay in on the monitor nearest to `point`: the
/// whole monitor except the desktop's panels.  In pixels, on the desktop that
/// all monitors share.
pub fn work_area(point: Pos2) -> Option<Rect> {
    let (monitors, desktop) = ask(|display| Ok((display.monitors()?, display.work_area()?)))?;
    let places: Vec<Rect> = monitors.into_iter().map(|(_, place)| place).collect();
    space_at(point, &places, desktop)
}

/// How many pictures a second the monitor shows that this process's window with
/// a title is on.  `None` without an X server, or before the window is there.
pub fn refresh_rate(title: &str) -> Option<f32> {
    let (window, rates) = ask(|display| Ok((display.own_window(title)?, display.rates()?)))?;
    let window = window?;
    let distance = |(place, _): &&(Rect, f32)| place.distance_sq_to_pos(window);
    rates.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).map(|(_, rate)| *rate)
}

fn space_at(point: Pos2, monitors: &[Rect], desktop: Option<Rect>) -> Option<Rect> {
    let distance = |place: &&Rect| place.distance_sq_to_pos(point);
    let monitor = monitors.iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    // Some window managers only count the main monitor; the others are free
    // then.
    let free = desktop.map(|desktop| desktop.intersect(*monitor)).filter(|free| free.is_positive());
    Some(free.unwrap_or(*monitor))
}

/// Whether windows can be opened through X11: there is a server, and the
/// libraries winit loads for it are installed.
pub fn is_usable() -> bool {
    const LIBRARIES: [&CStr; 5] = [c"libX11.so.6", c"libXcursor.so.1", c"libXi.so.6", c"libX11-xcb.so.1", c"libxkbcommon-x11.so.0"];
    if ask(|_| Ok(())).is_none() {
        return false;
    }
    let missing = LIBRARIES.into_iter().find(|library| {
        // SAFETY: a valid name of a system library, which stays loaded: winit
        // is about to use it.
        unsafe { libc::dlopen(library.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) }.is_null()
    });
    if let Some(library) = missing {
        tracing::warn!(?library, "a library for X11 isn't installed");
    }
    missing.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_stay_on_their_monitor_and_off_the_panels() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(Pos2::new(x, y), egui::vec2(w, h));
        let monitors = [rect(0.0, 0.0, 1920.0, 1080.0), rect(1920.0, 0.0, 1280.0, 720.0)];
        let panel_at_the_top = Some(rect(0.0, 30.0, 3200.0, 1050.0));
        let at = |x, y, desktop| space_at(Pos2::new(x, y), &monitors, desktop).unwrap();
        assert_eq!(at(100.0, 100.0, panel_at_the_top), rect(0.0, 30.0, 1920.0, 1050.0));
        assert_eq!(at(9000.0, 100.0, panel_at_the_top), rect(1920.0, 30.0, 1280.0, 690.0), "the nearest one");
        assert_eq!(at(2000.0, 100.0, Some(monitors[0])), monitors[1], "only the main one was counted");
        assert_eq!(at(100.0, 100.0, None), monitors[0]);
        assert_eq!(space_at(Pos2::ZERO, &[], None), None);
    }

    #[test]
    fn the_rate_follows_from_the_mode() {
        let mode = ModeInfo { dot_clock: 148_500_000, htotal: 2200, vtotal: 1125, ..Default::default() };
        assert_eq!(rate(&mode), Some(60.0));
        assert_eq!(rate(&ModeInfo { mode_flags: ModeFlag::INTERLACE, dot_clock: 74_250_000, ..mode }), Some(60.0));
        assert_eq!(rate(&ModeInfo::default()), None);
    }

    #[test]
    fn the_rate_of_a_windows_monitor_is_found() {
        use x11rb::protocol::xproto::{PropMode, WindowClass};
        use x11rb::wrapper::ConnectionExt as _;

        if monitors().is_empty() {
            return eprintln!("skipped: no X server here");
        }
        assert_eq!(refresh_rate("OpenVRX test: nobody's window"), None);
        let title = format!("OpenVRX test of rates {}", std::process::id());
        let (x, screen) = x11rb::connect(None).unwrap();
        let (root, window) = (x.setup().roots[screen].root, x.generate_id().unwrap());
        x.create_window(x11rb::COPY_DEPTH_FROM_PARENT, window, root, 10, 10, 64, 64, 0, WindowClass::INPUT_OUTPUT, 0, &Default::default()).unwrap();
        let atom = |name: &str| x.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        x.change_property8(PropMode::REPLACE, window, atom("_NET_WM_NAME"), atom("UTF8_STRING"), title.as_bytes()).unwrap();
        x.change_property32(PropMode::REPLACE, window, atom("_NET_WM_PID"), AtomEnum::CARDINAL, &[std::process::id()]).unwrap();
        x.map_window(window).unwrap().check().unwrap();
        // The window manager puts it into its list a moment later.
        let found = (0..100).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            refresh_rate(&title)
        });
        if found.is_none() && ask(|display| display.numbers("_NET_CLIENT_LIST")).is_none_or(|list| list.is_empty()) {
            return eprintln!("skipped: no window manager here");
        }
        assert!(found.is_some_and(|rate| (20.0..1000.0).contains(&rate)), "{found:?}");
    }

    #[test]
    fn one_monitor_is_the_main_one() {
        let monitors = monitors();
        if monitors.is_empty() {
            return eprintln!("skipped: no X server here");
        }
        assert_eq!(monitors.iter().filter(|m| m.main).count(), 1, "{monitors:?}");
        assert!(monitors.iter().all(|m| !m.name.is_empty() && m.size[0] > 0), "{monitors:?}");
        assert!(work_area(Pos2::ZERO).unwrap().is_positive());
    }
}
