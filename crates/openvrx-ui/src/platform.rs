//! Operating-system integration: single instance, launch at login, window
//! chrome and opening files.  Linux and macOS have files of their own for it.

use std::path::Path;

/// Opens a folder or file with the system shell.
pub fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return std::process::Command::new("explorer").arg(path).spawn().map(|_| ()).map_err(|e| format!("could not open {}: {e}", path.display()));
    #[cfg(not(windows))]
    imp::open(path)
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
    imp::reveal(path)
}

mod view;
pub use view::{date_for_a_name, pictures_folder, refresh_rate};

/// A monitor the desktop is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Device name: `\\.\DISPLAY2`, or `DP-2` on Linux.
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
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HWND, LPARAM, POINT, RECT,
    };
    use windows_sys::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        CreateRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, GetWindowRgnBox, MonitorFromPoint, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTONEAREST, RGN_ERROR,
    };
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenEventW, SetEvent, TerminateProcess,
        WaitForMultipleObjects, EVENT_MODIFY_STATE, INFINITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EnumThreadWindows, EnumWindows, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowThreadProcessId, InternalGetWindowText,
        IsIconic, IsWindowVisible, PeekMessageW, SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, ShowWindowAsync,
        TranslateMessage, GWL_EXSTYLE, GW_HWNDPREV, HWND_NOTOPMOST, HWND_TOPMOST, MSG, PM_REMOVE, SHOW_WINDOW_CMD, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    pub use openvrx_compat::process::Process as OtherProcess;

    use crate::prefs::TimeOfDay;

    const MUTEX_NAME: &str = "Local\\OpenVRX.ControlCenter.Instance";
    const EVENT_NAME: &str = "Local\\OpenVRX.ControlCenter.Activate";
    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_VALUE: &str = "OpenVRX";
    /// Where Windows marks the entries under the Run key that the user has
    /// switched off, in Task Manager or in Windows' settings.
    const APPROVED_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Ownership of the single-instance mutex and the activation event.
    /// Once it is dropped, OpenVRX can be started again.
    pub struct SingleInstance {
        mutex: isize,
        event: isize,
        listener: Option<Listener>,
    }

    /// The thread that waits for the activation event, and the event that
    /// ends it.
    struct Listener {
        stop: isize,
        thread: std::thread::JoinHandle<()>,
    }

    // The handles are plain kernel object handles, usable from any thread.
    unsafe impl Send for SingleInstance {}

    impl SingleInstance {
        /// `Some` for the first instance; `None` when another instance runs
        /// (it has been asked to come to the front).
        pub fn acquire() -> Option<SingleInstance> {
            Self::named(MUTEX_NAME, EVENT_NAME)
        }

        pub(super) fn named(mutex_name: &str, event_name: &str) -> Option<SingleInstance> {
            let name = wide(mutex_name);
            // SAFETY: valid, NUL-terminated name; null security attributes.
            let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if mutex.is_null() {
                tracing::warn!("single-instance mutex unavailable; continuing without it");
                return Some(SingleInstance { mutex: 0, event: 0, listener: None });
            }
            let event_name = wide(event_name);
            if already {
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
            // SAFETY: auto-reset, initially unsignaled named event.
            let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr()) };
            Some(SingleInstance { mutex: mutex as isize, event: event as isize, listener: None })
        }

        /// Run `on_activate` whenever a second instance asks us to show up.
        pub fn listen(&mut self, on_activate: impl Fn() + Send + 'static) {
            if self.event == 0 || self.listener.is_some() {
                return;
            }
            // SAFETY: an unnamed event that stays signaled.
            let stop = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) } as isize;
            if stop == 0 {
                tracing::error!("no event for the listener, so a second start won't bring this window to the front");
                return;
            }
            let events = [self.event, stop];
            let spawned = std::thread::Builder::new().name("openvrx-activate".into()).spawn(move || loop {
                let handles = events.map(|event| event as HANDLE);
                // SAFETY: both handles stay open until this thread has ended.
                if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } != 0 {
                    break;
                }
                on_activate();
            });
            match spawned {
                Ok(thread) => self.listener = Some(Listener { stop, thread }),
                Err(e) => {
                    tracing::error!(error = %e, "a second start won't bring this window to the front");
                    // SAFETY: created above, and used by nobody.
                    unsafe { CloseHandle(stop as HANDLE) };
                }
            }
        }
    }

    impl Drop for SingleInstance {
        fn drop(&mut self) {
            // A listener that went on would take the calls meant for the next
            // OpenVRX: the event is shared by its name.
            if let Some(listener) = self.listener.take() {
                // SAFETY: the event is open until the thread has ended.
                unsafe { SetEvent(listener.stop as HANDLE) };
                if listener.thread.join().is_err() {
                    tracing::error!("bringing the window to the front had failed");
                }
                // SAFETY: created by `listen`, and nobody waits for it now.
                unsafe { CloseHandle(listener.stop as HANDLE) };
            }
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

    /// Whether another window hides all of this thread's window titled
    /// `title`.  Only those count that surely let nothing through.
    pub fn own_window_is_covered(title: &str) -> bool {
        own_window(title).is_some_and(|hwnd| {
            let Some(mine) = frame_of(hwnd) else { return false };
            let mut above = hwnd;
            // More windows than there are above it, in case they change places
            // meanwhile.
            for _ in 0..1000 {
                // SAFETY: a window that is gone only makes the call fail.
                above = unsafe { GetWindow(above, GW_HWNDPREV) };
                if above.is_null() {
                    return false;
                }
                if hides_what_is_below(above) && frame_of(above).is_some_and(|frame| contains(&frame, &mine)) {
                    return true;
                }
            }
            false
        })
    }

    /// The part of the screen a window takes up, without its shadow.
    fn frame_of(hwnd: HWND) -> Option<RECT> {
        let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: the buffer is a RECT, as this attribute wants.
        let result = unsafe {
            DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut frame).cast(), std::mem::size_of::<RECT>() as u32)
        };
        (result >= 0 && frame.right > frame.left && frame.bottom > frame.top).then_some(frame)
    }

    /// Whether `outer` has all of `inner` in it.
    fn contains(outer: &RECT, inner: &RECT) -> bool {
        outer.left <= inner.left && outer.top <= inner.top && outer.right >= inner.right && outer.bottom >= inner.bottom
    }

    /// Whether a window is an ordinary one on the screen.  Programs that draw
    /// over others, with parts that can be seen through, use these styles.
    fn hides_what_is_below(hwnd: HWND) -> bool {
        const SEE_THROUGH: u32 = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST;
        // SAFETY: plain questions about a window; one that is gone answers no.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & SEE_THROUGH != 0 {
                return false;
            }
            let mut cloaked = 0u32;
            // On another virtual desktop, for example.
            let asked = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), std::mem::size_of::<u32>() as u32);
            let mut region = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // Only windows of another shape than a rectangle have a region.
            asked >= 0 && cloaked == 0 && GetWindowRgnBox(hwnd, &mut region) == RGN_ERROR
        }
    }

    /// Whether this thread's window titled `title` can be seen, if there is one.
    #[cfg(test)]
    pub fn own_window_is_visible(title: &str) -> Option<bool> {
        // SAFETY: a live window of this thread.
        own_window(title).map(|hwnd| unsafe { IsWindowVisible(hwnd) != 0 })
    }

    /// Minimize this thread's window titled `title` or lift it, without taking
    /// the keyboard.  Returns whether it is minimized then.
    #[cfg(test)]
    pub fn own_window_is_minimized(title: &str, change: Option<bool>) -> Option<bool> {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;

        let hwnd = own_window(title)?;
        match change {
            // SAFETY: a live window of this thread.
            Some(true) => _ = unsafe { ShowWindow(hwnd, SW_SHOWMINNOACTIVE) },
            Some(false) => lift(hwnd, SW_SHOWNOACTIVATE),
            None => {}
        }
        // SAFETY: as above.
        Some(unsafe { IsIconic(hwnd) != 0 })
    }

    /// Hide every window of this process, also in the taskbar: this thread's
    /// at once, and those of others, such as a file dialog, as soon as their
    /// threads get to it.  One that hangs isn't waited for.
    pub fn hide_windows() {
        unsafe extern "system" fn visit(hwnd: HWND, _: LPARAM) -> BOOL {
            let mut process = 0;
            // SAFETY: a window that Windows passed; one that is gone by now
            // only makes the calls fail.
            unsafe {
                let thread = GetWindowThreadProcessId(hwnd, &mut process);
                if process != GetCurrentProcessId() || IsWindowVisible(hwnd) == 0 {
                    return 1;
                }
                if thread == GetCurrentThreadId() {
                    ShowWindow(hwnd, SW_HIDE);
                } else {
                    ShowWindowAsync(hwnd, SW_HIDE);
                }
            }
            1
        }
        // SAFETY: the callback only runs during this call.
        unsafe { EnumWindows(Some(visit), 0) };
    }

    /// Let the windows of this thread that winit has given up go.  It only
    /// sends them a message to say so, and no event loop reads it any more.
    /// Until they are gone, other programs' messages to them wait.
    pub fn finish_windows() {
        // SAFETY: MSG is plain data, filled by Windows; the messages go to
        // windows of this thread.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            // More than there ever are, so that it ends in any case.
            for _ in 0..10_000 {
                if PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) == 0 {
                    return;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    /// End this process at once, whatever its threads and libraries do.
    pub fn end_process(code: i32) -> ! {
        // SAFETY: no preconditions; Windows ends the process without running
        // any more of its code.
        unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
        std::process::exit(code)
    }

    /// Bring this thread's window titled `title` to the front, wherever it is:
    /// minimized, behind other programs' windows or on another monitor.
    /// False while it isn't on the screen yet; ask again in the next frame.
    ///
    /// egui's own command for it leaves a minimized window where it is, and
    /// winit, which carries it out, presses the Alt key for the user first.
    pub fn bring_to_front(_ctx: &egui::Context, title: &str) -> bool {
        // SAFETY: `own_window` returns live windows of this thread only.
        let Some(hwnd) = own_window(title).filter(|hwnd| unsafe { IsWindowVisible(*hwnd) } != 0) else { return false };
        lift(hwnd, SW_RESTORE);
        // Windows allows this to the program that is in front, which the
        // user's click on one of its windows makes this one.
        // SAFETY: as above.
        if unsafe { SetForegroundWindow(hwnd) == 0 && GetForegroundWindow() != hwnd } {
            tracing::info!(title, "Windows keeps the keyboard in another program; the window is only shown above it");
        }
        true
    }

    /// Show a window of this thread above all others except those that are
    /// always on top.  `restore` is how it is shown again when it was
    /// minimized.  Unlike giving it the keyboard, Windows allows this to every
    /// program.
    pub(super) fn lift(hwnd: HWND, restore: SHOW_WINDOW_CMD) {
        // SAFETY: a live window of this thread; the calls take no pointers.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, restore);
            }
            // Among those that are always on top for a moment: it stays above
            // the others when it leaves them.
            for place in [HWND_TOPMOST, HWND_NOTOPMOST] {
                if SetWindowPos(hwnd, place, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) == 0 {
                    tracing::warn!(error = GetLastError(), "a window couldn't be put above the others");
                }
            }
        }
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

    /// The command that starts `exe` at login.
    pub(super) fn login_command(exe: &Path) -> String {
        format!("\"{}\" --background", exe.display())
    }

    /// Whether Windows starts `exe` at login, by the `command` under the Run
    /// key and the `mark` that belongs to it.  The command may still name
    /// another copy of OpenVRX.
    pub(super) fn starts_at_login(command: Option<&str>, mark: Option<&[u8]>, exe: &Path) -> bool {
        let program = command.and_then(|command| command.strip_prefix('"')?.split('"').next());
        let is_ours = program.is_some_and(|program| program.to_lowercase() == exe.to_string_lossy().to_lowercase());
        // The first byte of the mark is odd while the entry is switched off.
        is_ours && mark.and_then(|mark| mark.first()).is_none_or(|state| state % 2 == 0)
    }

    /// Whether Windows starts this program at login.
    pub fn autostart_enabled() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        starts_at_login(read_hkcu_string(RUN_KEY, RUN_VALUE).as_deref(), login_mark().as_deref(), &exe)
    }

    /// The mark Windows has made for the entry, if it has made one.
    fn login_mark() -> Option<Vec<u8>> {
        let (key, value) = (wide(APPROVED_KEY), wide(RUN_VALUE));
        // It has 12 bytes.
        let mut mark = vec![0u8; 64];
        let mut size = mark.len() as u32;
        let data = mark.as_mut_ptr().cast();
        // SAFETY: `mark` holds `size` bytes.
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), data, &mut size) };
        mark.truncate(size as usize);
        (r == ERROR_SUCCESS).then_some(mark)
    }

    /// Register or unregister start at login for `exe` (started with
    /// `--background`).
    pub fn set_autostart(enabled: bool, exe: &Path) -> Result<(), String> {
        let key = wide(RUN_KEY);
        let value = wide(RUN_VALUE);
        if enabled {
            let command = wide(&login_command(exe));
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
            // With the mark that it is switched off, Windows wouldn't start it.
            let approved = wide(APPROVED_KEY);
            // SAFETY: valid key/value names.
            let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, approved.as_ptr(), value.as_ptr()) };
            if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
                return Err(format!("Windows has it switched off among its startup apps, which could not be changed (error {r})"));
            }
        } else {
            // SAFETY: valid key/value names.
            let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
            if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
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

/// Held by tests with visible windows: `hide_windows` hides those of every
/// thread.
#[cfg(all(test, windows))]
pub(crate) fn only_windows() -> std::sync::MutexGuard<'static, ()> {
    static ONLY_ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A failed test has destroyed its windows, too.
    ONLY_ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(all(test, windows))]
