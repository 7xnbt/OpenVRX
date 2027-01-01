//! What Windows does for the runtime as a whole.

mod session;

use tokio::sync::mpsc::UnboundedReceiver;

use crate::daemon::Daemon;

/// End this process with an exit code.  Windows ends its other threads first,
/// so none of them can keep it.
pub fn end_process(code: i32) -> ! {
    std::process::exit(code)
}

/// Notices that somebody ends the runtime: the user from its console, or
/// Windows because the user signs out or shuts the PC down.
pub struct Told {
    session: UnboundedReceiver<&'static str>,
}

impl Told {
    /// Get ready for it.
    pub fn listen() -> Self {
        Self { session: session::listen() }
    }

    /// Wait until the runtime is to end, by this or by `daemon`.
    pub async fn wait(&mut self, daemon: &Daemon) {
        let console = async {
            match tokio::signal::ctrl_c().await {
                Ok(()) => tracing::info!("Ctrl+C was pressed"),
                // Without a console there is nothing to wait for.
                Err(error) => {
                    tracing::debug!(%error, "Ctrl+C can't be noticed");
                    daemon.stopped().await;
                }
            }
        };
        tokio::select! {
            () = console => {}
            Some(why) = self.session.recv() => tracing::info!("{why}: the runtime is to end"),
        }
    }
}

/// Run before ordinary programs, as SteamVR's server and compositor do.  The
/// drivers run in this process, and some of them do all their tracking here:
/// Oasis looks through the cameras of Windows Mixed Reality headsets on
/// threads of its own.  At normal priority a game that keeps every core busy,
/// as most do while they load, starves that tracking until it loses its way
/// and the world drifts.  Nothing here spins: the threads sleep until there
/// is something to do.
pub fn raise_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, HIGH_PRIORITY_CLASS};
    // SAFETY: plain calls for this process; the result is checked.
    if unsafe { SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS) } == 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "the runtime keeps a normal priority; tracking and the picture may suffer while programs are busy");
    } else {
        tracing::info!("the runtime runs before ordinary programs");
    }
}

/// Windows wakes sleeping threads every 15.6 ms unless a program asks for
/// more.  Drivers rely on their host to do so.
pub struct FineTimer(bool);

impl FineTimer {
    /// Ask for it until this is dropped.
    pub fn new() -> Self {
        // SAFETY: a plain call with a constant.
        let code = unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };
        if code != 0 {
            tracing::warn!(code, "the timer stays coarse");
        }
        Self(code == 0)
    }
}

impl Drop for FineTimer {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: undoes the call in `new`.
            unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };
        }
    }
}
