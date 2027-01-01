//! How far a program's graphics card is, on Linux.
//!
//! Every frame of a program carries a number, and the compositor shows it only
//! once the card has done everything up to that number
//! ([`crate::shared::FrameSubmission::fence_value`]).  On Windows a fence that
//! both share says so.  On Linux sharing one would need features that a program
//! may not have asked its Vulkan device for, and nobody can ask for it
//! afterwards.  So the program waits for its own card, and writes the number
//! into memory that it shares with the runtime.
//!
//! The memory has no name.  It goes to the program as a descriptor
//! ([`crate::descriptors`]), and is gone with its last user.
//!
//! The runtime takes the number for what the program says and no more: a number
//! that is too high only spoils the program's own picture.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// "OVXF".
const MAGIC: u32 = u32::from_le_bytes(*b"OVXF");
/// Changes with [`Block`].
const VERSION: u32 = 1;
/// The number of a program that has ended: nothing it left unfinished will ever
/// be finished.
pub const ENDED: u64 = u64::MAX;

#[repr(C)]
struct Block {
    magic: AtomicU32,
    version: AtomicU32,
    /// Everything up to this number is done.
    number: AtomicU64,
}

const _: () = assert!(size_of::<Block>() == 16, "both sides have to agree about it");

/// A number that only goes up, shared between a program and the runtime.
pub struct Finished {
    block: NonNull<Block>,
    descriptor: OwnedFd,
}

// SAFETY: the memory is mapped until this is dropped and holds nothing but
// atomics, which any thread may use.
unsafe impl Send for Finished {}
// SAFETY: as above.
unsafe impl Sync for Finished {}

impl Finished {
    /// The runtime's side: make one, at 0.
    pub fn create() -> io::Result<Self> {
        // SAFETY: a name that ends with a zero byte; the new descriptor gets one
        // owner.
        let descriptor = unsafe {
            let file = libc::memfd_create(c"openvrx-finished".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING);
            if file < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(file)
        };
        // Nobody may make it smaller: whoever looks at it then would end with a
        // bus error.
        let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        // SAFETY: plain calls on a descriptor that is open.
        let ready = unsafe {
            libc::ftruncate(descriptor.as_raw_fd(), size_of::<Block>() as libc::off_t) == 0
                && libc::fcntl(descriptor.as_raw_fd(), libc::F_ADD_SEALS, seals) == 0
        };
        if !ready {
            return Err(io::Error::last_os_error());
        }
        let finished = Self::map(descriptor)?;
        finished.block().version.store(VERSION, Ordering::Relaxed);
        finished.block().magic.store(MAGIC, Ordering::Release);
        Ok(finished)
    }

    /// The program's side: open the one that came from the runtime.
    pub fn open(descriptor: OwnedFd) -> io::Result<Self> {
        let other = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("what came from the runtime isn't the number of finished frames: {what}"));
        // SAFETY: a structure of numbers, for which zero is valid, and that
        // outlives the call.
        let size = unsafe {
            let mut about: libc::stat = std::mem::zeroed();
            if libc::fstat(descriptor.as_raw_fd(), &mut about) != 0 {
                return Err(io::Error::last_os_error());
            }
            about.st_size
        };
        if size != size_of::<Block>() as libc::off_t {
            return Err(other(&format!("it has {size} bytes")));
        }
        let finished = Self::map(descriptor)?;
        let (magic, version) = (finished.block().magic.load(Ordering::Acquire), finished.block().version.load(Ordering::Relaxed));
        if (magic, version) != (MAGIC, VERSION) {
            return Err(other(&format!("it begins with {magic:#x} and {version}")));
        }
        Ok(finished)
    }

    /// Map a file that is large enough.
    fn map(descriptor: OwnedFd) -> io::Result<Self> {
        let access = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: a new mapping of an open file that is large enough.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), size_of::<Block>(), access, libc::MAP_SHARED, descriptor.as_raw_fd(), 0) };
        if at == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let block = NonNull::new(at.cast()).ok_or_else(|| io::Error::other("the system mapped shared memory at zero"))?;
        Ok(Self { block, descriptor })
    }

    fn block(&self) -> &Block {
        // SAFETY: mapped until `self` is dropped, page aligned, and valid for
        // any content.
        unsafe { self.block.as_ref() }
    }

    /// Another descriptor for the same number, to pass on.
    pub fn descriptor(&self) -> io::Result<OwnedFd> {
        self.descriptor.try_clone()
    }

    /// Everything up to `number` is done.  A lower number than the last one
    /// changes nothing, so threads need no order among each other.
    pub fn reached(&self, number: u64) {
        self.block().number.fetch_max(number.min(ENDED - 1), Ordering::AcqRel);
    }

    /// The program has ended.  Whatever it says afterwards doesn't count.
    pub fn end(&self) {
        self.block().number.store(ENDED, Ordering::Release);
    }

    /// Up to where everything is done, or [`ENDED`].
    pub fn number(&self) -> u64 {
        self.block().number.load(Ordering::Acquire)
    }
}

impl Drop for Finished {
    fn drop(&mut self) {
        // SAFETY: mapped in `map` with this size, and nobody uses it any more.
        unsafe { libc::munmap(self.block.as_ptr().cast(), size_of::<Block>()) };
    }
}

impl std::fmt::Debug for Finished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Finished").field(&self.number()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_see_the_same_number() {
        let runtime = Finished::create().unwrap();
        let program = Finished::open(runtime.descriptor().unwrap()).unwrap();
        assert_eq!((runtime.number(), program.number()), (0, 0));
        program.reached(7);
        program.reached(5);
        assert_eq!(runtime.number(), 7, "it never goes back");
        // What a program says can't look like its end.
        program.reached(u64::MAX);
        assert_eq!(runtime.number(), u64::MAX - 1);
        runtime.end();
        program.reached(9);
        assert_eq!(runtime.number(), ENDED);
        drop(runtime);
        assert_eq!(program.number(), ENDED, "it stays as long as somebody has it");
    }

    #[test]
    fn nobody_can_make_the_memory_smaller() {
        let runtime = Finished::create().unwrap();
        let theirs = runtime.descriptor().unwrap();
        // SAFETY: plain call on an open descriptor.
        assert_eq!(unsafe { libc::ftruncate(theirs.as_raw_fd(), 0) }, -1);
        assert_eq!(runtime.number(), 0);
    }

    #[test]
    fn something_else_is_refused() {
        let error = Finished::open(std::fs::File::open("/dev/null").unwrap().into()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let file = std::env::temp_dir().join(format!("openvrx-not-finished-{}", std::process::id()));
        std::fs::write(&file, [1; 16]).unwrap();
        let opened = std::fs::File::options().read(true).write(true).open(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        assert!(Finished::open(opened.into()).unwrap_err().to_string().contains("begins with"));
    }
}
