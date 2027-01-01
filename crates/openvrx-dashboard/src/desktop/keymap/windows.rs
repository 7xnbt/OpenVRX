//! Windows' keyboard layouts.

use windows::Win32::Globalization::{NormalizationC, NormalizeString};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MapVirtualKeyExW, ToUnicodeEx, HKL, MAPVK_VSC_TO_VK_EX, VK_CONTROL, VK_LCONTROL, VK_LSHIFT, VK_MENU, VK_RMENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::Glyph;

pub(super) const NAME: &str = "Windows";

/// The number of the layout that is active in the window the user works with.
pub(super) fn active() -> isize {
    // SAFETY: plain calls; a window that just closed gives thread 0, for
    // which Windows tells the layout of this thread.
    unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        GetKeyboardLayout(thread).0 as isize
    }
}

/// Tells what a key (by its scan code) writes alone, with Shift, with AltGr and
/// with both.
pub(super) fn reader(number: isize) -> Option<impl FnMut(u16, usize) -> Glyph> {
    let layout = HKL(number as *mut core::ffi::c_void);
    Some(move |code: u16, level: usize| -> Glyph {
        let mut pressed = [0u8; 256];
        let down = |pressed: &mut [u8; 256], keys: &[u16]| keys.iter().for_each(|k| pressed[usize::from(*k)] = 0x80);
        if level & 1 != 0 {
            down(&mut pressed, &[VK_SHIFT.0, VK_LSHIFT.0]);
        }
        if level & 2 != 0 {
            down(&mut pressed, &[VK_CONTROL.0, VK_LCONTROL.0, VK_MENU.0, VK_RMENU.0]);
        }
        let mut text = [0u16; 8];
        // SAFETY: the arrays have the sizes the functions are told.  Flag
        // 4 keeps Windows from taking an accent for typed.
        let count = unsafe {
            let key = MapVirtualKeyExW(u32::from(code), MAPVK_VSC_TO_VK_EX, layout);
            ToUnicodeEx(key, u32::from(code), &pressed, &mut text, 4, layout)
        };
        let dead = count < 0;
        let length = if dead { 1 } else { (count as usize).min(text.len()) };
        let text: String = char::decode_utf16(text[..length].iter().copied()).filter_map(Result::ok).filter(|c| !c.is_control()).collect();
        Glyph { dead: dead && !text.is_empty(), text }
    })
}

/// A letter and the mark after it as one character, if there is such a one.
/// Nothing when Windows can't tell.
pub(super) fn composed(text: &str) -> String {
    let source: Vec<u16> = text.encode_utf16().collect();
    let mut composed = [0u16; 16];
    // SAFETY: both slices carry their lengths.
    let length = unsafe { NormalizeString(NormalizationC, &source, Some(&mut composed)) };
    usize::try_from(length).ok().and_then(|l| composed.get(..l)).map(String::from_utf16_lossy).unwrap_or_default()
}
