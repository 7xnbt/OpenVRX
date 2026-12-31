//! Mouse and keyboard for Windows.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};

use super::{DesktopInput, InputEvent, MouseButton};

/// What the wheel of a mouse sends for one step.
const STEP: i32 = 120;

/// The real mouse and keyboard.
#[derive(Debug, Default)]
pub struct WindowsInput;

/// The middle of a pixel in the units Windows wants: 65536 for the whole
/// desktop.
fn absolute(pixel: i32, start: i32, end: i32) -> i32 {
    let size = i64::from(end - start).max(1);
    let inside = i64::from(pixel - start).clamp(0, size - 1);
    ((2 * inside + 1) * 32768 / size) as i32
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    // Windows reads the wheel's number as a signed one.
    let mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}

/// What to hand to Windows for an event.
fn translate([left, top, right, bottom]: [i32; 4], event: InputEvent) -> INPUT {
    match event {
        InputEvent::Move([x, y]) => {
            let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
            mouse(absolute(x, left, right), absolute(y, top, bottom), 0, flags)
        }
        InputEvent::Button { button, down } => {
            let flags = match (button, down) {
                (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
                (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
                (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
                (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
                (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
                (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
            };
            mouse(0, 0, 0, flags)
        }
        InputEvent::Wheel { sideways, steps } => mouse(0, 0, steps * STEP, if sideways { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL }),
        InputEvent::Key(stroke) => {
            let mut flags = KEYEVENTF_SCANCODE;
            for (set, flag) in [(stroke.extended, KEYEVENTF_EXTENDEDKEY), (!stroke.down, KEYEVENTF_KEYUP)] {
                flags |= if set { flag } else { KEYBD_EVENT_FLAGS(0) };
            }
            let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: stroke.code, dwFlags: flags, time: 0, dwExtraInfo: 0 };
            INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
        }
    }
}

impl DesktopInput for WindowsInput {
    fn send(&mut self, desktop: [i32; 4], events: &[InputEvent]) -> Result<(), String> {
        if events.is_empty() {
            return Ok(());
        }
        let inputs: Vec<INPUT> = events.iter().map(|event| translate(desktop, *event)).collect();
        // SAFETY: the structures are complete and live for the call.
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            return Ok(());
        }
        Err("Windows doesn't take the pointer's clicks right now. A window that runs as administrator or a security prompt may be in front.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::keymap::Stroke;

    #[test]
    fn every_pixel_is_hit() {
        // Windows takes the pixel `n * size / 65536`.
        for (start, end) in [(0, 2560), (-1080, 2560), (-555, 1440)] {
            for pixel in start..end {
                let n = i64::from(absolute(pixel, start, end));
                assert_eq!((n * i64::from(end - start) / 65536) as i32 + start, pixel);
            }
        }
        assert_eq!(absolute(5000, 0, 1920), absolute(1919, 0, 1920));
    }

    #[test]
    fn events_become_what_windows_understands() {
        let desktop = [0, 0, 100, 100];
        // SAFETY: the kind says which part of the union is there.
        let mouse = |event| unsafe { translate(desktop, event).Anonymous.mi };
        for (button, down, flags) in [
            (MouseButton::Left, true, MOUSEEVENTF_LEFTDOWN),
            (MouseButton::Right, false, MOUSEEVENTF_RIGHTUP),
            (MouseButton::Middle, true, MOUSEEVENTF_MIDDLEDOWN),
            (MouseButton::Middle, false, MOUSEEVENTF_MIDDLEUP),
        ] {
            assert_eq!(mouse(InputEvent::Button { button, down }).dwFlags, flags);
        }
        let wheel = mouse(InputEvent::Wheel { sideways: false, steps: -2 });
        assert_eq!((wheel.mouseData as i32, wheel.dwFlags), (-240, MOUSEEVENTF_WHEEL));
        // SAFETY: as above.
        let key = unsafe { translate(desktop, InputEvent::Key(Stroke { code: 0x1D, extended: true, down: false })).Anonymous.ki };
        assert_eq!((key.wScan, key.dwFlags), (0x1D, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
    }
}
