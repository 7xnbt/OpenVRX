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
/// why the system couldn't, for instance because Steam isn't installed.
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

/// Hand what Steam Link's driver filed to the Steam client.  An error says
/// why that wasn't possible, for instance because Steam isn't installed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn hand_to_steam(connection: &str) -> Result<(), String> {
    let url = connection_url(connection);
    // Steam's own command passes an address on to the client that runs.  A
    // Steam from Flatpak has none; there the desktop knows whom to ask.
    for program in ["steam", "xdg-open"] {
        match open_with(program, &url) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("`{program}` can't open Steam's address: {error}")),
            Ok(()) => return Ok(()),
        }
    }
    Err("Steam's address can't be opened: there is neither a `steam` nor an `xdg-open` command".into())
}

/// Start a program with an address, and don't wait for it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_with(program: &str, url: &str) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    // In a group of its own it goes on when OpenVRX is ended from a terminal.
    let mut command = Command::new(program);
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    let mut started = command.spawn()?;
    // Somebody has to take notice of its end, or its number stays in use.
    std::thread::Builder::new().name("openvrx-steam-link".into()).spawn(move || {
        match started.wait() {
            Ok(status) if !status.success() => tracing::warn!(%status, "the program that hands Steam Link's address to Steam failed"),
            Err(error) => tracing::warn!(%error, "it can't be told whether Steam got Steam Link's address"),
            Ok(_) => {}
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_follows_the_address_as_it_is() {
        assert_eq!(connection_url("~1~2~3,4,5~~~~"), "steam://vr_connection_ready/~1~2~3,4,5~~~~");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_that_isnt_there_is_an_error_and_one_that_is_gets_the_address() {
        assert_eq!(open_with("openvrx-no-such-program", "x").unwrap_err().kind(), std::io::ErrorKind::NotFound);
        let temp = crate::testing::TempFolder::new("steam");
        let file = temp.path().join("made by its argument");
        open_with("touch", &file.to_string_lossy()).unwrap();
        let start = std::time::Instant::now();
        while !file.exists() {
            assert!(start.elapsed().as_secs() < 20);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
