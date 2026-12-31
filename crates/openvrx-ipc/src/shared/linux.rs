//! Named shared memory and events on Linux and macOS.
//!
//! They keep the rules that Windows has for such names, because the rest of
//! OpenVRX relies on them: a name is there as long as anybody uses it, and
//! gone with its last user, also when that one crashed.  Files in `/dev/shm`
//! would stay.  So everybody who uses one holds a shared lock on it, which
//! the kernel lets go of at the end of a process, however it ends.  Whoever
//! gets the lock alone is the only user: on leaving the file is removed, and
//! on creating one that is still there was left behind by a crash.  Names that
//! nobody will ever use again are removed when the next runtime starts.
//!
//! macOS has no `/dev/shm`, and its named shared memory can neither be listed
//! nor locked.  Ordinary files in a folder that only this user can open do the
//! same there; the system writes them to the disk now and then.

use std::fs::{File, OpenOptions};
use std::io;
use std::marker::PhantomData;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::{Shareable, LAYOUT_VERSION, MAGIC};

/// Where the kernel keeps shared memory.
#[cfg(target_os = "linux")]
pub fn folder() -> &'static Path {
    Path::new("/dev/shm")
}

/// The folder for files of this user that macOS makes at sign-in and keeps
/// private.  It is asked for by its number and not taken from `TMPDIR`, so
/// that it is the same one for every program.
#[cfg(target_os = "macos")]
pub fn folder() -> &'static Path {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FOLDER.get_or_init(|| {
        let mut path = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: the buffer is as long as said and outlives the call, which
        // ends the text with a zero.
        let length = unsafe { libc::confstr(libc::_CS_DARWIN_USER_CACHE_DIR, path.as_mut_ptr().cast(), path.len()) };
        // The length counts the zero.  0 means an error, which there never
        // was; `/tmp` does too, as files of other users are refused.
        if length < 2 || length > path.len() {
            return PathBuf::from("/tmp");
        }
        path.truncate(length - 1);
        PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(path))
    })
}

/// What the names of all files here start with.
const OURS: &str = "OpenVRX.";
/// How long to wait for whoever comes to a name or leaves it, which takes them
/// far less than a millisecond unless they were stopped just then.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long to wait before looking again.
const PAUSE: Duration = Duration::from_micros(200);

/// The file for a name.  Names are written as Windows wants them
/// (`Local\OpenVRX.runtime`).  Each user has names of their own, as with
/// `Local` on Windows.
fn path_of(name: &str) -> PathBuf {
    let name: String = name.trim_start_matches("Local\\").chars().map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c }).collect();
    folder().join(name + &of_this_user())
}

/// What the names of this user's files end with.
fn of_this_user() -> String {
    // SAFETY: the call has no arguments and can't fail.
    format!(".{}", unsafe { libc::geteuid() })
}

/// Lock the whole file for this opening of it.  Returns whether that worked.
fn lock(file: &File, how: libc::c_int) -> io::Result<bool> {
    loop {
        // SAFETY: the descriptor is open as long as `file` is borrowed.
        if unsafe { libc::flock(file.as_raw_fd(), how) } == 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::Interrupted => {}
            io::ErrorKind::WouldBlock => return Ok(false),
            _ => return Err(error),
        }
    }
}

/// Open an ordinary file of this user.  Anybody can put anything into the
/// folder.
fn open_own(path: &Path, how: &mut OpenOptions) -> io::Result<File> {
    let with_path = |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", path.display()));
    // Opening a pipe would wait for its other end without `O_NONBLOCK`, which
    // means nothing for files.
    let file = how.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(with_path)?;
    let about = file.metadata().map_err(with_path)?;
    // SAFETY: the call has no arguments and can't fail.
    if about.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} belongs to another user", path.display())));
    }
    if !about.is_file() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} isn't an ordinary file", path.display())));
    }
    Ok(file)
}

