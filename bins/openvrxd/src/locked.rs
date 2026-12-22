//! Whether Windows is locked, for "Pause VR when computer is locked".
//!
//! While Windows is locked, or shows its secure desktop (the lock screen,
//! Ctrl+Alt+Del, a UAC prompt), the desktop that gets the keyboard and mouse
//! is `Winlogon` instead of `Default`, and an ordinary program may not open
//! it at all.

/// The name of the desktop that ordinary programs run on.
const DEFAULT_DESKTOP: &str = "Default";

/// Windows is locked or shows its secure desktop.
#[cfg(windows)]
pub fn windows_is_locked() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, UOI_NAME,
    };

    // SAFETY: plain calls; the handle is closed before returning, and the
    // buffer is as large as its length says.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            // Refused: it is the secure desktop.
            return true;
        }
        let mut name = [0u16; 64];
        let mut needed = 0u32;
        let read = GetUserObjectInformationW(desktop, UOI_NAME, name.as_mut_ptr().cast(), (name.len() * 2) as u32, &mut needed);
        CloseDesktop(desktop);
        if read == 0 {
            return false;
        }
        let length = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        is_locked_desktop(&String::from_utf16_lossy(&name[..length]))
    }
}

/// Other systems don't say.
#[cfg(not(windows))]
pub fn windows_is_locked() -> bool {
    false
}

/// A desktop with this name takes the input only while Windows is locked.
fn is_locked_desktop(name: &str) -> bool {
    !name.eq_ignore_ascii_case(DEFAULT_DESKTOP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_ordinary_desktop_counts_as_unlocked() {
        assert!(!is_locked_desktop("Default"));
        assert!(is_locked_desktop("Winlogon"));
        assert!(is_locked_desktop("Screen-saver"));
    }
}
