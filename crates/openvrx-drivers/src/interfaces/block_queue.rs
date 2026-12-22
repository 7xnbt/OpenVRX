//! `IVRBlockQueue`: streams of blocks, such as camera frames or the samples
//! of a motion sensor, for other programs to read.
//!
//! OpenVRX reads some of them itself: the camera pictures of drivers that put
//! them there (Oasis does) instead of handing them over with
//! `GetVideoStreamFrame`.  A [`Reader`] says which, as long as it exists, and
//! only then do such queues have a reader.  Of the others nobody reads
//! anything.  They get real memory all the same, because the `lighthouse`
//! driver writes without asking whether it got any; and OpenVRX truthfully
//! says that nobody reads them, whereupon that driver doesn't go to the
//! trouble.

use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard, OnceLock};

use super::paths::Root;
use super::{give, serve, text};
use crate::driver::Shared;
use crate::openvr::host_side::{BlockQueueVtable, This};
use crate::openvr::numbers::{queue, queue_error};
use crate::sync::lock;

pub(super) static TABLE: BlockQueueVtable = BlockQueueVtable {
    create,
    connect,
    destroy,
    acquire_write_only_block,
    release_write_only_block,
    wait_and_acquire_read_only_block,
    acquire_read_only_block,
    release_read_only_block,
    queue_has_reader,
};

/// Most memory for all queues of all drivers together.
const MOST_BYTES: usize = 64 * 1024 * 1024;
/// Most queues of all drivers at a time.
const MOST_QUEUES: usize = 256;

const _: () = assert!(MOST_BYTES / 16 <= queue::MOST_BLOCKS as usize);

/// Who made a queue: the address of the host's data, and the driver's number.
type Owner = (usize, usize);

fn owner(shared: &Shared, driver: usize) -> Owner {
    (std::ptr::from_ref(shared).addr(), driver)
}

/// A queue.  Its memory is never freed, even when the queue is destroyed: a
/// driver may be writing into it on another thread.
struct Queue {
    owner: Owner,
    path: String,
    /// The address of the first block.
    memory: usize,
    block_size: usize,
    /// What the driver writes into a block, at most.
    data_size: usize,
    blocks: u32,
    /// The block that is written next.
    next: u32,
    /// The block the driver finished last, unless it is being written again.
    finished: Option<u32>,
    /// How many blocks the driver finished so far.
    written: u64,
}

#[derive(Default)]
struct Queues {
    by_handle: HashMap<u64, Queue>,
    /// Memory of queues that are gone, for new ones of the same size: the
    /// size in units of sixteen bytes, and the address.
    unused: Vec<(usize, usize)>,
    /// Counts all queues there ever were.
    made: u32,
    bytes: usize,
    /// What the paths of queues that OpenVRX reads contain, once per reader.
    read: Vec<&'static str>,
}

fn queues() -> MutexGuard<'static, Queues> {
    static QUEUES: OnceLock<Mutex<Queues>> = OnceLock::new();
    lock(QUEUES.get_or_init(Mutex::default))
}

impl Queues {
    fn create(&mut self, owner: Owner, path: &str, block_size: usize, blocks: u32) -> Result<u64, i32> {
        if path.is_empty() || block_size == 0 || blocks == 0 {
            return Err(queue_error::INVALID_PARAM);
        }
        if self.by_handle.values().any(|queue| queue.owner.0 == owner.0 && queue.path == path) {
            return Err(queue_error::ALREADY_EXISTS);
        }
        // In units of sixteen bytes, for drivers that put structures there.
        let units = block_size.div_ceil(16);
        if self.by_handle.len() >= MOST_QUEUES || self.made >= queue::MOST {
            return Err(queue_error::INTERNAL);
        }
        let memory = units.checked_mul(blocks as usize).and_then(|total| self.memory(total)).ok_or(queue_error::INTERNAL)?;
        self.made += 1;
        let handle = queue::handle(self.made);
        let queue = Queue { owner, path: path.to_owned(), memory, block_size: units * 16, data_size: block_size, blocks, next: 0, finished: None, written: 0 };
        self.by_handle.insert(handle, queue);
        Ok(handle)
    }

    /// Memory for a new queue, in units of sixteen bytes.
    fn memory(&mut self, units: usize) -> Option<usize> {
        if let Some(place) = self.unused.iter().position(|(size, _)| *size == units) {
            return Some(self.unused.swap_remove(place).1);
        }
        if units > (MOST_BYTES - self.bytes) / 16 {
            return None;
        }
        self.bytes += units * 16;
        Some(Box::leak(vec![0u128; units].into_boxed_slice()).as_mut_ptr() as usize)
    }