/// Make a new file as large as that, with memory for all of it.  Without
/// that, the first use of what doesn't fit would end the process.
#[cfg(target_os = "linux")]
fn reserve(file: &File, size: usize) -> io::Result<()> {
    file.set_len(0)?;
    let size = libc::off_t::try_from(size).map_err(io::Error::other)?;
    loop {
        // SAFETY: the descriptor is open as long as `file` is borrowed.
        match unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, size) } {
            0 => return Ok(()),
            libc::EINTR => {}
            error => return Err(io::Error::from_raw_os_error(error)),
        }
    }
}

/// Make a new file as large as that, with room on the disk for all of it.
/// Without that, the first use of what doesn't fit would end the process.
#[cfg(target_os = "macos")]
fn reserve(file: &File, size: usize) -> io::Result<()> {
    file.set_len(0)?;
    let mut room = libc::fstore_t {
        fst_flags: libc::F_ALLOCATEALL,
        // From the end of the file, which is empty.
        fst_posmode: libc::F_PEOFPOSMODE,
        fst_offset: 0,
        fst_length: libc::off_t::try_from(size).map_err(io::Error::other)?,
        fst_bytesalloc: 0,
    };
    // SAFETY: the descriptor is open as long as `file` is borrowed, and the
    // structure is the one that this command takes.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &raw mut room) } == -1 {
        return Err(io::Error::last_os_error());
    }
    file.set_len(size as u64)
}

/// Held for the moment in which somebody comes to a name or leaves it.  A
/// lock can't be changed from alone to shared in one step, and whoever came
/// in between would take the name for left behind.
///
/// Its file goes with it, so that nothing stays when nobody uses OpenVRX.
struct Guard {
    path: PathBuf,
    file: File,
}

impl Guard {
    /// Wait for the others and take it.
    fn take() -> io::Result<Self> {
        Self::take_at(path_of("OpenVRX.names")).map_err(|error| match error.kind() {
            // Not the same as a name that isn't there.
            io::ErrorKind::NotFound => io::Error::other(format!("this system has no shared memory: {error}")),
            kind => io::Error::new(kind, format!("shared memory can't be used: {error}")),
        })
    }

    fn take_at(path: PathBuf) -> io::Result<Self> {
        let began = Instant::now();
        loop {
            let file = open_own(&path, OpenOptions::new().read(true).write(true).create(true).truncate(false))?;
            while !lock(&file, libc::LOCK_EX | libc::LOCK_NB)? {
                if began.elapsed() > PATIENCE {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, format!("another program keeps {} locked", path.display())));
                }
                std::thread::sleep(PAUSE);
            }
            // Whoever had it before has removed the file, and somebody else
            // may have made a new one: then this lock says nothing.
            let own = file.metadata()?;
            if std::fs::symlink_metadata(&path).is_ok_and(|there| (there.dev(), there.ino()) == (own.dev(), own.ino())) {
                return Ok(Self { path, file });
            }
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Before the lock goes.  Only its holder removes the file, so this is
        // the locked one.  If it stays, the next one uses it.
        let _ = std::fs::remove_file(&self.path);
        // Closing the file isn't enough: a process that this one started in
        // the meantime may have it too, and would keep the lock.
        let _ = lock(&self.file, libc::LOCK_UN);
    }
}

