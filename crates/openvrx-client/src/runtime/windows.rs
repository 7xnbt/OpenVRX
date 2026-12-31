//! The runtime's process on Windows: watching it, and starting it.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};

use openvrx_ipc::protocol::Endpoint;
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    PROCESS_SYNCHRONIZE,
};

/// Variables that do so on Windows only.
pub(super) const OF_THIS_PROGRAM: [&str; 0] = [];

/// The runtime's process, to notice when it ends.
pub(super) struct Process(OwnedHandle);

impl Process {
    pub(super) fn open(pid: u32) -> Option<Self> {
        // SAFETY: plain Win32 call; the new handle gets one owner.
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            (!handle.is_null()).then(|| Self(OwnedHandle::from_raw_handle(handle)))
        }
    }

    pub(super) fn has_ended(&self) -> bool {
        // SAFETY: a valid process handle.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) != WAIT_TIMEOUT }
    }
}

/// The name to connect to.
pub(super) fn address(endpoint: Endpoint) -> Option<String> {
    match endpoint {
        Endpoint::NamedPipe(name) => Some(name),
        Endpoint::Unix(_) => None,
    }
}

/// Start the command that `make` makes, so that it doesn't end with this
/// program.
pub(super) fn start(make: impl Fn() -> Command) -> io::Result<Child> {
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Out of the program's job, if it is in one that lets it, so that
    // the runtime doesn't end with the program.
    make().creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB).spawn().or_else(|_| make().creation_flags(flags).spawn())
}

/// Why this program must not start the runtime, if there is a reason.
pub(super) fn may_not_start() -> Option<&'static str> {
    // It would run as administrator too, and then no ordinary
    // program could talk to it.
    is_elevated().then_some("this program runs as administrator; start OpenVRX first")
}

fn is_elevated() -> bool {
    let mut token = std::ptr::null_mut();
    // SAFETY: plain Win32 calls; the token handle gets one owner, and the
    // structure has the size that is passed.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0;
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) != 0
            && elevation.TokenIsElevated != 0
    }
}
