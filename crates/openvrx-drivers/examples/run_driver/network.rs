//! Keeps a driver off the network.
//!
//! Drivers like ALVR's wait for other devices to connect.  The first time a
//! program does that, Windows' firewall asks the user whether it may, and a
//! test shouldn't leave questions and firewall rules behind.

use std::net::UdpSocket;

use windows_sys::Win32::Networking::WinSock::{WSASetLastError, SOCKET_ERROR, WSAEACCES};
use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_EXECUTE_READWRITE};

/// Stands in for Winsock's `bind`.
unsafe extern "system" fn refuse_socket(_socket: usize, _address: *const u8, _length: i32) -> i32 {
    WSASetLastError(WSAEACCES);
    SOCKET_ERROR
}

/// From now on no socket of this process can be given an address, so nobody
/// can connect to it.
pub fn refuse() -> Result<(), String> {
    // SAFETY: this is a library of Windows, and it stays loaded: `WSASetLastError` is in it.
    let library = unsafe { libloading::Library::new("ws2_32.dll") }.map_err(|e| format!("ws2_32.dll can't be found: {e}"))?;
    // SAFETY: only the address is used.
    let bind = *unsafe { library.get::<*mut u8>(b"bind\0") }.map_err(|e| format!("`bind` can't be found: {e}"))?;

    // mov rax, address; jmp rax
    let mut jump = [0x48, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xE0];
    jump[2..10].copy_from_slice(&(refuse_socket as *const () as u64).to_le_bytes());
    let mut before = 0;
    // SAFETY: the function is longer than the jump, and no other thread of
    // this process uses sockets yet.  Other processes have their own copy.
    unsafe {
        if VirtualProtect(bind.cast(), jump.len(), PAGE_EXECUTE_READWRITE, &mut before) == 0 {
            return Err(format!("`bind` can't be changed: {}", std::io::Error::last_os_error()));
        }
        std::ptr::copy_nonoverlapping(jump.as_ptr(), bind, jump.len());
        // Putting the protection back can only fail if it couldn't be changed.
        let _ = VirtualProtect(bind.cast(), jump.len(), before, &mut before);
    }
    match UdpSocket::bind("127.0.0.1:0") {
        Err(e) if e.raw_os_error() == Some(WSAEACCES) => Ok(()),
        other => Err(format!("sockets can still be opened: {other:?}")),
    }
}