/// Remove the names of this user that nobody uses any more, and return how
/// many there were.  A game that outlives the runtime and then ends without
/// tidying up leaves those of its session, which nobody would ask for again.
pub fn remove_left_behind() -> io::Result<usize> {
    let guard = Guard::take()?;
    let end = of_this_user();
    let mut removed = 0;
    for entry in std::fs::read_dir(folder())?.flatten() {
        let (name, path) = (entry.file_name(), entry.path());
        let is_ours = name.to_str().is_some_and(|name| name.starts_with(OURS) && name.ends_with(&end));
        if !is_ours || path == guard.path {
            continue;
        }
        // What can't be opened isn't this user's, whatever its name says.
        let Ok(file) = open_own(&path, OpenOptions::new().read(true)) else { continue };
        if lock(&file, libc::LOCK_EX | libc::LOCK_NB)? && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Memory that has a name, mapped into this process.
struct Mapped {
    file: File,
    path: PathBuf,
    at: NonNull<libc::c_void>,
    size: usize,
}

// SAFETY: plain memory that any thread may use; what is in it is accessed
// through atomics.
unsafe impl Send for Mapped {}
// SAFETY: as above.
unsafe impl Sync for Mapped {}

impl Mapped {
    /// The memory `name` of `size` bytes, and whether somebody used it before.
    /// New memory is all zero.
    fn create(name: &str, size: usize) -> io::Result<(Self, bool)> {
        let _guard = Guard::take()?;
        let path = path_of(name);
        let file = open_own(&path, OpenOptions::new().read(true).write(true).create(true).truncate(false))?;
        // Alone with it: it is new, or its users crashed.
        let alone = lock(&file, libc::LOCK_EX | libc::LOCK_NB)?;
        if alone {
            reserve(&file, size).map_err(|error| {
                // Nobody else has it.
                let _ = std::fs::remove_file(&path);
                io::Error::new(error.kind(), format!("there is no room for {size} bytes of shared memory in {} ({name}): {error}", folder().display()))
            })?;
        }
        lock(&file, libc::LOCK_SH)?;
        Ok((Self::map(file, path, size, true, name)?, !alone))
    }

    /// The memory `name` that somebody else created.
    fn open(name: &str, size: usize, writable: bool) -> io::Result<Self> {
        let _guard = Guard::take()?;
        let path = path_of(name);
        let file = open_own(&path, OpenOptions::new().read(true).write(writable))?;
        if lock(&file, libc::LOCK_EX | libc::LOCK_NB)? {
            // Nobody has it any more.  Only the file is still there.
            let _ = std::fs::remove_file(&path);
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("shared memory {name} was left behind by a program that is gone")));
        }
        lock(&file, libc::LOCK_SH)?;
        Self::map(file, path, size, writable, name)
    }

    fn map(file: File, path: PathBuf, size: usize, writable: bool, name: &str) -> io::Result<Self> {
        // Never look past the end of somebody else's smaller block: that
        // would end this process.
        if file.metadata()?.len() < size as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("shared memory {name} is too small")));
        }
        let access = if writable { libc::PROT_READ | libc::PROT_WRITE } else { libc::PROT_READ };
        // SAFETY: a new mapping of an open file that is large enough.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), size, access, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        if at == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let at = NonNull::new(at).ok_or_else(|| io::Error::other("the system mapped shared memory at zero"))?;
        Ok(Self { file, path, at, size })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: mapped in `map` with this size, and nobody uses it any more.
        unsafe { libc::munmap(self.at.as_ptr(), self.size) };
        // The last one removes the name.  Without the guard it stays, and is
        // found to be left behind.
        let Ok(_guard) = Guard::take() else { return };
        if lock(&self.file, libc::LOCK_EX | libc::LOCK_NB).unwrap_or(false) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// A block in named shared memory.
pub struct SharedBlock<T: Shareable> {
    memory: Mapped,
    name: String,
    _type: PhantomData<T>,
}

// SAFETY: the memory may be used by any thread; `T` is accessed through
// atomics.
unsafe impl<T: Shareable> Send for SharedBlock<T> {}
// SAFETY: as above.
unsafe impl<T: Shareable> Sync for SharedBlock<T> {}

