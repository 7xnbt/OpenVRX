//! Operating-system integration: single instance, launch at login, window
//! chrome and opening files.  Windows gets the full treatment; elsewhere the
//! functions degrade to no-ops that say so.

use std::path::Path;

/// Opens a folder or file with the system shell.
pub fn open_path(path: &Path) -> Result<(), String> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(path).spawn().map(|_| ()).map_err(|e| format!("could not open {}: {e}", path.display()))
}

/// Shows a file selected in its folder.
pub fn reveal_path(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer reads its own command line and wants the quotes around the
        // path only.  A path can't have quotes in it.
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("could not reveal {}: {e}", path.display()))
    }
    #[cfg(not(windows))]
    open_path(path.parent().unwrap_or(path))
}

/// A monitor the desktop is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Device name, `\\.\DISPLAY2`.
    pub name: String,
    /// In pixels.
    pub size: [u32; 2],
    /// The desktop's main one.
    pub main: bool,
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::path::Path;

    use openvrx_brand::color::Mode;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        CreateRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTONEAREST,
    };
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, GetCurrentThreadId, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GetWindowLongW, InternalGetWindowText, SetWindowLongW, ShowWindow, GWL_EXSTYLE, SW_SHOW, SW_SHOWNOACTIVATE,
        WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    use crate::prefs::TimeOfDay;

    const MUTEX_NAME: &str = "Local\\OpenVRX.ControlCenter.Instance";
    const EVENT_NAME: &str = "Local\\OpenVRX.ControlCenter.Activate";
    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_VALUE: &str = "OpenVRX";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Ownership of the single-instance mutex and the activation event.
    pub struct SingleInstance {
        mutex: isize,
        event: isize,
    }

    // The handles are plain kernel object handles, usable from any thread.
    unsafe impl Send for SingleInstance {}

    impl SingleInstance {
        /// `Some` for the first instance; `None` when another instance runs
        /// (it has been asked to come to the front).
        pub fn acquire() -> Option<SingleInstance> {
            let name = wide(MUTEX_NAME);
            // SAFETY: valid, NUL-terminated name; null security attributes.
            let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if mutex.is_null() {
                tracing::warn!("single-instance mutex unavailable; continuing without it");
                return Some(SingleInstance { mutex: 0, event: 0 });
            }
            if already {
                let event_name = wide(EVENT_NAME);
                // SAFETY: valid name; the handle is closed right after use.
                unsafe {
                    let event = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
                    if !event.is_null() {
                        SetEvent(event);
                        CloseHandle(event);
                    }
                    CloseHandle(mutex);
                }
                return None;
            }
            let event_name = wide(EVENT_NAME);
            // SAFETY: auto-reset, initially unsignaled named event.
            let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr()) };
            Some(SingleInstance { mutex: mutex as isize, event: event as isize })
        }

        /// Run `on_activate` whenever a second instance asks us to show up.
        pub fn listen(&self, on_activate: impl Fn() + Send + 'static) {
            if self.event == 0 {
                return;
            }
            let event = self.event;
            let spawned = std::thread::Builder::new().name("openvrx-activate".into()).spawn(move || loop {
                // SAFETY: the event handle lives as long as the process
                // (the instance guard is held by `main`).
                let r = unsafe { WaitForSingleObject(event as HANDLE, INFINITE) };
                if r != 0 {
                    break;
                }
                on_activate();
            });
            if let Err(e) = spawned {
                tracing::error!(error = %e, "a second start won't bring this window to the front");
            }
        }
    }

    impl Drop for SingleInstance {
        fn drop(&mut self) {
            // SAFETY: handles were created by us and are closed once.
            unsafe {
                if self.event != 0 {
                    CloseHandle(self.event as HANDLE);
                }
                if self.mutex != 0 {
                    CloseHandle(self.mutex as HANDLE);
                }
            }
        }
    }

    /// The area windows should stay in on the monitor nearest to `point`: the
    /// whole monitor except the taskbar.  In pixels, on the desktop that all
    /// monitors share.
    pub fn work_area(point: egui::Pos2) -> Option<egui::Rect> {
        // SAFETY: MONITORINFO is plain integers; `info` has its size set and
        // outlives the call.
        let (ok, info) = unsafe {
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            let monitor = MonitorFromPoint(POINT { x: point.x as i32, y: point.y as i32 }, MONITOR_DEFAULTTONEAREST);
            (GetMonitorInfoW(monitor, &mut info), info)
        };
        let r = info.rcWork;
        (ok != 0).then(|| egui::Rect::from_min_max(egui::pos2(r.left as f32, r.top as f32), egui::pos2(r.right as f32, r.bottom as f32)))
    }

    /// The monitors of the desktop.
    pub fn monitors() -> Vec<super::Monitor> {
        unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
            // SAFETY: `data` points to the list below, which outlives the
            // enumeration; `info` is plain data with its size set.
            unsafe {
                let found = &mut *(data as *mut Vec<super::Monitor>);
                let mut info: MONITORINFOEXW = std::mem::zeroed();
                info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(monitor, (&raw mut info).cast()) != 0 {
                    let length = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
                    let area = info.monitorInfo.rcMonitor;
                    found.push(super::Monitor {
                        name: String::from_utf16_lossy(&info.szDevice[..length]),
                        size: [area.right.abs_diff(area.left), area.bottom.abs_diff(area.top)],
                        // MONITORINFOF_PRIMARY
                        main: info.monitorInfo.dwFlags & 1 != 0,
                    });
                }
            }
            1
        }
        let mut found: Vec<super::Monitor> = Vec::new();
        // SAFETY: `visit` matches the type that is asked for, and `found`
        // outlives the call.
        if unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(visit), &raw mut found as LPARAM) } == 0 {
            tracing::warn!("Windows didn't list the monitors");
        }
        found
    }

    /// This thread's top-level window titled `title`.
    pub(super) fn own_window(title: &str) -> Option<HWND> {
        struct Search {
            title: Vec<u16>,
            found: HWND,
        }
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
            // SAFETY: `data` points to the `Search` below, which outlives the
            // enumeration; the buffer's length is passed along.
            unsafe {
                let search = &mut *(data as *mut Search);
                let mut text = [0u16; 128];
                let len = InternalGetWindowText(hwnd, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
                if text[..len] != search.title[..] {
                    return 1;
                }
                search.found = hwnd;
                0
            }
        }
        let mut search = Search { title: title.encode_utf16().collect(), found: std::ptr::null_mut() };
        // SAFETY: the callback only runs during this call.
        unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(visit), &mut search as *mut Search as LPARAM) };
        (!search.found.is_null()).then_some(search.found)
    }

    /// Set up and show this thread's pop-up titled `title`, which was built
    /// with [`super::popup_builder`] and is still hidden.  Call it once per
    /// window, in its first frame.  `activate` gives it the keyboard.
    ///
    /// winit would show it too, but not as a pop-up:
    ///
    /// * A pop-up is a tool window.  Those stay out of Alt+Tab and the
    ///   taskbar, and desktop customization tools leave them alone; other
    ///   windows may get an opening animation, played over a black snapshot.
    ///   winit has no option for it and resets the style when it shows a
    ///   window.
    /// * The desktop shows through where nothing is painted.  winit sees to
    ///   that for transparent windows, but eframe creates every window after
    ///   the first through glutin, which turns transparency off: it goes by
    ///   the driver's `WGL_TRANSPARENT_ARB` flag, an old color-key feature
    ///   that says nothing about how the desktop blends windows.  The pop-up
    ///   would sit in a black box.
    /// * It comes and goes at once, without Windows' own window animations.
    pub fn show_popup(title: &str, activate: bool) {
        let Some(hwnd) = own_window(title) else {
            tracing::error!(title, "pop-up window not found, so it stays hidden");
            return;
        };
        let warn_failed = |hr: i32, what: &str| {
            if hr < 0 {
                tracing::warn!(title, error = format!("0x{hr:08X}"), "couldn't {what}");
            }
        };
        // SAFETY: a live window of this thread; the region and the attribute
        // outlive the calls that read them.
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(hwnd, GWL_EXSTYLE, ((style & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW) as i32);

            // An empty blur region blurs nothing and makes the desktop honor
            // the window's alpha channel.
            let region = CreateRectRgn(0, 0, -1, -1);
            let blur = DWM_BLURBEHIND { dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION, fEnable: 1, hRgnBlur: region, fTransitionOnMaximized: 0 };
            warn_failed(DwmEnableBlurBehindWindow(hwnd, &blur), "make the pop-up see-through");
            DeleteObject(region);

            let off: BOOL = 1;
            let size = std::mem::size_of::<BOOL>() as u32;
            warn_failed(
                DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32, &off as *const BOOL as *const c_void, size),
                "turn off the pop-up's window animations",
            );

            ShowWindow(hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
        }
    }

    /// Whether OpenVRX is registered to start at login.
    pub fn autostart_enabled() -> bool {
        let key = wide(RUN_KEY);
        let value = wide(RUN_VALUE);
        let mut size = 0u32;
        // SAFETY: querying the size only (null data pointer).
        let r = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size)
        };
        r == ERROR_SUCCESS
    }

    /// Register or unregister start at login for `exe` (started with
    /// `--background`).
    pub fn set_autostart(enabled: bool, exe: &Path) -> Result<(), String> {
        let key = wide(RUN_KEY);
        let value = wide(RUN_VALUE);
        if enabled {
            let command = wide(&format!("\"{}\" --background", exe.display()));
            // SAFETY: data is a NUL-terminated UTF-16 buffer of the given size.
            let r = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    value.as_ptr(),
                    REG_SZ,
                    command.as_ptr() as *const c_void,
                    (command.len() * 2) as u32,
                )
            };
            if r != ERROR_SUCCESS {
                return Err(format!("could not write the Run key (error {r})"));
            }
        } else {
            // SAFETY: valid key/value names.
            let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
            if r != ERROR_SUCCESS && r != 2 {
                return Err(format!("could not remove the Run key (error {r})"));
            }
        }
        Ok(())
    }

    fn read_hkcu_string(key: &str, value: &str) -> Option<String> {
        let key = wide(key);
        let value = wide(value);
        let mut size = 0u32;
        // SAFETY: size query with a null data pointer.
        let r = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size)
        };
        if r != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: `buf` holds `size` bytes.
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut c_void,
                &mut size,
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    /// Whether apps are to be light or dark in Windows' settings (Settings →
    /// Personalization → Colors).
    pub fn system_mode() -> Option<Mode> {
        let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let value = wide("AppsUseLightTheme");
        let (mut light, mut size) = (0u32, std::mem::size_of::<u32>() as u32);
        // SAFETY: valid names; the data pointer leads to as many bytes as
        // `size` says.
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                &mut light as *mut u32 as *mut c_void,
                &mut size,
            )
        };
        (r == ERROR_SUCCESS).then_some(if light == 0 { Mode::Dark } else { Mode::Light })
    }

    /// The local time.
    pub fn time_of_day() -> Option<TimeOfDay> {
        // SAFETY: the call fills in the plain integers it is given.
        let now = unsafe {
            let mut now = std::mem::zeroed();
            GetLocalTime(&mut now);
            now
        };
        Some(TimeOfDay::at(now.wHour, now.wMinute))
    }

    /// The Steam installation folder, from Steam's own registry entry.
    pub fn steam_dir() -> Option<std::path::PathBuf> {
        // Steam writes this path with forward slashes.
        let path = read_hkcu_string("Software\\Valve\\Steam", "SteamPath")
            .map(|s| std::path::PathBuf::from(s.replace('/', "\\")))
            .or_else(|| Some(std::path::PathBuf::from(r"C:\Program Files (x86)\Steam")))?;
        path.is_dir().then_some(path)
    }

    /// Show the system's open (or, with `save_as`, save) dialog on its own
    /// thread; the receiver gets the chosen path, or `None` if cancelled.
    /// `filters` are (description, "*.a;*.b") pairs.  A saved file gets the
    /// ending of `save_as` when the user types none.
    pub fn pick_file(title: &str, filters: &[(&str, &str)], save_as: Option<&str>) -> std::sync::mpsc::Receiver<Option<std::path::PathBuf>> {
        use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows_sys::Win32::UI::Controls::Dialogs::{
            GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
            OPENFILENAMEW,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let title = wide(title);
        let mut filter: Vec<u16> = Vec::new();
        for (name, pattern) in filters {
            filter.extend(name.encode_utf16());
            filter.push(0);
            filter.extend(pattern.encode_utf16());
            filter.push(0);
        }
        filter.push(0);
        let initial = save_as.map(|s| s.to_owned());
        let ext = wide(save_as.and_then(|name| name.rsplit_once('.')).map_or("", |(_, ext)| ext));
        let spawned = std::thread::Builder::new().name("file-dialog".into()).spawn(move || {
            // SAFETY: the dialog runs on this thread with COM initialized
            // for it; every pointer handed to it outlives the call.
            unsafe {
                let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
                let mut buffer = vec![0u16; 4096];
                if let Some(name) = &initial {
                    for (i, c) in name.encode_utf16().take(buffer.len() - 1).enumerate() {
                        buffer[i] = c;
                    }
                }
                let mut ofn: OPENFILENAMEW = std::mem::zeroed();
                ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
                ofn.lpstrFilter = filter.as_ptr();
                ofn.nFilterIndex = 1;
                ofn.lpstrFile = buffer.as_mut_ptr();
                ofn.nMaxFile = buffer.len() as u32;
                ofn.lpstrTitle = title.as_ptr();
                let ok = if initial.is_some() {
                    ofn.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST;
                    ofn.lpstrDefExt = ext.as_ptr();
                    GetSaveFileNameW(&mut ofn)
                } else {
                    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
                    GetOpenFileNameW(&mut ofn)
                };
                let result = (ok != 0).then(|| {
                    let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
                    std::path::PathBuf::from(String::from_utf16_lossy(&buffer[..len]))
                });
                if com >= 0 {
                    CoUninitialize();
                }
                // Nobody waits for it any more when the window closed.
                let _ = tx.send(result);
            }
        });
        if let Err(e) = spawned {
            // The receiver is closed, which counts as cancelled.
            tracing::error!(error = %e, "couldn't start a thread for the file dialog");
        }
        rx
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindowLongW, IsWindowVisible, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use super::imp::{own_window, show_popup};

    /// A hidden one-pixel window, destroyed when dropped.
    struct TestWindow(HWND);

    impl TestWindow {
        fn new(title: &str) -> TestWindow {
            let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
            let (class, title) = (wide("STATIC"), wide(title));
            // SAFETY: a system window class and valid strings.
            let hwnd = unsafe {
                CreateWindowExW(WS_EX_APPWINDOW, class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), null_mut(), null())
            };
            assert!(!hwnd.is_null());
            TestWindow(hwnd)
        }

        fn visible(&self) -> bool {
            // SAFETY: a live window of this thread.
            unsafe { IsWindowVisible(self.0) != 0 }
        }

        /// This thread's active window: the one that gets the keyboard once
        /// the program is in front.
        fn active(&self) -> bool {
            // SAFETY: no preconditions.
            unsafe { GetActiveWindow() == self.0 }
        }

        fn extended_style(&self) -> u32 {
            // SAFETY: a live window of this thread.
            unsafe { GetWindowLongW(self.0, GWL_EXSTYLE) as u32 }
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: created by this thread.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn windows_are_found_by_their_exact_title() {
        let window = TestWindow::new("OpenVRX test window");
        assert_eq!(own_window("OpenVRX test window"), Some(window.0));
        assert_eq!(own_window("OpenVRX test"), None);
        drop(window);
        assert_eq!(own_window("OpenVRX test window"), None);
    }

    #[test]
    fn popups_are_tool_windows_and_only_menus_take_the_keyboard() {
        let (menu, toast) = (TestWindow::new("OpenVRX test menu"), TestWindow::new("OpenVRX test notification"));
        show_popup("OpenVRX test menu", true);
        assert!(menu.visible() && menu.active());
        show_popup("OpenVRX test notification", false);
        assert!(toast.visible() && menu.active());
        for window in [&menu, &toast] {
            assert_eq!(window.extended_style() & (WS_EX_TOOLWINDOW | WS_EX_APPWINDOW), WS_EX_TOOLWINDOW);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    /// Single-instance guard (not enforced on this platform).
    pub struct SingleInstance;

    impl SingleInstance {
        pub fn acquire() -> Option<SingleInstance> {
            Some(SingleInstance)
        }
        pub fn listen(&self, _on_activate: impl Fn() + Send + 'static) {}
    }

    /// Not known here.
    pub fn work_area(_point: egui::Pos2) -> Option<egui::Rect> {
        None
    }

    /// Not known here.
    pub fn monitors() -> Vec<super::Monitor> {
        Vec::new()
    }

    /// Nothing to do: the window system shows pop-ups as they were built.
    pub fn show_popup(_title: &str, _activate: bool) {}

    pub fn autostart_enabled() -> bool {
        false
    }

    pub fn set_autostart(_enabled: bool, _exe: &Path) -> Result<(), String> {
        Err("launch at login is only implemented on Windows so far".into())
    }

    /// Not known here.
    pub fn system_mode() -> Option<openvrx_brand::color::Mode> {
        None
    }

    /// Not known here: the standard library has no local time.
    pub fn time_of_day() -> Option<crate::prefs::TimeOfDay> {
        None
    }

    /// File dialogs aren't implemented here; the receiver reports no choice
    /// (type the path instead).
    pub fn pick_file(_title: &str, _filters: &[(&str, &str)], _save_as: Option<&str>) -> std::sync::mpsc::Receiver<Option<std::path::PathBuf>> {
        let (tx, rx) = std::sync::mpsc::channel();
        // The receiver is right here.
        let _ = tx.send(None);
        rx
    }

    /// The Steam installation folder.
    pub fn steam_dir() -> Option<std::path::PathBuf> {
        let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
        [home.join(".steam/steam"), home.join(".local/share/Steam")].into_iter().find(|p| p.is_dir())
    }
}

pub use imp::*;

/// A pop-up window (a menu or a notification): no frame, see-through around
/// what it paints, above other windows and not in the taskbar.  Its first
/// frame must call [`show_popup`] with the same title and `activate`.
pub fn popup_builder(title: &str, activate: bool) -> egui::ViewportBuilder {
    // On Windows `show_popup` shows the window and makes it see-through; there,
    // asking eframe for transparency only gets an error into the log.
    let built_in = cfg!(not(windows));
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_decorations(false)
        .with_transparent(built_in)
        .with_visible(built_in)
        .with_resizable(false)
        .with_taskbar(false)
        .with_always_on_top()
        .with_active(activate)
}

/// Whether launch at login can be configured on this platform.
pub const AUTOSTART_SUPPORTED: bool = cfg!(windows);

/// Whether light and dark can follow the system or the time on this platform.
pub const AUTO_MODE_SUPPORTED: bool = cfg!(windows);