    /// Forget a queue.  Returns whether there was one.
    fn remove(&mut self, handle: u64) -> bool {
        let Some(queue) = self.by_handle.remove(&handle) else {
            return false;
        };
        self.unused.push((queue.block_size / 16 * queue.blocks as usize, queue.memory));
        true
    }

    /// The next block to write: its handle and its address.
    fn next_block(&mut self, handle: u64) -> Option<(u64, usize)> {
        let queue = self.by_handle.get_mut(&handle)?;
        let index = queue.next;
        queue.next = (index + 1) % queue.blocks;
        if queue.finished == Some(index) {
            // It is overwritten now.
            queue.finished = None;
        }
        Some((queue::block(handle, index), queue.memory + index as usize * queue.block_size))
    }

    /// The driver has finished a block.  Returns whether it is one of the
    /// queue.
    fn finished(&mut self, handle: u64, block: u64) -> bool {
        let Some((owner, Some(index))) = queue::parts(block) else { return false };
        match self.by_handle.get_mut(&handle) {
            Some(queue) if owner == handle && index < queue.blocks => {
                queue.finished = Some(index);
                queue.written += 1;
                true
            }
            _ => false,
        }
    }

    /// Whether OpenVRX reads this queue.
    fn is_read(&self, queue: &Queue) -> bool {
        self.read.iter().any(|part| queue.path.to_ascii_lowercase().contains(part))
    }

    /// Whether this is the handle of a queue or of one of its blocks.
    fn has(&self, handle: u64) -> bool {
        queue::parts(handle).is_some_and(|(queue, block)| {
            self.by_handle.get(&queue).is_some_and(|queue| block.is_none_or(|index| index < queue.blocks))
        })
    }
}

/// Forget the queues a driver left behind when it was stopped.  Without this
/// it couldn't make them again at its next start, which `lighthouse` doesn't
/// expect.
pub(crate) fn forget_queues(shared: &Shared, driver: usize) {
    let owner = owner(shared, driver);
    let left: Vec<u64> = {
        let mut queues = queues();
        let left: Vec<u64> = queues.by_handle.iter().filter(|(_, queue)| queue.owner == owner).map(|(handle, _)| *handle).collect();
        for handle in &left {
            queues.remove(*handle);
        }
        left
    };
    shared.path_values.forget(|root| matches!(root, Root::Queue(queue, _) if left.contains(queue)));
}

/// The queue with this handle, or the queue and the number of the block with
/// this handle.
pub(super) fn find(handle: u64) -> Option<Root> {
    let (queue, block) = queue::parts(handle)?;
    queues().has(handle).then_some(Root::Queue(queue, block))
}

// SAFETY, for all functions below: drivers pass texts or null, and places or
// null for what they want to know.

/// In SteamVR a block's header is where the values are kept that a driver
/// files under the block.  Here they are kept elsewhere, so a block is only
/// as large as its data.
unsafe extern "system" fn create(
    this: This,
    handle: *mut u64,
    path: *const c_char,
    data_size: u32,
    header_size: u32,
    blocks: u32,
    _flags: u32,
) -> i32 {
    give(handle, 0);
    serve(this, "IVRBlockQueue::Create", queue_error::INVALID_HANDLE, |call| {
        let path = text(path).unwrap_or_default();
        match queues().create(owner(call.shared, call.driver.number), &path, data_size as usize, blocks) {
            Ok(number) => {
                tracing::info!(driver = call.driver.name(), path = %path, data_size, header_size, blocks, "a driver made a block queue");
                give(handle, number);
                queue_error::NONE
            }
            Err(error) => {
                call.complain(|| format!("there can be no queue `{path}` with {blocks} blocks of {data_size} bytes (error {error})"));
                error
            }
        }
    })
}

unsafe extern "system" fn connect(this: This, handle: *mut u64, path: *const c_char) -> i32 {
    give(handle, 0);
    serve(this, "IVRBlockQueue::Connect", queue_error::NOT_FOUND, |call| {
        call.complain(|| format!("it wants to read the queue `{}`; OpenVRX doesn't let drivers read queues", text(path).unwrap_or_default()));
        queue_error::NOT_FOUND
    })
}

unsafe extern "system" fn destroy(this: This, handle: u64) -> i32 {
    serve(this, "IVRBlockQueue::Destroy", queue_error::INVALID_HANDLE, |call| {
        if !queues().remove(handle) {
            return queue_error::INVALID_HANDLE;
        }
        call.shared.path_values.forget(|root| matches!(root, Root::Queue(queue, _) if *queue == handle));
        queue_error::NONE
    })
}

unsafe extern "system" fn acquire_write_only_block(this: This, handle: u64, block: *mut u64, place: *mut *mut c_void) -> i32 {
    give(block, 0);
    give(place, null_mut());
    serve(this, "IVRBlockQueue::AcquireWriteOnlyBlock", queue_error::INVALID_HANDLE, |_| {
        let Some((number, address)) = queues().next_block(handle) else {
            return queue_error::INVALID_HANDLE;
        };
        give(block, number);
        give(place, address as *mut c_void);
        queue_error::NONE
    })
}

