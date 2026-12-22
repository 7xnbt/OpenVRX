//! Command lists of our own on the program's queue.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_FENCE_FLAG_NONE, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER,
};

use super::failed;
use crate::ClientError;

/// Most lists that may wait for the GPU.  A program is at most a few frames
/// ahead of it, and no frame has that many images; this many means that the
/// GPU has stopped.
const MOST_LISTS: usize = 512;
/// How long the GPU may take for the last lists when everything ends.
const LAST_LISTS: Duration = Duration::from_secs(2);

/// A command list and what it needs.
struct Entry {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    /// The value of [`Commands::fence`] that says the GPU is done with it.
    value: u64,
    /// Kept alive until then.
    uses: Vec<ID3D12Resource>,
}

/// Runs command lists and uses each again once the GPU is done with it.
/// Nothing in here waits for the GPU, except at the very end.
pub(super) struct Commands {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    /// Which of several linked graphics cards the queue belongs to.
    node_mask: u32,
    /// Tells how far the GPU is.  Nobody else knows this fence.
    fence: ID3D12Fence,
    /// The last value the queue was told to set it to.
    value: u64,
    /// Every list, the one that was used longest ago first.
    entries: VecDeque<Entry>,
}

impl Commands {
    /// For the program's queue, which must take any kind of command.
    pub(super) fn new(device: ID3D12Device, queue: ID3D12CommandQueue) -> Result<Self> {
        // SAFETY: plain COM calls whose results are checked.
        let (fence, node_mask) = unsafe { (device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?, queue.GetDesc().NodeMask) };
        Ok(Self { device, queue, node_mask, fence, value: 0, entries: VecDeque::new() })
    }

    /// How far the GPU is, or why it won't get any further.
    fn completed(&self) -> std::result::Result<u64, ClientError> {
        // SAFETY: plain COM calls.
        unsafe {
            match self.fence.GetCompletedValue() {
                // What every fence says once the device is gone.
                u64::MAX => Err(match self.device.GetDeviceRemovedReason() {
                    Err(reason) => failed("the graphics device is gone")(reason),
                    Ok(()) => ClientError::Graphics("Direct3D 12: the graphics device is gone".into()),
                }),
                value => Ok(value),
            }
        }
    }

    /// Let go of the textures that finished lists used.
    pub(super) fn tidy(&mut self) {
        // SAFETY: plain COM call.  With a lost device it returns the highest
        // number, and nothing is in use any more.
        let done = unsafe { self.fence.GetCompletedValue() };
        for entry in self.entries.iter_mut().take_while(|e| e.value <= done) {
            entry.uses.clear();
        }
    }

    /// A list the GPU doesn't need, ready to record into.
    fn next(&mut self) -> std::result::Result<Entry, ClientError> {
        let done = self.completed()?;
        if self.entries.front().is_some_and(|e| e.value <= done) {
            if let Some(entry) = self.entries.pop_front() {
                // SAFETY: the GPU is done with both.
                unsafe { entry.allocator.Reset().and_then(|()| entry.list.Reset(&entry.allocator, None)) }
                    .map_err(failed("cannot start a command list"))?;
                return Ok(entry);
            }
        }
        if self.entries.len() >= MOST_LISTS {
            return Err(ClientError::Graphics(format!("Direct3D 12: the GPU doesn't get on; {MOST_LISTS} command lists wait for it")));
        }
        // SAFETY: plain COM calls whose results are checked.  A new list is
        // open.
        unsafe {
            let allocator: ID3D12CommandAllocator =
                self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(failed("cannot make a command allocator"))?;
            let list = self
                .device
                .CreateCommandList(self.node_mask, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .map_err(failed("cannot make a command list"))?;
            Ok(Entry { allocator, list, value: 0, uses: Vec::new() })
        }
    }

    /// Have the GPU do what `record` writes into a command list, after
    /// everything the queue was given before.  `uses` are kept alive until
    /// it has.
    pub(super) fn run(
        &mut self,
        uses: Vec<ID3D12Resource>,
        record: impl FnOnce(&ID3D12GraphicsCommandList),
    ) -> std::result::Result<(), ClientError> {
        self.tidy();
        let mut entry = self.next()?;
        record(&entry.list);
        // SAFETY: the list is open and complete.  It stays in `entries`, and
        // with it everything it uses, until the fence says it is done.
        unsafe {
            let list = entry.list.Close().and_then(|()| entry.list.cast()).map_err(failed("a command list is refused"))?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            self.value += 1;
            entry.value = self.value;
            entry.uses = uses;
            let signalled = self.queue.Signal(&self.fence, self.value).map_err(failed("cannot signal a fence"));
            // Also when that failed, which happens only to a lost device:
            // better kept for too long than freed too early.
            self.entries.push_back(entry);
            signalled
        }
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        let start = Instant::now();
        // SAFETY: plain COM calls.
        while unsafe { self.fence.GetCompletedValue() } < self.value {
            if start.elapsed() > LAST_LISTS {
                tracing::warn!("the GPU still works on the program's last copies; their memory stays in use");
                // Freeing what the GPU uses would crash the program.
                std::mem::forget((std::mem::take(&mut self.entries), self.queue.clone(), self.fence.clone()));
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The barrier that takes one subresource from a state to another.
pub(super) fn transition(
    resource: &ID3D12Resource,
    subresource: u32,
    from: D3D12_RESOURCE_STATES,
    to: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: copies the pointer without taking a reference.  The
                // barrier never gives one back, because nothing drops what
                // is inside `ManuallyDrop`, and it is used only as long as
                // `resource` is borrowed by the caller.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: subresource,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    }
}
