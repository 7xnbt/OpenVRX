//! Notices that somebody ends the app without its windows: the desktop when
//! the user logs out (`SIGTERM`), or Ctrl+C or the end of its terminal.

use openvrx_core::processes::is_ignored;
use tokio::signal::unix::{signal, SignalKind};

/// Call `close` every time that happens.  From now on these signals don't end
/// the process by themselves: closing the windows does, and it gives SteamVR
/// its place back.
pub fn when_told_to_end(close: impl Fn() + Send + 'static) {
    let listen = move || -> std::io::Result<()> {
        let events = tokio::runtime::Builder::new_current_thread().enable_io().build()?;
        events.block_on(async {
            let mut terminate = signal(SignalKind::terminate())?;
            let mut interrupt = signal(SignalKind::interrupt())?;
            // Started to outlive its terminal, as with `nohup`.
            let mut hangup = if is_ignored(libc::SIGHUP) { None } else { Some(signal(SignalKind::hangup())?) };
            loop {
                let hung_up = async {
                    match hangup.as_mut() {
                        Some(hangup) => hangup.recv().await,
                        None => std::future::pending().await,
                    }
                };
                let name = tokio::select! {
                    _ = terminate.recv() => "SIGTERM",
                    _ = interrupt.recv() => "SIGINT",
                    _ = hung_up => "SIGHUP",
                };
                tracing::info!("{name} came: OpenVRX closes");
                close();
            }
        })
    };
    let run = std::thread::Builder::new().name("signals".into()).spawn(move || {
        if let Err(error) = listen() {
            tracing::warn!(%error, "signals can't be noticed, so they end OpenVRX without a farewell");
        }
    });
    if let Err(error) = run {
        tracing::warn!(%error, "signals can't be noticed, so they end OpenVRX without a farewell");
    }
}
