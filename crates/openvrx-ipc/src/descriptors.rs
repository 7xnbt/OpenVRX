//! Hands textures and fences to programs on Linux.
//!
//! Windows can put a handle into another process, and a number in a message
//! is all that program needs.  On Linux the number of a file descriptor means
//! nothing to anybody else; only the kernel can pass one on, beside data on a
//! socket.  The messages go through readers and writers that know nothing of
//! that, so there is a second socket beside theirs:
//!
//! 1. The runtime [offers](Offers::offer) a descriptor to one program, and
//!    writes the number it gets for it into its answer, as a [`RemoteHandle`].
//! 2. The program [fetches](fetch) the descriptor with that number, once.
//!
//! Numbers are random and only good for the process they were made for, which
//! the kernel vouches for.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::session::RemoteHandle;

/// How long the runtime waits for a program that has connected.  It asks right
/// away, and everybody else waits meanwhile.
const PATIENCE: Duration = Duration::from_millis(200);
/// Answer with a descriptor.
const HERE: u8 = 1;
/// Answer without one.
const NO_SUCH_OFFER: u8 = 0;

/// The socket for descriptors beside the one for messages.
fn beside(endpoint: &Path) -> PathBuf {
    let mut path = endpoint.as_os_str().to_owned();
    path.push(".handles");
    path.into()
}

struct Offer {
    /// Process it is for.
    to: u32,
    descriptor: OwnedFd,
}

#[derive(Default)]
struct Shared {
    offers: Mutex<HashMap<u64, Offer>>,
    ending: AtomicBool,
}

impl Shared {
    fn offers(&self) -> MutexGuard<'_, HashMap<u64, Offer>> {
        self.offers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer one program.
    fn answer(&self, mut stream: UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let from = process_behind(&stream)?;
        let mut number = [0; 8];
        stream.read_exact(&mut number)?;
        let number = u64::from_le_bytes(number);
        let offer = {
            let mut offers = self.offers();
            // Somebody else's stays: a wrong guess takes nothing away.
            offers.get(&number).is_some_and(|offer| offer.to == from).then(|| offers.remove(&number)).flatten()
        };
        match offer {
            Some(offer) => send(&stream, &offer.descriptor),
            None => {
                tracing::warn!(pid = from, "a program asked for a texture or fence that isn't there for it");
                stream.write_all(&[NO_SUCH_OFFER])
            }
        }
    }
}