impl<T: Shareable> SharedBlock<T> {
    /// Create the block `name`, filled with zeros.  Call
    /// [`SharedBlock::publish`] once it is set up.
    pub fn create(name: &str) -> io::Result<Self> {
        match Mapped::create(name, size_of::<T>())? {
            (memory, false) => Ok(Self::with(memory, name)),
            (_, true) => Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("shared memory {name} already exists"))),
        }
    }

    /// Create the block `name`, or take over and clear the one that is still
    /// there because a program that outlived the last runtime has it open.
    /// Only for names that a single process writes.
    pub fn create_or_take_over(name: &str) -> io::Result<Self> {
        let (memory, was_there) = Mapped::create(name, size_of::<T>())?;
        let block = Self::with(memory, name);
        if was_there {
            for i in 0..size_of::<T>() / 4 {
                // SAFETY: inside the block, which consists of words that may
                // have any value and are only accessed atomically.
                unsafe { block.memory.at.cast::<AtomicU32>().add(i).as_ref() }.store(0, Ordering::Relaxed);
            }
        }
        Ok(block)
    }

    /// Open the block `name` another process created.
    pub fn open(name: &str, writable: bool) -> io::Result<Self> {
        let block = Self::with(Mapped::open(name, size_of::<T>(), writable)?, name);
        let [magic, layout, size] = block.header().map(|w| w.load(Ordering::Acquire));
        if magic != MAGIC || layout != LAYOUT_VERSION || size as usize != size_of::<T>() {
            return Err(super::other_layout(name, layout, size, size_of::<T>()));
        }
        Ok(block)
    }

    fn with(memory: Mapped, name: &str) -> Self {
        Self { memory, name: name.to_owned(), _type: PhantomData }
    }

    /// Announce that the block is set up.
    pub fn publish(&self) {
        super::announce(self.header(), size_of::<T>());
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<T: Shareable> std::ops::Deref for SharedBlock<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: at least `size_of::<T>()` bytes, page aligned, and
        // `Shareable` types are valid for any content.
        unsafe { self.memory.at.cast::<T>().as_ref() }
    }
}

/// A named event that wakes one waiter per signal: a word in shared memory
/// that is 1 while a signal waits for somebody, with the kernel's futex to
/// sleep on.  Before version 14.4 macOS has no such thing for programs, so
/// whoever waits there looks at the word again and again.
pub struct NamedEvent {
    memory: Mapped,
    name: String,
}

impl NamedEvent {
    /// Create the event `name`, or open the one that is there.
    pub fn create(name: &str) -> io::Result<Self> {
        Ok(Self { memory: Mapped::create(&Self::file(name), size_of::<AtomicU32>())?.0, name: name.to_owned() })
    }

    /// Open the event `name` another process created.
    pub fn open(name: &str) -> io::Result<Self> {
        Ok(Self { memory: Mapped::open(&Self::file(name), size_of::<AtomicU32>(), true)?, name: name.to_owned() })
    }

    /// An event and a block may have the same name.
    fn file(name: &str) -> String {
        format!("{name}.event")
    }

    fn word(&self) -> &AtomicU32 {
        // SAFETY: the memory has room for it and is page aligned.
        unsafe { self.memory.at.cast::<AtomicU32>().as_ref() }
    }

    /// Wake a waiter (or the next one to come).
    pub fn set(&self) {
        if self.word().swap(1, Ordering::Release) == 0 {
            self.wake();
        }
    }

    /// Wait for the event.  Returns false when `timeout` passed first.
    pub fn wait(&self, timeout: Duration) -> bool {
        let began = Instant::now();
        loop {
            if self.word().swap(0, Ordering::Acquire) == 1 {
                return true;
            }
            let waited = began.elapsed();
            let Some(left) = timeout.checked_sub(waited).filter(|left| !left.is_zero()) else { return false };
            // Why it returned doesn't matter: the word says whether there was
            // a signal.
            self.sleep(left, waited);
        }
    }

    #[cfg(target_os = "linux")]
    fn wake(&self) {
        // SAFETY: the word is there until drop.  Without waiters the call
        // does nothing.
        unsafe { libc::syscall(libc::SYS_futex, self.word().as_ptr(), libc::FUTEX_WAKE, 1) };
    }

    /// Sleep while the word is 0, at most for `left`.
    #[cfg(target_os = "linux")]
    fn sleep(&self, left: Duration, _waited: Duration) {
        let left = libc::timespec { tv_sec: left.as_secs().min(i64::MAX as u64) as libc::time_t, tv_nsec: left.subsec_nanos().into() };
        // SAFETY: the word and the time outlive the call.
        unsafe { libc::syscall(libc::SYS_futex, self.word().as_ptr(), libc::FUTEX_WAIT, 0, &left as *const libc::timespec) };
    }