unsafe extern "system" fn release_write_only_block(this: This, handle: u64, block: u64) -> i32 {
    serve(this, "IVRBlockQueue::ReleaseWriteOnlyBlock", queue_error::INVALID_HANDLE, |_| {
        if queues().finished(handle, block) {
            queue_error::NONE
        } else {
            queue_error::INVALID_HANDLE
        }
    })
}

unsafe extern "system" fn wait_and_acquire_read_only_block(
    this: This,
    _handle: u64,
    block: *mut u64,
    place: *mut *mut c_void,
    _which: i32,
    _milliseconds: u32,
) -> i32 {
    give(block, 0);
    give(place, null_mut());
    serve(this, "IVRBlockQueue::WaitAndAcquireReadOnlyBlock", queue_error::INVALID_HANDLE, |call| {
        call.complain(|| "OpenVRX doesn't let drivers read queues".into());
        queue_error::BLOCK_NOT_AVAILABLE
    })
}

unsafe extern "system" fn acquire_read_only_block(
    this: This,
    _handle: u64,
    block: *mut u64,
    place: *mut *mut c_void,
    _which: i32,
) -> i32 {
    give(block, 0);
    give(place, null_mut());
    serve(this, "IVRBlockQueue::AcquireReadOnlyBlock", queue_error::INVALID_HANDLE, |call| {
        call.complain(|| "OpenVRX doesn't let drivers read queues".into());
        queue_error::BLOCK_NOT_AVAILABLE
    })
}

unsafe extern "system" fn release_read_only_block(this: This, _handle: u64, _block: u64) -> i32 {
    serve(this, "IVRBlockQueue::ReleaseReadOnlyBlock", queue_error::INVALID_HANDLE, |call| {
        call.complain(|| "OpenVRX doesn't let drivers read queues".into());
        queue_error::INVALID_HANDLE
    })
}

unsafe extern "system" fn queue_has_reader(this: This, handle: u64, answer: *mut bool) -> i32 {
    give(answer, false);
    serve(this, "IVRBlockQueue::QueueHasReader", queue_error::INVALID_HANDLE, |_| {
        let queues = queues();
        match queues.by_handle.get(&handle) {
            Some(queue) => {
                give(answer, queues.is_read(queue));
                queue_error::NONE
            }
            None => queue_error::INVALID_HANDLE,
        }
    })
}

/// OpenVRX reads the queues whose path contains a text, as long as this
/// exists.
pub(crate) struct Reader {
    part: &'static str,
    /// How many blocks the queue had finished when one was read last.
    seen: u64,
}

/// A block a [`Reader`] got.
pub(crate) struct Block {
    /// The queue's path.
    pub path: String,
    /// A copy of what the driver wrote.
    pub data: Vec<u8>,
    /// How many blocks the driver has finished, this one included.
    pub number: u64,
}

impl Reader {
    /// Read queues whose path contains `part`, in lower case.
    pub fn new(part: &'static str) -> Self {
        queues().read.push(part);
        Self { part, seen: 0 }
    }

