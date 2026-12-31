//! Processes on macOS, through the system's library for them (`libproc.h`).

use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long to wait before looking again whether a process has ended.
const PAUSE: Duration = Duration::from_millis(2);

/// The numbers of all processes.
pub fn ids() -> Option<Vec<u32>> {
    let mut ids: Vec<libc::pid_t> = vec![0; 1024];
    loop {
        let bytes = libc::c_int::try_from(ids.len() * size_of::<libc::pid_t>()).ok()?;
        // SAFETY: the array has `bytes` bytes and outlives the call.
        let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), bytes) };
        let count = usize::try_from(count).ok().filter(|count| *count > 0)?;
        if count < ids.len() {
            ids.truncate(count);
            return Some(ids.into_iter().filter_map(|id| u32::try_from(id).ok()).collect());
        }
        // There may be more than had room.
        ids.resize(ids.len() * 2, 0);
    }
}

/// Full path of the program that a process runs.  `None` when it has ended, or
/// when its file is gone.
pub fn program_of(id: u32) -> Option<PathBuf> {
    let id = libc::c_int::try_from(id).ok().filter(|id| *id != 0)?;
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as long as said and outlives the call.
    let length = unsafe { libc::proc_pidpath(id, path.as_mut_ptr().cast(), path.len() as u32) };
    path.truncate(usize::try_from(length).ok().filter(|length| *length > 0)?);
    Some(std::ffi::OsString::from_vec(path).into())
}

/// What the system says about a process.  `None` when it has ended, even if
/// nobody has noticed that yet, and for most processes of other users.
fn about(id: u32) -> Option<libc::proc_bsdinfo> {
    let id = libc::c_int::try_from(id).ok().filter(|id| *id != 0)?;
    // SAFETY: a structure of numbers, for which zero is a valid value.
    let mut about: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the structure is as large as said and outlives the call.
    let written = unsafe { libc::proc_pidinfo(id, libc::PROC_PIDTBSDINFO, 0, (&raw mut about).cast(), size) };
    (written == size && about.pbi_status != libc::SZOMB).then_some(about)
}

/// The process that started this one.  `None` as for [`Process::open`].
pub fn parent_of(id: u32) -> Option<u32> {
    about(id).map(|about| about.pbi_ppid)
}

/// One process.  macOS has nothing to hold on to that means the same process
/// for ever, but a number together with the time of the start does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    id: u32,
    started: u64,
}

impl Process {
    /// The process with this number.  `None` when there is none, and when it
    /// belongs to another user.
    pub fn open(id: u32) -> Option<Self> {
        let about = about(id)?;
        Some(Self { id, started: about.pbi_start_tvsec * 1_000_000 + about.pbi_start_tvusec })
    }

    /// Its number.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// When it was started, in microseconds since 1970.
    pub fn started(&self) -> u64 {
        self.started
    }

    /// Whether it has ended.
    pub fn has_ended(&self) -> bool {
        Self::open(self.id) != Some(*self)
    }

    /// Whether it ends within this time, which this waits for.
    pub fn ends_within(&self, time: Duration) -> bool {
        let began = Instant::now();
        while !self.has_ended() {
            let Some(left) = time.checked_sub(began.elapsed()).filter(|left| !left.is_zero()) else { return false };
            std::thread::sleep(left.min(PAUSE));
        }
        true
    }

    /// Its program; `None` once it has ended.
    pub fn program(&self) -> Option<PathBuf> {
        program_of(self.id).filter(|_| !self.has_ended())
    }

    /// Send it a signal.  The error is `ESRCH` once it has ended.
    ///
    /// Between the look and the signal it could end and another process get
    /// its number.  macOS gives numbers out in turn, so that takes a round
    /// through all of them in some microseconds.
    pub fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        if self.has_ended() {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        // SAFETY: a plain call; the number fits, or it wouldn't have been found.
        if unsafe { libc::kill(self.id as libc::pid_t, signal) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_known_until_its_end() {
        let me = Process::open(std::process::id()).unwrap();
        assert_eq!((me.id(), me.has_ended()), (std::process::id(), false));
        assert_eq!(parent_of(me.id()), Some(std::os::unix::process::parent_id()));
        assert!(me.program().is_some());
        let mut child = std::process::Command::new("sleep").arg("20").spawn().unwrap();
        let process = Process::open(child.id()).unwrap();
        assert!(process.started() >= me.started() && !process.ends_within(Duration::from_millis(20)));
        process.signal(libc::SIGKILL).unwrap();
        assert!(process.ends_within(Duration::from_secs(5)), "also before anybody has asked for its end");
        child.wait().unwrap();
        assert_eq!((process.program(), Process::open(child.id())), (None, None));
        assert_eq!(process.signal(libc::SIGKILL).unwrap_err().raw_os_error(), Some(libc::ESRCH));
        assert!(Process::open(0).is_none());
    }
}