mod tests {
    use std::ptr::{null, null_mut};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindow, GetWindowLongW, IsIconic, IsWindowVisible, SetWindowLongW, SetWindowPos, ShowWindow,
        GWL_EXSTYLE, GW_HWNDNEXT, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW,
        WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    use super::imp::{
        bring_to_front, finish_windows, hide_windows, lift, login_command, own_window, own_window_is_covered, show_popup, starts_at_login, SingleInstance,
    };
    use super::only_windows;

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

        /// Whether it is in front of `other`.
        fn above(&self, other: &TestWindow) -> bool {
            let mut next = self.0;
            while !next.is_null() && next != other.0 {
                // SAFETY: a window that is gone by now only ends the walk.
                next = unsafe { GetWindow(next, GW_HWNDNEXT) };
            }
            !next.is_null()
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
    fn a_window_is_covered_by_one_that_hides_all_of_it() {
        const TITLE: &str = "OpenVRX test of a covered window";
        let _turn = only_windows();
        let (window, other) = (TestWindow::new(TITLE), TestWindow::new("OpenVRX test, above"));
        // Far off the screen, where no window of the user is.
        let place = |window: &TestWindow, after: HWND, [x, size]: [i32; 2]| {
            // SAFETY: live windows of this thread.
            assert_ne!(unsafe { SetWindowPos(window.0, after, x, -20_000, size, size, SWP_NOACTIVATE | SWP_SHOWWINDOW) }, 0);
        };
        place(&window, HWND_TOP, [-20_000, 40]);
        assert!(!own_window_is_covered(TITLE));
        place(&other, HWND_TOP, [-20_010, 60]);
        assert!(other.above(&window) && own_window_is_covered(TITLE));
        place(&other, HWND_TOP, [-19_990, 60]);
        assert!(!own_window_is_covered(TITLE), "a part looks out");
        place(&other, window.0, [-20_010, 60]);
        assert!(!own_window_is_covered(TITLE), "it is behind");
        place(&other, HWND_TOP, [-20_010, 60]);
        // SAFETY: a live window of this thread.
        unsafe { SetWindowLongW(other.0, GWL_EXSTYLE, (other.extended_style() | WS_EX_LAYERED) as i32) };
        assert!(!own_window_is_covered(TITLE), "it may be seen through");
        assert!(!own_window_is_covered("OpenVRX has no such window"));
    }

    #[test]
    fn windows_are_found_by_their_exact_title() {
        let window = TestWindow::new("OpenVRX test window");
        assert_eq!(own_window("OpenVRX test window"), Some(window.0));
        assert_eq!(own_window("OpenVRX test"), None);
        drop(window);
        assert_eq!(own_window("OpenVRX test window"), None);
    }

    /// Only what is decided: no test touches the registry.
    #[test]
    fn launch_at_login_is_on_only_when_windows_starts_this_very_program() {
        let exe = std::path::Path::new(r"C:\Programs\OpenVRX\openvrx.exe");
        let starts = |command: &str, mark: Option<&[u8]>| starts_at_login(Some(command), mark, exe);
        let ours = login_command(exe);
        assert_eq!(ours, r#""C:\Programs\OpenVRX\openvrx.exe" --background"#);
        assert!(starts(&ours, None) && starts(&ours.to_uppercase(), Some(&[2, 0, 0, 0])) && starts(&ours, Some(&[6, 0, 0, 0])));
        assert!(!starts(&ours, Some(&[3, 0, 0, 0, 1, 2, 3, 4])) && !starts(&ours, Some(&[7, 0, 0, 0])), "switched off in Task Manager");
        for other in [r#""C:\Downloads\openvrx.exe" --background"#, r#""C:\Programs\OpenVRX\openvrx.exe.old""#, "\"", ""] {
            assert!(!starts(other, None), "{other}");
        }
        assert!(!starts_at_login(None, None, exe), "there is no entry");
    }

    #[test]
    fn openvrx_can_be_started_again_as_soon_as_the_first_one_lets_go() {
        let names = ["mutex", "event"].map(|part| format!("Local\\OpenVRX-test-{}-{part}", std::process::id()));
        let acquire = || SingleInstance::named(&names[0], &names[1]);
        let calls = [(); 2].map(|()| std::sync::mpsc::channel());
        let wait = std::time::Duration::from_secs(5);

        let mut first = acquire().expect("nobody else has the name");
        let call = calls[0].0.clone();
        first.listen(move || call.send(()).unwrap());
        assert!(acquire().is_none(), "one is enough");
        calls[0].1.recv_timeout(wait).expect("the first one comes to the front");

        drop(first);
        let mut second = acquire().expect("the first one has let go");
        let call = calls[1].0.clone();
        second.listen(move || call.send(()).unwrap());
        for _ in 0..5 {
            assert!(acquire().is_none());
            calls[1].1.recv_timeout(wait).expect("the call reaches the one with the window");
        }
        assert!(calls[0].1.try_recv().is_err());
    }

    #[test]
    fn all_windows_of_the_thread_are_hidden_at_once() {
        let _only = only_windows();
        let (menu, toast) = (TestWindow::new("OpenVRX test menu to hide"), TestWindow::new("OpenVRX test toast to hide"));
        show_popup("OpenVRX test menu to hide", false);
        show_popup("OpenVRX test toast to hide", false);
        assert!(menu.visible() && toast.visible());
        hide_windows();
        assert!(!menu.visible() && !toast.visible());
        finish_windows();
    }

    #[test]
    fn windows_of_other_threads_are_hidden_without_waiting_for_them() {
        let _only = only_windows();
        // The first is like a file dialog, the second hangs: its thread never
        // looks at its messages.
        let threads = [("OpenVRX test dialog", false), ("OpenVRX test dialog that hangs", true)].map(|(title, hangs)| {
            let (shown, wait) = mpsc::channel();
            let (end, ended) = mpsc::channel::<()>();
            let thread = std::thread::spawn(move || {
                let window = TestWindow::new(title);
                // SAFETY: a live window of this thread.
                unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
                shown.send(window.visible()).unwrap();
                while hangs && matches!(ended.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let since = Instant::now();
                while !hangs && window.visible() && since.elapsed() < Duration::from_secs(10) {
                    finish_windows();
                    std::thread::sleep(Duration::from_millis(10));
                }
                window.visible()
            });
            assert!(wait.recv().unwrap(), "{title} is there");
            (thread, end)
        });
        let since = Instant::now();
        hide_windows();
        assert!(since.elapsed() < Duration::from_secs(1), "it waited for {:?}", since.elapsed());
        let [(dialog, _end), (hanging, end)] = threads;
        assert!(!dialog.join().unwrap(), "the dialog is hidden");
        drop(end);
        hanging.join().unwrap();
    }

    #[test]
    fn a_window_that_is_hidden_behind_others_or_minimized_is_lifted_above_them() {
        let _only = only_windows();
        let [ours, other] = ["OpenVRX test settings", "OpenVRX test game"].map(TestWindow::new);
        for window in [&ours, &other] {
            // SAFETY: a live window of this thread.
            unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
        }
        // The tests never take the keyboard.
        let lift = |window: &TestWindow| lift(window.0, SW_SHOWNOACTIVATE);
        lift(&other);
        assert!(other.above(&ours));
        lift(&ours);
        assert!(ours.above(&other));
        lift(&other);
        // SAFETY: a live window of this thread.
        unsafe { ShowWindow(ours.0, SW_SHOWMINNOACTIVE) };
        lift(&ours);
        // SAFETY: as above.
        assert!(unsafe { IsIconic(ours.0) } == 0 && ours.above(&other));
        assert_eq!(ours.extended_style() & WS_EX_TOPMOST, 0, "it isn't always on top from now on");
    }

    #[test]
    fn a_window_that_is_not_there_yet_is_asked_for_again() {
        let ctx = egui::Context::default();
        assert!(!bring_to_front(&ctx, "OpenVRX test nowhere"));
        let _hidden = TestWindow::new("OpenVRX test hidden");
        assert!(!bring_to_front(&ctx, "OpenVRX test hidden"));
    }

    #[test]
    fn popups_are_tool_windows_and_only_menus_take_the_keyboard() {
        let _only = only_windows();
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

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;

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
pub const AUTOSTART_SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

/// Whether light and dark can follow the system or the time on this platform.
pub const AUTO_MODE_SUPPORTED: bool = cfg!(any(windows, target_os = "linux", target_os = "macos"));

/// Whether this is only a preview with simulated devices: macOS has neither
/// headset drivers nor VR games.
pub const PREVIEW: bool = cfg!(target_os = "macos");

/// What texts for the user call the program that shows folders.
pub const FILE_MANAGER: &str = if cfg!(windows) {
    "Explorer"
} else if cfg!(target_os = "macos") {
    "Finder"
} else {
    "the file manager"
};