    /// Nothing to do: whoever waits looks by itself.
    #[cfg(target_os = "macos")]
    fn wake(&self) {}

    /// Sleep for a moment, at most for `left`: short at first, for signals
    /// that follow each other closely, and longer the longer it takes.
    #[cfg(target_os = "macos")]
    fn sleep(&self, left: Duration, waited: Duration) {
        let pause = (waited / 8).clamp(Duration::from_micros(100), Duration::from_millis(4));
        std::thread::sleep(pause.min(left));
    }

    /// The same for a timeout of a few milliseconds, which Linux keeps to
    /// anyway.
    pub fn wait_briefly(&self, timeout: Duration) -> bool {
        self.wait(timeout)
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use super::*;
    use crate::shared::RuntimeBlock;

    fn name(what: &str) -> String {
        format!("Local\\OpenVRX.test.linux.{what}.{}", std::process::id())
    }

    #[test]
    fn what_a_crash_left_behind_is_not_mistaken_for_a_runtime() {
        let name = name("crash");
        // As after a crash: the file is there with old content, unlocked.
        std::fs::write(path_of(&name), vec![7; size_of::<RuntimeBlock>()]).unwrap();
        assert!(SharedBlock::<RuntimeBlock>::open(&name, false).is_err());
        assert!(!path_of(&name).exists(), "opening tidies up");
        std::fs::write(path_of(&name), vec![7; size_of::<RuntimeBlock>()]).unwrap();
        let block = SharedBlock::<RuntimeBlock>::create(&name).unwrap();
        assert_eq!(block.magic.load(Ordering::Acquire), 0, "it starts empty");
        drop(block);
        assert!(!path_of(&name).exists());
    }

    #[test]
    fn a_name_ends_with_its_last_user() {
        let name = name("last");
        let ours = SharedBlock::<RuntimeBlock>::create(&name).unwrap();
        ours.publish();
        let theirs = SharedBlock::<RuntimeBlock>::open(&name, false).unwrap();
        drop(ours);
        assert!(path_of(&name).exists(), "a game still has it");
        assert!(SharedBlock::<RuntimeBlock>::open(&name, true).is_ok());
        drop(theirs);
        assert!(!path_of(&name).exists());
    }

    #[test]
    fn only_what_nobody_uses_is_removed() {
        let (used, left) = (name("tidy.used"), name("tidy.left"));
        let block = SharedBlock::<RuntimeBlock>::create(&used).unwrap();
        // As after the end of a program that doesn't tidy up.
        std::fs::write(path_of(&left), [7; 16]).unwrap();
        let foreign = folder().join(format!("OtherProgram.{}{}", std::process::id(), of_this_user()));
        std::fs::write(&foreign, [7; 16]).unwrap();
        assert!(remove_left_behind().unwrap() >= 1);
        assert!(!path_of(&left).exists());
        assert!(path_of(&used).exists());
        assert!(foreign.exists(), "not OpenVRX's");
        std::fs::remove_file(&foreign).unwrap();
        drop(block);
    }

    #[test]
    fn a_pipe_that_somebody_put_there_keeps_nobody_waiting() {
        let name = name("pipe");
        let path = path_of(&name);
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: the path outlives the call.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert!(SharedBlock::<RuntimeBlock>::open(&name, false).is_err());
        assert!(SharedBlock::<RuntimeBlock>::create(&name).err().unwrap().to_string().contains("isn't an ordinary file"));
        remove_left_behind().unwrap();
        assert!(path.exists(), "it isn't OpenVRX's");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn there_is_memory_for_all_of_a_block() {
        let block = SharedBlock::<RuntimeBlock>::create(&name("room")).unwrap();
        // Its blocks have 512 bytes each.
        assert!(block.memory.file.metadata().unwrap().blocks() * 512 >= size_of::<RuntimeBlock>() as u64);
        // More than any PC has.
        let too_much = name("too-much");
        let error = Mapped::create(&too_much, 1 << 50).err().unwrap();
        assert!(error.to_string().contains("there is no room"), "{error}");
        assert!(!path_of(&too_much).exists());
    }

    #[test]
    fn a_child_that_lives_on_does_not_keep_the_guard() {
        let path = path_of(&name("forked"));
        let guard = Guard::take_at(path.clone()).unwrap();
        // SAFETY: the child only makes calls that are allowed after a fork.
        let child = unsafe { libc::fork() };
        if child == 0 {
            // SAFETY: as above.
            unsafe {
                libc::sleep(20);
                libc::_exit(0);
            }
        }
        // Somebody waits for the file that the child has as well.
        let waiting = std::thread::spawn({
            let path = path.clone();
            move || Guard::take_at(path).map(drop)
        });
        std::thread::sleep(Duration::from_millis(50));
        drop(guard);
        waiting.join().unwrap().unwrap();
        // SAFETY: plain calls for this process' own child.
        unsafe {
            libc::kill(child, libc::SIGKILL);
            libc::waitpid(child, std::ptr::null_mut(), 0);
        }
    }

    #[test]
    fn one_at_a_time_has_the_guard_and_its_file_goes_with_it() {
        let path = path_of(&name("guard"));
        let inside = AtomicU32::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..500 {
                        let guard = Guard::take_at(path.clone()).unwrap();
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0);
                        inside.fetch_sub(1, Ordering::SeqCst);
                        drop(guard);
                    }
                });
            }
        });
        assert!(!path.exists());
    }

    #[test]
    fn many_can_come_and_go_at_once() {
        let name = name("crowd");
        let made: usize = std::thread::scope(|scope| {
            let crowd: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let mut made = 0;
                        for _ in 0..300 {
                            // Whoever is told to have made it is the only one.
                            if let Ok(block) = SharedBlock::<RuntimeBlock>::create(&name) {
                                assert_eq!(block.devices[0].class.fetch_add(1, Ordering::SeqCst), 0);
                                block.publish();
                                made += 1;
                            } else if let Ok(block) = SharedBlock::<RuntimeBlock>::open(&name, true) {
                                assert_eq!(block.devices[0].class.load(Ordering::SeqCst), 1);
                            }
                        }
                        made
                    })
                })
                .collect();
            crowd.into_iter().map(|one| one.join().unwrap()).sum()
        });
        assert!(made > 0);
        assert!(!path_of(&name).exists());
    }

    #[test]
    fn a_signal_wakes_only_one_of_two() {
        let event = NamedEvent::create(&name("one")).unwrap();
        let woken = std::thread::scope(|scope| {
            let waiters: Vec<_> = (0..2).map(|_| scope.spawn(|| event.wait(Duration::from_millis(400)))).collect();
            std::thread::sleep(Duration::from_millis(50));
            event.set();
            waiters.into_iter().map(|w| w.join().unwrap()).filter(|woken| *woken).count()
        });
        assert_eq!(woken, 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn other_programs_hear_the_signal() {
        let name = name("program");
        let event = NamedEvent::create(&name).unwrap();
        let there = CString::new(path_of(&NamedEvent::file(&name)).to_str().unwrap()).unwrap();
        // Another process, which only makes system calls.
        // SAFETY: the child calls nothing but async-signal-safe functions.
        let child = unsafe { libc::fork() };
        if child == 0 {
            // SAFETY: plain system calls with valid arguments.
            unsafe {
                let file = libc::open(there.as_ptr(), libc::O_RDWR);
                let at = libc::mmap(std::ptr::null_mut(), 4, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file, 0);
                (*at.cast::<AtomicU32>()).store(1, Ordering::Release);
                libc::syscall(libc::SYS_futex, at, libc::FUTEX_WAKE, 1);
                libc::_exit(0);
            }
        }
        assert!(event.wait(Duration::from_secs(5)));
        // SAFETY: the child is this process's.
        unsafe { libc::waitpid(child, std::ptr::null_mut(), 0) };
    }
}