    /// The newest block of such a queue that the driver has finished since
    /// the last call.  Of several queues, the one written most.
    pub fn newest(&mut self) -> Option<Block> {
        let queues = queues();
        let queue = queues.by_handle.values().filter(|queue| queue.path.to_ascii_lowercase().contains(self.part)).max_by_key(|queue| queue.written)?;
        let index = queue.finished?;
        if queue.written <= self.seen {
            return None;
        }
        self.seen = queue.written;
        // SAFETY: the memory of a queue is never freed, and the block is one
        // of the queue.  The driver doesn't write into it until it acquires it
        // anew, which waits for the lock held here.
        let data = unsafe { std::slice::from_raw_parts((queue.memory + index as usize * queue.block_size) as *const u8, queue.data_size) };
        Some(Block { path: queue.path.clone(), data: data.to_vec(), number: queue.written })
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let mut queues = queues();
        if let Some(place) = queues.read.iter().position(|part| *part == self.part) {
            queues.read.swap_remove(place);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: Owner = (1, 0);

    #[test]
    fn a_queue_has_memory_for_every_block() {
        let mut queues = Queues::default();
        let handle = queues.create(MINE, "/test/imu", 40, 3).unwrap();
        let places: Vec<(u64, usize)> = (0..4).map(|_| queues.next_block(handle).unwrap()).collect();
        assert_eq!(places.iter().map(|place| queue::parts(place.0).unwrap().1.unwrap()).collect::<Vec<_>>(), [0, 1, 2, 0]);
        assert_eq!((places[1].1 - places[0].1, places[2].1 - places[0].1), (48, 96));
        assert_eq!((places[3].1, places[0].1 % 16), (places[0].1, 0));
        assert_eq!(queues.next_block(queue::handle(99)), None);
        assert_eq!(queues.next_block(places[0].0), None, "a block isn't a queue");
    }

    #[test]
    fn queues_that_make_no_sense_are_refused() {
        let mut queues = Queues::default();
        queues.create(MINE, "/test/imu", 48, 4).unwrap();
        assert_eq!(queues.create((1, 5), "/test/imu", 48, 4), Err(queue_error::ALREADY_EXISTS), "another driver has it");
        assert!(queues.create((2, 0), "/test/imu", 48, 4).is_ok(), "another host has nothing to do with it");
        assert_eq!(queues.create(MINE, "", 48, 4), Err(queue_error::INVALID_PARAM));
        assert_eq!(queues.create(MINE, "/test/none", 0, 4), Err(queue_error::INVALID_PARAM));
        assert_eq!(queues.create(MINE, "/test/huge", MOST_BYTES, 1), Err(queue_error::INTERNAL));
        assert_eq!(queues.create(MINE, "/test/huge", usize::MAX, 2), Err(queue_error::INTERNAL));
        assert_eq!(queues.create(MINE, "/test/many", 1, u32::MAX), Err(queue_error::INTERNAL));
    }

    #[test]
    fn starting_over_doesnt_use_up_the_memory() {
        let mut queues = Queues::default();
        for _ in 0..MOST_QUEUES * 2 {
            let handles = ["/test/a", "/test/b"].map(|path| queues.create(MINE, path, 64, 128).unwrap());
            assert!(handles.map(|handle| queues.remove(handle)) == [true; 2]);
            assert!(!queues.remove(handles[0]));
        }
        assert_eq!(queues.bytes, 2 * 64 * 128);
        for number in 0..MOST_QUEUES {
            queues.create(MINE, &format!("/test/{number}"), 16, 1).unwrap();
        }
        assert_eq!(queues.create(MINE, "/test/one/more", 16, 1), Err(queue_error::INTERNAL));
    }

    #[test]
    fn openvrx_reads_the_blocks_it_wants_and_says_so() {
        let mut queues = Queues::default();
        let camera = queues.create(MINE, "/lighthouse/camera/raw_frames", 4, 2).unwrap();
        let imu = queues.create(MINE, "/lighthouse/imu", 4, 2).unwrap();
        assert!(!queues.is_read(&queues.by_handle[&camera]));
        queues.read.push("/camera/");
        assert!(queues.is_read(&queues.by_handle[&camera]) && !queues.is_read(&queues.by_handle[&imu]));
        let (block, place) = queues.next_block(camera).unwrap();
        assert_eq!(queues.by_handle[&camera].finished, None, "nothing is finished yet");
        assert!(!queues.finished(imu, block), "the block is of another queue");
        assert!(queues.finished(camera, block));
        assert_eq!((queues.by_handle[&camera].finished, queues.by_handle[&camera].written, place % 16), (Some(0), 1, 0));
        queues.next_block(camera).unwrap();
        queues.next_block(camera).unwrap();
        assert_eq!(queues.by_handle[&camera].finished, None, "the driver writes into it again");
    }

    #[test]
    fn a_reader_gets_each_finished_block_once() {
        // The only test that uses the shared queues.
        let shared = (99, 0);
        let handle = queues().create(shared, "/test/Camera/frames", 3, 2).unwrap();
        let mut reader = Reader::new("/test/camera/");
        assert!(reader.newest().is_none());
        let (block, place) = queues().next_block(handle).unwrap();
        // SAFETY: the block has room for three bytes.
        unsafe { std::ptr::copy_nonoverlapping([1u8, 2, 3].as_ptr(), place as *mut u8, 3) };
        assert!(queues().finished(handle, block));
        let read = reader.newest().expect("a block");
        assert_eq!((read.data, read.number, read.path.as_str()), (vec![1, 2, 3], 1, "/test/Camera/frames"));
        assert!(reader.newest().is_none(), "nothing new");
        assert!(queues().read.contains(&"/test/camera/"));
        drop(reader);
        assert!(!queues().read.contains(&"/test/camera/"));
        queues().remove(handle);
    }

    #[test]
    fn a_block_exists_as_long_as_its_queue() {
        let mut queues = Queues::default();
        let handle = queues.create(MINE, "/test/imu", 16, 2).unwrap();
        let block = queues.next_block(handle).unwrap().0;
        assert!(queues.has(handle) && queues.has(block) && queues.has(queue::block(handle, 1)));
        assert!(!queues.has(queue::block(handle, 2)), "there are only two");
        queues.remove(handle);
        assert!(!queues.has(handle) && !queues.has(block));
    }
}
