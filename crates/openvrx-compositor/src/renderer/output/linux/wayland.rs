//! What the uses of a Wayland desktop have in common.

use std::os::fd::{AsFd, AsRawFd};
use std::time::{Duration, Instant};

use openvrx_vulkan::ash::vk;
use wayland_client::{Connection, DispatchError, EventQueue};

/// Dispatch what has come in, and wait for more until `done` or for `longest`.
/// Returns whether it is done.
pub fn dispatch_until<S>(
    queue: &mut EventQueue<S>,
    state: &mut S,
    longest: Duration,
    done: impl Fn(&S) -> bool,
) -> Result<bool, DispatchError> {
    let end = Instant::now() + longest;
    loop {
        queue.dispatch_pending(state)?;
        if done(state) {
            return Ok(true);
        }
        queue.flush()?;
        // None when something has come in meanwhile.
        let Some(reading) = queue.prepare_read() else { continue };
        let left = end.saturating_duration_since(Instant::now());
        let milliseconds = libc::c_int::try_from(left.as_millis()).unwrap_or(libc::c_int::MAX);
        let mut asked = libc::pollfd { fd: reading.connection_fd().as_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: plain call with one structure that outlives it.
        let ready = unsafe { libc::poll(&mut asked, 1, milliseconds) };
        if ready > 0 {
            reading.read()?;
        } else if left.is_zero() {
            return Ok(false);
        }
    }
}

/// The connection as Vulkan wants it.
pub fn display_pointer(connection: &Connection) -> *mut vk::wl_display {
    connection.backend().display_ptr().cast()
}

/// Connect to the desktop this program runs in.
pub fn connect() -> Result<Connection, String> {
    Connection::connect_to_env().map_err(|error| error.to_string())
}

