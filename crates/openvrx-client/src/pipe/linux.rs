//! A blocking Unix socket with deadlines.
//!
//! The socket itself never blocks.  All waiting is done with `poll`, which can
//! be given up after a while: a program must not hang because the runtime does.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// The client's end of the runtime's socket.
#[derive(Debug)]
pub struct Pipe {
    socket: OwnedFd,
}

/// The time left in the units of `poll`, rounded up so that it doesn't return
/// just before the deadline again and again.
fn left(deadline: Instant) -> libc::c_int {
    deadline.saturating_duration_since(Instant::now()).as_nanos().div_ceil(1_000_000).min(libc::c_int::MAX as u128) as libc::c_int
}

/// The address of a socket in the file system, and its length.
fn address(path: &Path) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: a structure of numbers, for which zero is a fine start.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // One byte has to stay zero, which ends the path.
    if bytes.is_empty() || bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is no path for a socket", path.display())));
    }
    for (to, from) in address.sun_path.iter_mut().zip(bytes) {
        *to = *from as libc::c_char;
    }
    Ok((address, size_of::<libc::sockaddr_un>() as libc::socklen_t))
}

impl Pipe {
    /// Connect to the socket at the path `name`.  Fails at once when nobody
    /// listens there, and waits until `deadline` when too many others are
    /// waiting already.
    pub fn connect(name: &str, deadline: Instant) -> io::Result<Self> {
        let (address, length) = address(Path::new(name))?;
        // SAFETY: plain call; the new descriptor gets one owner.
        let socket = unsafe {
            let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0);
            if socket < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(socket)
        };
        loop {
            // SAFETY: an open socket, and an address as long as the call is told.
            if unsafe { libc::connect(socket.as_raw_fd(), (&raw const address).cast(), length) } == 0 {
                return Ok(Self { socket });
            }
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                // Nobody listens at a file that a runtime left behind.
                Some(libc::ECONNREFUSED) => return Err(io::Error::new(io::ErrorKind::NotFound, error)),
                Some(libc::EINTR) => {}
                Some(libc::EAGAIN) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Some(libc::EAGAIN) => return Err(io::ErrorKind::TimedOut.into()),
                _ => return Err(error),
            }
        }
    }

    /// Process id of the server, 0 when it can't be seen from here, as from
    /// inside some containers.
    pub fn server_pid(&self) -> io::Result<u32> {
        let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut size = size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: an open socket, and a structure as large as the call is told.
        match unsafe { libc::getsockopt(self.socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &mut size) } {
            0 => Ok(who.pid as u32),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Repeat `transfer`, which moves some bytes or says that it can't now,
    /// until it has moved some.  Before each new attempt this waits for `event`.
    fn transfer(&self, event: libc::c_short, deadline: Instant, mut transfer: impl FnMut(libc::c_int) -> isize) -> io::Result<usize> {
        loop {
            let moved = transfer(self.socket.as_raw_fd());
            if moved >= 0 {
                return Ok(moved as usize);
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => {}
                _ => return Err(error),
            }
            let left = left(deadline);
            if left == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut poll = libc::pollfd { fd: self.socket.as_raw_fd(), events: event, revents: 0 };
            // Why it returned doesn't matter: the next attempt tells.
            // SAFETY: one structure that outlives the call.
            unsafe { libc::poll(&mut poll, 1, left) };
        }
    }

    /// Read what there is, at least one byte.  Returns 0 when the server
    /// closed the connection.
    pub fn read(&self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        // SAFETY: the buffer has the length that is passed and outlives the call.
        let result = self.transfer(libc::POLLIN, deadline, |socket| unsafe { libc::recv(socket, buffer.as_mut_ptr().cast(), buffer.len(), 0) });
        match result {
            // It ended without having read everything from here.
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(0),
            other => other,
        }
    }

    /// Write all of `data`.
    pub fn write_all(&self, mut data: &[u8], deadline: Instant) -> io::Result<()> {
        while !data.is_empty() {
            let written = self.transfer(libc::POLLOUT, deadline, |socket| {
                // Without the flag the signal SIGPIPE would end the program
                // when the runtime has gone.
                // SAFETY: the data has the length that is passed and outlives
                // the call.
                unsafe { libc::send(socket, data.as_ptr().cast(), data.len(), libc::MSG_NOSIGNAL) }
            })?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[written..];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn socket(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("openvrx-pipe-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn without_a_runtime_it_fails_at_once() {
        let path = socket("none");
        let find = || Pipe::connect(path.to_str().unwrap(), soon()).unwrap_err().kind();
        let started = Instant::now();
        assert_eq!(find(), io::ErrorKind::NotFound);
        // The file stays when a runtime crashes.
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        assert_eq!(find(), io::ErrorKind::NotFound);
        assert!(started.elapsed() < Duration::from_secs(1));
        std::fs::remove_file(path).unwrap();
        let long = format!("/tmp/{}", "x".repeat(200));
        assert_eq!(Pipe::connect(&long, soon()).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_runtime_that_does_not_answer_is_given_up() {
        let path = socket("mute");
        let listener = UnixListener::bind(&path).unwrap();
        let pipe = Pipe::connect(path.to_str().unwrap(), soon()).unwrap();
        assert_eq!(pipe.server_pid().unwrap(), std::process::id());
        let started = Instant::now();
        let deadline = started + Duration::from_millis(100);
        assert_eq!(pipe.read(&mut [0; 16], deadline).unwrap_err().kind(), io::ErrorKind::TimedOut);
        // More than the socket takes while nobody reads.
        let much = vec![7; 8 << 20];
        let deadline = Instant::now() + Duration::from_millis(100);
        assert_eq!(pipe.write_all(&much, deadline).unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!((200..2000).contains(&started.elapsed().as_millis()), "{:?}", started.elapsed());
        drop(listener);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn what_is_said_arrives_and_the_end_is_noticed() {
        let path = socket("talk");
        let listener = UnixListener::bind(&path).unwrap();
        let pipe = Pipe::connect(path.to_str().unwrap(), soon()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let much: Vec<u8> = (0..3_000_000u32).map(|n| n as u8).collect();
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut read = vec![0; much.len()];
                server.read_exact(&mut read).unwrap();
                server.write_all(b"done").unwrap();
                (read, server)
            });
            pipe.write_all(&much, soon()).unwrap();
            let mut answer = [0; 16];
            assert_eq!(pipe.read(&mut answer, soon()).unwrap(), 4);
            assert_eq!(&answer[..4], b"done");
            let (read, server) = reader.join().unwrap();
            assert!(read == much);
            // It ends without having read this.
            pipe.write_all(b"more", soon()).unwrap();
            drop(server);
        });
        assert_eq!(pipe.read(&mut [0; 16], soon()).unwrap(), 0);
        // And no signal ends this program.
        assert_eq!(pipe.write_all(b"hello?", soon()).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        std::fs::remove_file(path).unwrap();
    }
}
