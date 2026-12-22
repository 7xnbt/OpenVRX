//! What Steam Link needs from the Steam client.
//!
//! A headset that streams through Steam Link learns from the Steam client how
//! to reach the PC.  Steam Link's driver (`vrlink`) files that under the path
//! `/steam/vr_connection_ready` ([`HostEvent::SteamLinkReady`](crate::HostEvent));
//! SteamVR's server 2.19.7 hands it to the Steam client through Steam's own
//! interface for it or, when it doesn't have that, by opening the address
//! `steam://vr_connection_ready/` followed by the text, which the Steam client
//! answers.  OpenVRX does the latter.

/// The address the Steam client answers, without the text after it.
pub const CONNECTION_READY_URL: &str = "steam://vr_connection_ready/";

/// The address for what Steam Link's driver filed.
pub fn connection_url(connection: &str) -> String {
    format!("{CONNECTION_READY_URL}{connection}")
}

/// Hand what Steam Link's driver filed to the Steam client.  An error says
/// why Windows couldn't, for instance because Steam isn't installed.
#[cfg(windows)]
pub fn hand_to_steam(connection: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW};

    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, url) = (wide("open"), wide(&connection_url(connection)));
    // SAFETY: plain data; the zeroed parts are optional.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NO_CONSOLE;
    info.lpVerb = verb.as_ptr();
    info.lpFile = url.as_ptr();
    // `SW_SHOWNORMAL`; Steam decides itself whether to show anything.
    info.nShow = 1;
    // SAFETY: the texts end with a zero and outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(format!("Windows can't open Steam's address: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_follows_the_address_as_it_is() {
        assert_eq!(connection_url("~1~2~3,4,5~~~~"), "steam://vr_connection_ready/~1~2~3,4,5~~~~");
    }
}