/// The runtime's side: descriptors that wait to be fetched.
pub struct Offers {
    shared: Arc<Shared>,
    path: PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl Offers {
    /// Open the socket beside `endpoint`, which this process must have claimed
    /// already with a [`crate::transport::Listener`]: whatever is there was
    /// left behind.
    pub fn open(endpoint: &Path) -> io::Result<Self> {
        let path = beside(endpoint);
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let shared = Arc::new(Shared::default());
        let thread = std::thread::Builder::new().name("handles".into()).spawn({
            let shared = Arc::clone(&shared);
            move || serve(&listener, &shared)
        })?;
        Ok(Self { shared, path, thread: Some(thread) })
    }

    /// Keep `descriptor` for the process `to` until it fetches it, or until
    /// [`Offers::withdraw`].
    pub fn offer(&self, to: u32, descriptor: OwnedFd) -> io::Result<RemoteHandle> {
        let mut offers = self.shared.offers();
        loop {
            let number = random()?;
            // 0 stands for no handle.
            if number != 0 && !offers.contains_key(&number) {
                offers.insert(number, Offer { to, descriptor });
                return Ok(RemoteHandle { pid: std::process::id(), handle: number });
            }
        }
    }

    /// The process `to` is gone, or has no session any more.
    pub fn withdraw(&self, to: u32) {
        self.shared.offers().retain(|_, offer| offer.to != to);
    }

    /// How many wait to be fetched.
    pub fn waiting(&self) -> usize {
        self.shared.offers().len()
    }
}

impl Drop for Offers {
    fn drop(&mut self) {
        self.shared.ending.store(true, Ordering::Release);
        // Wakes the thread.  Should that fail, it ends with the process.
        let woken = UnixStream::connect(&self.path).is_ok();
        if let (true, Some(thread)) = (woken, self.thread.take()) {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve(listener: &UnixListener, shared: &Shared) {
    loop {
        let stream = listener.accept();
        if shared.ending.load(Ordering::Acquire) {
            return;
        }
        match stream {
            Ok((stream, _)) => {
                if let Err(error) = shared.answer(stream) {
                    tracing::warn!(%error, "a program could not be given a texture or fence");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "cannot listen for programs that fetch textures");
                // Too many open files, for example: that may pass.
                std::thread::sleep(PATIENCE);
            }
        }
    }
}

/// The program's side: fetch what the runtime behind `endpoint` offered as
/// `remote`.
pub fn fetch(endpoint: &Path, remote: RemoteHandle, timeout: Duration) -> io::Result<OwnedFd> {
    if remote.handle == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the runtime sent an empty handle"));
    }
    let mut stream = UnixStream::connect(beside(endpoint))?;
    // Zero would mean forever.
    let timeout = Some(timeout.max(Duration::from_millis(1)));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    stream.write_all(&remote.handle.to_le_bytes())?;
    receive(&stream)
}

/// Process id of whoever connected, from the kernel.
fn process_behind(stream: &UnixStream) -> io::Result<u32> {
    let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: an open socket, and a structure as large as the call is told.
    let read = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &mut size) };
    if read != 0 {
        return Err(io::Error::last_os_error());
    }
    // 0 is a process that can't be seen from here, such as one in a container
    // that shares nothing with the runtime.
    u32::try_from(who.pid).ok().filter(|pid| *pid != 0).ok_or_else(|| io::Error::other("the program's process is not known here"))
}

fn random() -> io::Result<u64> {
    let mut number = [0u8; 8];
    // SAFETY: the buffer has the length that is passed.  So few bytes always
    // come at once.
    let read = unsafe { libc::getrandom(number.as_mut_ptr().cast(), number.len(), 0) };
    if read != number.len() as isize {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from_ne_bytes(number))
}

/// Room for one descriptor beside the data, aligned as the kernel wants it.
#[repr(C, align(8))]
struct Beside([u8; 64]);

/// Bytes a control message with one descriptor takes.
fn space() -> usize {
    // SAFETY: only computes a size.
    unsafe { libc::CMSG_SPACE(size_of::<libc::c_int>() as u32) as usize }
}

fn send(stream: &UnixStream, descriptor: &OwnedFd) -> io::Result<()> {
    let mut data = [HERE];
    let mut part = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: 1 };
    let mut beside = Beside([0; 64]);
    // SAFETY: a structure of numbers and pointers, for which zero is valid;
    // everything it points to outlives the call.
    unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = beside.0.as_mut_ptr().cast();
        message.msg_controllen = space();
        let head = libc::CMSG_FIRSTHDR(&message);
        (*head).cmsg_level = libc::SOL_SOCKET;
        (*head).cmsg_type = libc::SCM_RIGHTS;
        (*head).cmsg_len = libc::CMSG_LEN(size_of::<libc::c_int>() as u32) as usize;
        libc::CMSG_DATA(head).cast::<libc::c_int>().write_unaligned(descriptor.as_raw_fd());
        loop {
            // A program that has closed its end must not end the runtime.
            if libc::sendmsg(stream.as_raw_fd(), &message, libc::MSG_NOSIGNAL) == 1 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

fn receive(stream: &UnixStream) -> io::Result<OwnedFd> {
    let mut data = [NO_SUCH_OFFER];
    let mut part = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: 1 };
    let mut beside = Beside([0; 64]);
    // SAFETY: as in `send`.  The descriptor that comes is new in this process
    // and gets one owner.
    let (read, descriptor) = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = beside.0.as_mut_ptr().cast();
        // Exactly one: the kernel closes what has no room.
        message.msg_controllen = space();
        let read = loop {
            // Programs that this one starts must not inherit it.
            let read = libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
            if read >= 0 {
                break read;
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => {}
                io::ErrorKind::WouldBlock => return Err(io::ErrorKind::TimedOut.into()),
                _ => return Err(error),
            }
        };
        let head = libc::CMSG_FIRSTHDR(&message);
        let one = libc::CMSG_LEN(size_of::<libc::c_int>() as u32) as usize;
        let is_descriptor =
            !head.is_null() && (*head).cmsg_level == libc::SOL_SOCKET && (*head).cmsg_type == libc::SCM_RIGHTS && (*head).cmsg_len >= one;
        let descriptor = is_descriptor.then(|| OwnedFd::from_raw_fd(libc::CMSG_DATA(head).cast::<libc::c_int>().read_unaligned()));
        (read, descriptor)
    };
    match (read, data[0], descriptor) {
        (1, HERE, Some(descriptor)) => Ok(descriptor),
        (0, ..) => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the runtime closed the connection")),
        (_, HERE, None) => Err(io::Error::other("the texture or fence got lost on the way: this program may have too many files open")),
        _ => Err(io::Error::new(io::ErrorKind::NotFound, "the runtime has no such texture or fence for this program")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Seek;

    use super::*;

    const SOON: Duration = Duration::from_secs(5);

    /// A socket of its own for a test.
    fn endpoint(what: &str) -> PathBuf {
        std::env::temp_dir().join(format!("openvrx-{what}-{}.sock", std::process::id()))
    }

    fn file_with(what: &str, text: &str) -> OwnedFd {
        let path = std::env::temp_dir().join(format!("openvrx-{what}-{}.txt", std::process::id()));
        let mut file = File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.rewind().unwrap();
        file.into()
    }

    #[test]
    fn what_is_offered_can_be_fetched_once() {
        let endpoint = endpoint("once");
        let offers = Offers::open(&endpoint).unwrap();
        let remote = offers.offer(std::process::id(), file_with("once", "a picture")).unwrap();
        let mut text = String::new();
        File::from(fetch(&endpoint, remote, SOON).unwrap()).read_to_string(&mut text).unwrap();
        assert_eq!(text, "a picture");
        assert_eq!(fetch(&endpoint, remote, SOON).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(offers.waiting(), 0);
        drop(offers);
        assert!(!beside(&endpoint).exists());
        assert!(fetch(&endpoint, remote, SOON).is_err(), "the runtime has ended");
    }

    #[test]
    fn nobody_gets_what_is_meant_for_somebody_else() {
        let endpoint = endpoint("else");
        let offers = Offers::open(&endpoint).unwrap();
        let remote = offers.offer(std::process::id() + 1, file_with("else", "")).unwrap();
        assert_eq!(fetch(&endpoint, remote, SOON).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(offers.waiting(), 1, "it is still there for the right one");
        offers.withdraw(std::process::id() + 1);
        assert_eq!(offers.waiting(), 0);
    }

    #[test]
    fn a_program_that_asks_for_nothing_holds_nobody_up_for_long() {
        let endpoint = endpoint("silent");
        let offers = Offers::open(&endpoint).unwrap();
        let _silent = UnixStream::connect(beside(&endpoint)).unwrap();
        let gone = UnixStream::connect(beside(&endpoint)).unwrap();
        drop(gone);
        let remote = offers.offer(std::process::id(), file_with("silent", "")).unwrap();
        assert!(fetch(&endpoint, remote, SOON).is_ok());
    }

    #[test]
    fn many_can_be_fetched_at_the_same_time() {
        let endpoint = endpoint("many");
        let offers = Offers::open(&endpoint).unwrap();
        let remotes: Vec<_> = (0..40).map(|n| (n, offers.offer(std::process::id(), file_with(&format!("many-{n}"), &n.to_string())).unwrap())).collect();
        std::thread::scope(|scope| {
            for (n, remote) in remotes {
                let endpoint = &endpoint;
                scope.spawn(move || {
                    let mut text = String::new();
                    File::from(fetch(endpoint, remote, SOON).unwrap()).read_to_string(&mut text).unwrap();
                    assert_eq!(text, n.to_string());
                });
            }
        });
        assert_eq!(offers.waiting(), 0);
    }
}
