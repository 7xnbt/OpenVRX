//! One OpenVRX at a time: the first has a file locked, and a second start
//! calls it through a socket.  Both are in OpenVRX's own folder.

use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a second start tries to reach the first, which may be about to
/// listen, or about to end.
const REACH: Duration = Duration::from_secs(2);

/// The locked file and the socket.  Once this is dropped, OpenVRX can be
/// started again.
pub struct SingleInstance {
    /// Locked while it is open.  `None` when it can't be used here.
    lock: Option<std::fs::File>,
    socket: PathBuf,
    calls: Option<UnixListener>,
    listener: Option<Listener>,
}

/// The thread that waits for calls, and what ends it.
struct Listener {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl SingleInstance {
    /// `Some` for the first instance; `None` when another instance runs (it
    /// has been asked to come to the front).
    pub fn acquire() -> Option<SingleInstance> {
        Self::in_folder(&openvrx_core::logging::runtime_dir())
    }

    fn in_folder(folder: &Path) -> Option<SingleInstance> {
        let socket = folder.join("app.sock");
        let since = Instant::now();
        loop {
            match lock(folder) {
                Ok(Some(lock)) => {
                    // One that crashed has left its socket behind.
                    let _ = std::fs::remove_file(&socket);
                    let calls = UnixListener::bind(&socket)
                        .inspect_err(|error| tracing::error!(%error, "a second start won't bring this window to the front"))
                        .ok();
                    return Some(SingleInstance { lock: Some(lock), socket, calls, listener: None });
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, "it can't be told whether OpenVRX runs already; continuing without that");
                    return Some(SingleInstance { lock: None, socket, calls: None, listener: None });
                }
            }
            // Being connected to is the call.
            match UnixStream::connect(&socket) {
                Ok(_) => return None,
                Err(error) if since.elapsed() > REACH => {
                    tracing::warn!(%error, "OpenVRX runs already, but it can't be asked to come to the front");
                    return None;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// Run `on_activate` whenever a second instance asks us to show up.
    pub fn listen(&mut self, on_activate: impl Fn() + Send + 'static) {
        let Some(calls) = self.calls.take() else { return };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let spawned = std::thread::Builder::new().name("openvrx-activate".into()).spawn(move || {
            for call in calls.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                match call {
                    Ok(_) => on_activate(),
                    Err(error) => {
                        tracing::warn!(%error, "a second start couldn't be answered");
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        });
        match spawned {
            Ok(thread) => self.listener = Some(Listener { stop, thread }),
            Err(error) => tracing::error!(%error, "a second start won't bring this window to the front"),
        }
    }
}

/// Lock the file; `None` while another process has it locked.
fn lock(folder: &Path) -> io::Result<Option<std::fs::File>> {
    std::fs::create_dir_all(folder)?;
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(folder.join("app.lock"))?;
    // SAFETY: a descriptor that is open.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        return Ok(None);
    }
    Err(error)
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.stop.store(true, Ordering::SeqCst);
            // It waits for a call.
            match UnixStream::connect(&self.socket) {
                Ok(_) => {
                    if listener.thread.join().is_err() {
                        tracing::error!("bringing the window to the front had failed");
                    }
                }
                // Somebody removed the socket.  The thread ends with the process.
                Err(error) => tracing::debug!(%error, "the thread for second starts can't be ended"),
            }
        }
        if self.lock.is_some() {
            // Before the lock is given up: the next one makes its own.
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn openvrx_can_be_started_again_as_soon_as_the_first_one_lets_go() {
        let folder = std::env::temp_dir().join(format!("openvrx-instance-{}", std::process::id()));
        let acquire = || SingleInstance::in_folder(&folder);
        let calls = [(); 2].map(|()| mpsc::channel());
        let wait = Duration::from_secs(5);

        let mut first = acquire().expect("nobody else has the folder");
        assert!(acquire().is_none(), "one is enough, also before it listens");
        let call = calls[0].0.clone();
        first.listen(move || call.send(()).unwrap());
        calls[0].1.recv_timeout(wait).expect("the first one comes to the front");

        drop(first);
        let mut second = acquire().expect("the first one has let go");
        let call = calls[1].0.clone();
        second.listen(move || call.send(()).unwrap());
        for _ in 0..5 {
            assert!(acquire().is_none());
            calls[1].1.recv_timeout(wait).expect("the call reaches the one with the window");
        }
        assert!(calls[0].1.try_recv().is_err());
        drop(second);

        // What one that was killed leaves behind keeps nobody from starting.
        std::fs::write(folder.join("app.sock"), "").unwrap();
        assert!(acquire().is_some());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_used_keeps_nobody_from_starting() {
        assert!(SingleInstance::in_folder(Path::new("/proc/no/such/folder")).is_some());
    }
}
