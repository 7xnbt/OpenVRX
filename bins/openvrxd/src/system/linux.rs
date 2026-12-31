//! What Linux and macOS do for the runtime as a whole.

use std::io::Write;

use openvrx_core::processes::is_ignored;
use tokio::signal::unix::{signal, Signal, SignalKind};

use crate::daemon::Daemon;

/// End this process at once with an exit code.  The usual way would first run
/// code of all the drivers' libraries, which stay loaded while their threads
/// run.  One that waits there would keep the process for ever, and with it the
/// headset.
pub fn end_process(code: i32) -> ! {
    // The process ends without them, too.
    let _ = std::io::stdout().flush();
    // SAFETY: no preconditions; it runs no more code of this process.
    unsafe { libc::_exit(code) }
}

/// Learn how the programs end that this one starts.  Whoever started the
/// runtime may have turned that off, and it is passed on.
pub fn notice_ended_children() {
    // SAFETY: a plain call; there are no children yet.
    if unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) } == libc::SIG_ERR {
        let error = std::io::Error::last_os_error();
        tracing::warn!(%error, "the end of programs that the runtime starts may not be noticed");
    }
}

/// Notices that somebody ends the runtime: Ctrl+C in its terminal (`SIGINT`),
/// the system or the user with `kill` (`SIGTERM`), or the end of its terminal
/// (`SIGHUP`).
pub struct Told {
    signals: Option<[(Signal, &'static str); 2]>,
    /// `None` when it was started to outlive its terminal, as with `nohup`.
    hangup: Option<Signal>,
}

impl Told {
    /// Get ready for it.  From now on these signals don't end the process by
    /// themselves.
    pub fn listen() -> Self {
        let both = || Ok([(signal(SignalKind::interrupt())?, "SIGINT"), (signal(SignalKind::terminate())?, "SIGTERM")]);
        let refused = |error: &std::io::Error| tracing::warn!(%error, "signals can't be noticed, so Ctrl+C ends the runtime without a farewell");
        let hangup = (!is_ignored(libc::SIGHUP)).then(|| signal(SignalKind::hangup()).inspect_err(refused).ok()).flatten();
        Self { signals: both().inspect_err(refused).ok(), hangup }
    }

    /// Wait until the runtime is to end, by this or by `daemon`.
    pub async fn wait(&mut self, daemon: &Daemon) {
        match self.signal().await {
            Some(name) => tracing::info!("{name} came: the runtime is to end"),
            None => daemon.stopped().await,
        }
    }

    /// The signal that came, or `None` when none can come.
    async fn signal(&mut self) -> Option<&'static str> {
        let [(interrupt, first), (terminate, second)] = self.signals.as_mut()?;
        let hangup = async {
            match self.hangup.as_mut() {
                Some(hangup) => hangup.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            came = hangup => came.map(|()| "SIGHUP"),
            came = interrupt.recv() => came.map(|()| *first),
            came = terminate.recv() => came.map(|()| *second),
        }
    }
}

/// These systems give a program more than others only when it has extra rights.
pub fn raise_priority() {
    tracing::info!("the runtime keeps a normal priority on {}; tracking may suffer while programs keep every core busy", if cfg!(target_os = "macos") { "macOS" } else { "Linux" });
}

/// Remove the shared memory of programs that ended without doing it, which
/// would stay until the PC restarts.  Windows does this by itself.
pub fn remove_left_behind() {
    match openvrx_ipc::shared::remove_left_behind() {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "removed shared memory that programs left behind"),
        Err(error) => tracing::warn!(%error, "shared memory that programs left behind can't be removed"),
    }
}

/// Sleeping threads wake in time without being asked.
pub struct FineTimer;

impl FineTimer {
    /// Nothing to ask for.
    pub fn new() -> Self {
        Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_are_noticed_and_end_nothing_by_themselves() {
        let threads = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        threads.block_on(async {
            let mut told = Told::listen();
            for (number, name) in [(libc::SIGTERM, "SIGTERM"), (libc::SIGINT, "SIGINT"), (libc::SIGHUP, "SIGHUP"), (libc::SIGTERM, "SIGTERM")] {
                // SAFETY: a plain call; the signal has a handler by now.
                assert_eq!(unsafe { libc::kill(libc::getpid(), number) }, 0);
                assert_eq!(told.signal().await, Some(name));
            }
        });
    }
}
