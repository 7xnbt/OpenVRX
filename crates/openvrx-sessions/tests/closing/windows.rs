//! The windows of a test game.

use std::process::{Command, ExitStatus};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW, MSG, PM_REMOVE, WM_CLOSE, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

use super::{BY_CLOSED_QUESTION, BY_WINDOW, PART};

/// A window where nobody sees it, and that doesn't take the focus.
unsafe fn show(class: PCWSTR, owner: Option<HWND>) -> HWND {
    let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    unsafe { CreateWindowExW(ex, class, w!("Test"), WS_POPUP | WS_VISIBLE, -20000, -20000, 8, 8, owner.unwrap_or_default(), None, None, None) }.unwrap()
}

const GAME: PCWSTR = w!("OpenVRX test game");
const QUESTION: PCWSTR = w!("OpenVRX test question");

unsafe extern "system" fn question(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        std::process::exit(BY_CLOSED_QUESTION);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

unsafe extern "system" fn window(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        let part = std::env::var(PART).unwrap_or_default();
        if part.contains("window") {
            std::process::exit(BY_WINDOW);
        }
        if part.split(' ').any(|p| p == "asks") {
            // "Save changes?"
            unsafe { show(QUESTION, Some(window)) };
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// What the user sees of a game.
pub struct Desktop {
    main: Option<HWND>,
}

impl Desktop {
    /// With its window, or without one so far.
    pub fn new(shown: bool) -> Self {
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window), lpszClassName: GAME, ..Default::default() });
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(question), lpszClassName: QUESTION, ..Default::default() });
            Self { main: shown.then(|| show(GAME, None)) }
        }
    }

    /// Do what the windows are asked to.
    pub fn react(&self) {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&message) };
        }
    }

    /// Ask the user something.
    pub fn ask(&self) {
        unsafe { show(QUESTION, None) };
    }

    /// Show another window instead.
    pub fn replace(&self) {
        unsafe {
            show(GAME, None);
            self.main.iter().for_each(|main| DestroyWindow(*main).unwrap());
        }
    }
}

/// How a game ended: 1 when it was made to.
pub fn code_of(status: ExitStatus) -> i32 {
    status.code().unwrap()
}

/// A program that has nothing to do with VR.
pub fn waits_for_a_line() -> Command {
    let mut command = Command::new("cmd");
    command.args(["/c", "set /p line="]);
    command
}
