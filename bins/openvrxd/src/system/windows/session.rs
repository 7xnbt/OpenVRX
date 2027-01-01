//! Learning that Windows signs the user out or shuts down.
//!
//! Windows tells that to windows.  A process without one is ended at once: a
//! driver that is just starting would look as if it had taken the runtime
//! down, and controllers would stay on.  So there is a window that is never
//! shown, on a thread of its own.

use std::cell::RefCell;
use std::io;
use std::ptr::{null, null_mut};
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG, WM_CLOSE, WM_ENDSESSION, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

/// Windows ends the process as soon as the message is answered, or when that
/// takes 5 s.  The runtime usually needs less, and ends by itself then.
const HOLD_UP: Duration = Duration::from_millis(4500);

/// The window's class, by which nobody else's is mistaken for it.
const CLASS: &str = "OpenVRXSession";

thread_local! {
    /// Whom the window of this thread tells.
    static TELL: RefCell<Option<UnboundedSender<&'static str>>> = const { RefCell::new(None) };
}

/// Hear from now on why the runtime is to end.  Nothing comes when that isn't
/// possible, which is logged.
pub fn listen() -> UnboundedReceiver<&'static str> {
    let (tell, told) = unbounded_channel();
    let thread = std::thread::Builder::new().name("session".into()).spawn(move || {
        TELL.set(Some(tell));
        if let Err(error) = wait_for_messages() {
            tracing::warn!(%error, "the runtime won't notice when Windows shuts down");
        }
    });
    if let Err(error) = thread {
        tracing::warn!(%error, "the runtime won't notice when Windows shuts down");
    }
    told
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Make the window and look after it, until the process ends.
fn wait_for_messages() -> io::Result<()> {
    let class = wide(CLASS);
    // SAFETY: plain calls with strings and a description that outlive them.
    // The window isn't one for messages only, since those aren't told.
    unsafe {
        let instance = GetModuleHandleW(null());
        // A second one in this process, as in tests, fails here and has the class.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(answer), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() });
        let extended = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let (name, none) = (class.as_ptr(), null_mut());
        if CreateWindowExW(extended, name, name, WS_POPUP, 0, 0, 0, 0, none, null_mut(), instance, null()).is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

fn tell(why: &'static str) {
    // Fails when the runtime ends already.
    TELL.with_borrow(|tell| tell.as_ref().map(|tell| tell.send(why)));
}

unsafe extern "system" fn answer(window: HWND, message: u32, what: WPARAM, more: LPARAM) -> LRESULT {
    match message {
        // It is only a question before, and this says if nothing came of it.
        WM_ENDSESSION if what != 0 => {
            tell("Windows signs the user out or shuts down");
            std::thread::sleep(HOLD_UP);
            0
        }
        WM_CLOSE => {
            tell("another program asked for it");
            0
        }
        // SAFETY: what Windows passed is passed on.
        _ => unsafe { DefWindowProcW(window, message, what, more) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, SendNotifyMessageW, WM_QUERYENDSESSION,
    };

    /// The window of this process, which may not be the only one that runs.
    fn own_window() -> Option<HWND> {
        let class = wide(CLASS);
        let mut window = null_mut();
        loop {
            // SAFETY: plain calls; the string and the number outlive them.
            unsafe {
                window = FindWindowExW(null_mut(), window, class.as_ptr(), null());
                if window.is_null() {
                    return None;
                }
                let mut process = 0;
                GetWindowThreadProcessId(window, &mut process);
                if process == std::process::id() {
                    return Some(window);
                }
            }
        }
    }

    #[test]
    fn the_end_of_the_session_is_told_but_not_the_question_before() {
        let mut told = listen();
        let start = std::time::Instant::now();
        let window = loop {
            match own_window() {
                Some(window) => break window,
                None => assert!(start.elapsed() < Duration::from_secs(10), "there is no window"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // SAFETY: plain calls with a window of this process.
        let send = |message, what| assert_ne!(unsafe { SendNotifyMessageW(window, message, what, 0) }, 0);
        assert_eq!(unsafe { IsWindowVisible(window) }, 0);
        // Somebody else kept Windows from shutting down.
        send(WM_QUERYENDSESSION, 0);
        send(WM_ENDSESSION, 0);
        send(WM_CLOSE, 0);
        assert_eq!(told.blocking_recv(), Some("another program asked for it"), "and nothing before it");
        send(WM_ENDSESSION, 1);
        assert_eq!(told.blocking_recv(), Some("Windows signs the user out or shuts down"));
    }
}
