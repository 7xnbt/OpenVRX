//! What the VR View asks the desktop: how often its monitor shows a picture,
//! where pictures are kept, and what time it is for their names.

use std::path::PathBuf;

/// How many pictures a second the monitor shows that this thread's window titled
/// `title` is on.  `None` when the desktop doesn't say.
#[cfg(windows)]
pub fn refresh_rate(title: &str) -> Option<f32> {
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromWindow, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    };

    let window = super::imp::own_window(title)?;
    // SAFETY: both structures are plain data with their sizes set and outlive the
    // calls; the device's name ends with a zero, as Windows wrote it.
    let rate = unsafe {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), (&raw mut info).cast()) == 0 {
            return None;
        }
        let mut mode: DEVMODEW = std::mem::zeroed();
        mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) == 0 {
            return None;
        }
        mode.dmDisplayFrequency
    };
    // 0 and 1 stand for "whatever the hardware does".
    (rate > 1).then_some(rate as f32)
}

/// Nobody is asked here yet.
#[cfg(not(windows))]
pub fn refresh_rate(_title: &str) -> Option<f32> {
    None
}

/// The user's folder for pictures.
#[cfg(windows)]
pub fn pictures_folder() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath};

    let mut text = std::ptr::null_mut();
    // SAFETY: the call writes a pointer to a text that ends with a zero, or a null
    // pointer; the memory is given back in both cases, as its manual wants.
    unsafe {
        let found = SHGetKnownFolderPath(&FOLDERID_Pictures, 0, std::ptr::null_mut(), &mut text) >= 0 && !text.is_null();
        let folder = found.then(|| {
            let length = (0..).take_while(|n| *text.add(*n) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(text, length)))
        });
        CoTaskMemFree(text.cast());
        folder
    }
}

/// The user's folder for pictures, as the desktop's list of folders names it.
#[cfg(not(windows))]
pub fn pictures_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute())?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    let list = std::fs::read_to_string(config.unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs")).unwrap_or_default();
    Some(named_folder(&list, &home).unwrap_or_else(|| home.join("Pictures")))
}

/// The folder for pictures in a list of folders: `XDG_PICTURES_DIR="$HOME/..."`.
#[cfg(any(test, not(windows)))]
fn named_folder(list: &str, home: &std::path::Path) -> Option<PathBuf> {
    let value = list.lines().find_map(|line| line.trim().strip_prefix("XDG_PICTURES_DIR="))?.trim().trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|folder| value.starts_with('/') && folder != std::path::Path::new("/")),
    }
}

/// The local date and time as part of a file's name.
#[cfg(windows)]
pub fn date_for_a_name() -> Option<String> {
    // SAFETY: the call fills in the plain integers it is given.
    let now = unsafe {
        let mut now = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now);
        now
    };
    Some(date([now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond].map(i32::from)))
}

/// The local date and time as part of a file's name.
#[cfg(not(windows))]
pub fn date_for_a_name() -> Option<String> {
    // SAFETY: both calls get pointers to values that outlive them; `tm` is plain
    // data, and its zone name isn't used.
    let now = unsafe {
        let mut now: libc::tm = std::mem::zeroed();
        let seconds = libc::time(std::ptr::null_mut());
        (!libc::localtime_r(&seconds, &mut now).is_null()).then_some(now)
    }?;
    Some(date([now.tm_year + 1900, now.tm_mon + 1, now.tm_mday, now.tm_hour, now.tm_min, now.tm_sec]))
}

fn date([year, month, day, hour, minute, second]: [i32; 6]) -> String {
    format!("{year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_for_pictures_is_found_in_the_desktops_list() {
        let home = std::path::Path::new("/home/somebody");
        let list = "# comment\nXDG_MUSIC_DIR=\"$HOME/Musik\"\nXDG_PICTURES_DIR=\"$HOME/Bilder\"\n";
        assert_eq!(named_folder(list, home), Some(home.join("Bilder")));
        assert_eq!(named_folder("XDG_PICTURES_DIR=\"/data/pictures\"", home), Some(PathBuf::from("/data/pictures")));
        assert_eq!(named_folder("XDG_PICTURES_DIR=\"relative\"", home), None);
        assert_eq!(named_folder("", home), None);
    }

    #[test]
    fn dates_sort_by_name() {
        assert_eq!(date([2026, 1, 9, 7, 5, 3]), "2026-01-09 07-05-03");
        let now = date_for_a_name().expect("the clock is set");
        assert!(now.len() == 19 && now > date([2025, 1, 1, 0, 0, 0]), "{now}");
        assert!(pictures_folder().is_some_and(|folder| folder.is_absolute()));
    }
}
