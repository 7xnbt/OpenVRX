//! A window to show the picture in, with a thread of its own for its
//! messages.  It never takes the keyboard focus.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;

use openvrx_core::display::PixelRect;
use windows::core::{w, Error, Result, HSTRING};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

/// What kind of window.
pub enum Kind {
    /// An ordinary one with a title, whose inside has this size.  It is made
    /// smaller when the desktop has no room for it.
    Framed {
        /// Its title.
        title: String,
        /// Size in pixels.
        size: [u32; 2],
    },
    /// One without a frame in front of everything, covering this part of the
    /// desktop.
    Cover(PixelRect),
}

/// What the window's thread tells the frame loop.
#[derive(Default)]
struct State {
    /// Size of its inside: width in the upper half.
    size: AtomicU64,
    closed: AtomicBool,
    covers: AtomicBool,
}

/// An open window.  It closes when this is dropped.
pub struct Host {
    /// Its `HWND`, as a number, so that it may go to another thread.
    window: isize,
    state: Arc<State>,
}

impl Host {
    /// Open a window and wait until it is there.
    pub fn open(kind: Kind) -> Result<Self> {
        let state = Arc::new(State::default());
        let (ready, opened) = sync_channel(1);
        let thread_state = Arc::clone(&state);
        std::thread::Builder::new()
            .name("compositor-window".into())
            .spawn(move || run(kind, thread_state, &ready))
            .map_err(|e| Error::new(E_FAIL, format!("no thread for the window: {e}")))?;
        let window = opened.recv().map_err(|_| Error::new(E_FAIL, "the window's thread ended at once"))??;
        Ok(Self { window, state })
    }

    /// The window.
    pub fn window(&self) -> HWND {
        HWND(self.window as *mut _)
    }

    /// Size of its inside in pixels; 0 while it is minimized.
    pub fn size(&self) -> [u32; 2] {
        let packed = self.state.size.load(Ordering::Acquire);
        [(packed >> 32) as u32, packed as u32]
    }

    /// Somebody has closed it.
    pub fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::Acquire)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if !self.is_closed() {
            // SAFETY: plain call.  It fails only when the window is gone
            // already, which is what is asked for.
            let _ = unsafe { PostMessageW(self.window(), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn instance() -> Result<HINSTANCE> {
    // SAFETY: plain call for the program's own module.
    unsafe { GetModuleHandleW(None) }.map(Into::into)
}

/// The largest size with the same shape that leaves room on the desktop.
fn fitting(size: [u32; 2]) -> [i32; 2] {
    let mut area = RECT::default();
    // SAFETY: the call fills in the rectangle it is given.
    let known = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut area as *mut RECT).cast()), Default::default()) }.is_ok();
    let most = if known { [(area.right - area.left) as f32 * 0.6, (area.bottom - area.top) as f32 * 0.6] } else { [960.0, 540.0] };
    let scale = (most[0] / size[0].max(1) as f32).min(most[1] / size[1].max(1) as f32).min(1.0);
    size.map(|s| ((s as f32 * scale) as i32).max(64))
}

fn create(kind: &Kind, state: Arc<State>) -> Result<HWND> {
    let instance = instance()?;
    let class = w!("OpenVRXOutput");
    // SAFETY: plain calls with strings that live long enough.  The window
    // gets a reference to its state, which `procedure` gives back at the end.
    unsafe {
        let description = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassExW(&description) == 0 {
            let error = Error::from_win32();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        let (title, style, extended, at, size) = match kind {
            Kind::Framed { title, size } => {
                let [width, height] = fitting(*size);
                let mut outside = RECT { left: 0, top: 0, right: width, bottom: height };
                AdjustWindowRectEx(&mut outside, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0))?;
                let size = [outside.right - outside.left, outside.bottom - outside.top];
                // Nothing is typed into it.  Without the first flag, Windows
                // makes it the active window when the user closes another one;
                // the second one keeps it on the taskbar in spite of that.
                (HSTRING::from(title), WS_OVERLAPPEDWINDOW, WS_EX_NOACTIVATE | WS_EX_APPWINDOW, [CW_USEDEFAULT; 2], size)
            }
            Kind::Cover(area) => {
                let extended = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
                (HSTRING::from("OpenVRX"), WS_POPUP, extended, [area.x, area.y], [area.width as i32, area.height as i32])
            }
        };
        state.covers.store(matches!(kind, Kind::Cover(_)), Ordering::Release);
        let shared = Arc::into_raw(state);
        let window = CreateWindowExW(extended, class, &title, style, at[0], at[1], size[0], size[1], None, None, instance, Some(shared.cast()));
        match window {
            Ok(window) => {
                // It was not active before, and stays so.
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                Ok(window)
            }
            Err(e) => {
                // `WM_NCDESTROY` gives the state back if the window got so
                // far as to take it; if it didn't, a few bytes stay behind.
                Err(e)
            }
        }
    }
}

fn run(kind: Kind, state: Arc<State>, ready: &SyncSender<Result<isize>>) {
    // SAFETY: plain calls for this thread.  Without the awareness the window
    // is stretched by Windows, which is only ugly.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let window = create(&kind, Arc::clone(&state));
    let failed = window.is_err();
    // Nobody waits any more only if opening the output was given up, and then
    // `Host` was never made: nothing would close the window.
    if ready.send(window.map(|w| w.0 as isize)).is_err() || failed {
        state.closed.store(true, Ordering::Release);
        return;
    }
    let mut message = MSG::default();
    // SAFETY: the usual message loop.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    state.closed.store(true, Ordering::Release);
}

/// Handles the window's messages.
extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the pointer in the window's user data is the one from `create`,
    // which stays valid until `WM_NCDESTROY` gives it back; nothing here
    // panics.
    unsafe {
        if message == WM_NCCREATE {
            let creation = lparam.0 as *const CREATESTRUCTW;
            SetWindowLongPtrW(window, GWLP_USERDATA, (*creation).lpCreateParams as isize);
        }
        let shared = GetWindowLongPtrW(window, GWLP_USERDATA) as *const State;
        match (message, shared.as_ref()) {
            (WM_NCDESTROY, Some(_)) => {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                drop(Arc::from_raw(shared));
            }
            (WM_SIZE, Some(state)) => {
                let (width, height) = ((lparam.0 & 0xFFFF) as u64, ((lparam.0 >> 16) & 0xFFFF) as u64);
                state.size.store(width << 32 | height, Ordering::Release);
                return LRESULT(0);
            }
            (WM_SETCURSOR, Some(state)) if state.covers.load(Ordering::Acquire) => {
                SetCursor(None);
                return LRESULT(1);
            }
            (WM_MOUSEACTIVATE, Some(state)) => {
                if !state.covers.load(Ordering::Acquire) {
                    // A click brings other windows to the front by making
                    // them active.  If this fails it just stays where it is.
                    let _ = SetWindowPos(window, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                return LRESULT(MA_NOACTIVATE as isize);
            }
            // The picture covers everything; a background would only flicker.
            (WM_ERASEBKGND, _) => return LRESULT(1),
            (WM_DESTROY, _) => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}
