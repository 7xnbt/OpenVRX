//! Locks and marks on Linux and macOS: locks of the kernel on files where the
//! shared memory is (`openvrx_ipc::shared::folder`), on Linux `/dev/shm`.  It
//! lets go of them when their process ends, however that happens.  The files
//! are empty and stay: removing one that somebody is just opening would give
//! two processes the same lock.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use openvrx_ipc::shared::folder;

/// How long to wait before asking for a lock again.
const PAUSE: Duration = Duration::from_millis(5);

/// Held until dropped.
pub struct Locked {
    _file: File,
}

/// Wait for the lock named `name` (of this user), at most `longest`.
pub fn lock(name: &str, longest: Duration) -> io::Result<Locked> {
    let file = open(&path_of(name), true)?;
    let end = Instant::now() + longest;
    while !take(&file, libc::F_WRLCK)? {
        if Instant::now() >= end {
            return Err(io::Error::new(ErrorKind::TimedOut, format!("another part of OpenVRX holds {name}")));
        }
        std::thread::sleep(PAUSE);
    }
    Ok(Locked { _file: file })
}

/// Seen by other processes until it is dropped or its process ends, however
/// that happens.
pub struct Mark {
    _file: File,
}

impl Mark {
    /// Set the mark named `name` (of this user).
    pub fn set(name: &str) -> io::Result<Self> {
        let file = open(&path_of(name), true)?;
        // Shared with all others who set it; nobody ever locks it alone.
        if !take(&file, libc::F_RDLCK)? {
            return Err(io::Error::new(ErrorKind::WouldBlock, format!("somebody else has locked {name}")));
        }
        Ok(Self { _file: file })
    }

    /// Whether some process has set it.
    pub fn is_set(name: &str) -> bool {
        let is_locked = || {
            let mut whole = whole_file(libc::F_WRLCK);
            // This only asks who would be in the way, and takes nothing.
            control(&open(&path_of(name), false)?, libc::F_OFD_GETLK, &mut whole)?;
            Ok(whole.l_type != libc::F_UNLCK as libc::c_short)
        };
        is_locked().unwrap_or_else(|error: io::Error| {
            if error.kind() != ErrorKind::NotFound {
                tracing::debug!(name, %error, "whether a mark is set can't be told");
            }
            false
        })
    }
}

/// The file for a name.  Names are written as Windows wants them
/// (`Local\\OpenVRX-compat`).  Each user has names of their own.
fn path_of(name: &str) -> PathBuf {
    let name: String = name.trim_start_matches("Local\\").chars().map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c }).collect();
    folder().join(format!("{name}.{}", user()))
}

fn user() -> u32 {
    // SAFETY: the call has no arguments and can't fail.
    unsafe { libc::geteuid() }
}

/// Open a file of this user.  Anybody can put files into the folder.
fn open(path: &Path, create: bool) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).create(create).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    if file.metadata()?.uid() != user() {
        return Err(io::Error::new(ErrorKind::PermissionDenied, format!("{} belongs to another user", path.display())));
    }
    Ok(file)
}

/// The kinds of locks are longer numbers on Linux than on macOS.
fn whole_file(kind: impl Into<libc::c_int>) -> libc::flock {
    // SAFETY: a structure of numbers, for which zero is "from the start to
    // the end".
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = kind.into() as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    lock
}

/// Lock the file for this opening of it.  Returns whether that worked.
fn take(file: &File, kind: impl Into<libc::c_int>) -> io::Result<bool> {
    match control(file, libc::F_OFD_SETLK, &mut whole_file(kind)) {
        Ok(()) => Ok(true),
        Err(error) if matches!(error.raw_os_error(), Some(libc::EAGAIN | libc::EACCES)) => Ok(false),
        Err(error) => Err(error),
    }
}

fn control(file: &File, command: libc::c_int, lock: &mut libc::flock) -> io::Result<()> {
    // SAFETY: the file is open, and these commands take a `flock`.
    if unsafe { libc::fcntl(file.as_raw_fd(), command, lock as *mut libc::flock) } == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }
}
