//! Command buffers of our own on the program's queue.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use ash::vk;

use super::device::{check, refuse, Device};
use super::sharing::{SessionFence, RESTING};
use crate::ClientError;

/// Most command buffers that may wait for the GPU.  A program is at most a
/// few frames ahead of it, and no frame has that many images; this many mean
/// that the GPU has stopped.
const MOST_BUFFERS: usize = 512;
/// How long the GPU may take for the last buffers when everything ends.
const LAST_BUFFERS: Duration = Duration::from_secs(2);

/// Whatever has to live until the GPU is done.
pub(super) type Used = Arc<dyn Any + Send + Sync>;

/// A command buffer and what belongs to it.
struct Entry {
    buffer: vk::CommandBuffer,
    /// Signalled when the GPU is done with it.
    fence: vk::Fence,
    uses: Vec<Used>,
}

/// Where an image is, and what is done with it there.
#[derive(Debug, Clone, Copy)]
pub(super) struct Place {
    layout: vk::ImageLayout,
    stage: vk::PipelineStageFlags,
    access: vk::AccessFlags,
    /// On the compositor's side, which is outside of the program's Vulkan.
    outside: bool,
}

impl Place {
    /// On its way from the compositor.
    ///
    /// The compositor is done with the image, but the queue may not be: a
    /// program can take one again that it never showed.  So this waits for
    /// everything the queue was given before.
    pub(super) const FROM_COMPOSITOR: Self = Self {
        layout: RESTING,
        stage: vk::PipelineStageFlags::ALL_COMMANDS,
        access: vk::AccessFlags::empty(),
        outside: true,
    };
    /// On its way to the compositor, which waits for the session's fence.
    pub(super) const TO_COMPOSITOR: Self = Self { stage: vk::PipelineStageFlags::BOTTOM_OF_PIPE, ..Self::FROM_COMPOSITOR };
    /// Copied or resolved from.
    pub(super) const SOURCE: Self = Self {
        layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        stage: vk::PipelineStageFlags::TRANSFER,
        access: vk::AccessFlags::TRANSFER_READ,
        outside: false,
    };
    /// Copied or resolved into.
    pub(super) const TARGET: Self = Self {
        layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        stage: vk::PipelineStageFlags::TRANSFER,
        access: vk::AccessFlags::TRANSFER_WRITE,
        outside: false,
    };
    /// Last copied from; its content doesn't matter any more.
    pub(super) const USED_UP: Self = Self { layout: vk::ImageLayout::UNDEFINED, ..Self::SOURCE };

    /// In the program's hands, which may do anything with it.
    pub(super) fn program(layout: vk::ImageLayout) -> Self {
        Self {
            layout,
            stage: vk::PipelineStageFlags::ALL_COMMANDS,
            access: vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE,
            outside: false,
        }
    }
}

/// Records into an open command buffer.
pub(super) struct Recorder<'a> {
    device: &'a Device,
    buffer: vk::CommandBuffer,
}

impl Recorder<'_> {
    /// Take a part of an image from one place to another.
    pub(super) fn barrier(&self, image: vk::Image, part: vk::ImageSubresourceRange, from: Place, to: Place) {
        let (outside, here) = (vk::QUEUE_FAMILY_EXTERNAL, self.device.queue_family);
        let (from_family, to_family) = match (from.outside, to.outside) {
            (true, _) => (outside, here),
            (_, true) => (here, outside),
            _ => (vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED),
        };
        let barrier = vk::ImageMemoryBarrier::default()
            .image(image)
            .subresource_range(part)
            .old_layout(from.layout)
            .new_layout(to.layout)
            .src_queue_family_index(from_family)
            .dst_queue_family_index(to_family)
            .src_access_mask(from.access)
            .dst_access_mask(to.access);
        let (none, no_memory, no_buffers) = (vk::DependencyFlags::empty(), std::ptr::null(), std::ptr::null());
        // SAFETY: the buffer is open, the image live, and the one structure
        // complete.
        unsafe { (self.device.functions.pipeline_barrier)(self.buffer, from.stage, to.stage, none, 0, no_memory, 0, no_buffers, 1, &barrier) };
    }

    /// Copy a part of an image that is at [`Place::SOURCE`] into one at
    /// [`Place::TARGET`].
    pub(super) fn copy(&self, from: vk::Image, to: vk::Image, part: &vk::ImageCopy) {
        // SAFETY: the buffer is open, both images are live, and the part was
        // checked to lie inside of them.
        unsafe { (self.device.functions.copy_image)(self.buffer, from, Place::SOURCE.layout, to, Place::TARGET.layout, 1, part) };
    }

    /// The same for a multisampled image, whose samples are averaged.  Both
    /// images must have the same format.
    pub(super) fn resolve(&self, from: vk::Image, to: vk::Image, part: &vk::ImageResolve) {
        // SAFETY: as in `copy`.
        unsafe { (self.device.functions.resolve_image)(self.buffer, from, Place::SOURCE.layout, to, Place::TARGET.layout, 1, part) };
    }
}

/// Runs command buffers and uses each again once the GPU is done with it.
/// Nothing in here waits for the GPU, except at the very end.
pub(super) struct Commands {
    device: Arc<Device>,
    queue: vk::Queue,
    pool: vk::CommandPool,
    /// Ready to record into, with a fence that isn't signalled.
    idle: Vec<Entry>,
    /// Given to the GPU, the oldest first.
    busy: VecDeque<Entry>,
}

impl Commands {
    pub(super) fn new(device: Arc<Device>, queue: vk::Queue) -> Result<Self, ClientError> {
        let info = vk::CommandPoolCreateInfo::default()
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER | vk::CommandPoolCreateFlags::TRANSIENT)
            .queue_family_index(device.queue_family);
        let mut pool = vk::CommandPool::null();
        // SAFETY: the device is live and the structure complete.
        let result = unsafe { (device.functions.create_command_pool)(device.handle, &info, std::ptr::null(), &mut pool) };
        check("cannot make a command pool", result)?;
        Ok(Self { device, queue, pool, idle: Vec::new(), busy: VecDeque::new() })
    }

    /// Put aside what the GPU is done with, and let go of what it used.
    fn tidy(&mut self) -> Result<(), ClientError> {
        while let Some(entry) = self.busy.front() {
            // SAFETY: the fence is live.
            match unsafe { (self.device.functions.fence_status)(self.device.handle, entry.fence) } {
                vk::Result::SUCCESS => {}
                vk::Result::NOT_READY => break,
                other => check("cannot ask the GPU how far it is", other)?,
            }
            // SAFETY: the fence is signalled, so nothing uses it any more.
            let reset = unsafe { (self.device.functions.reset_fences)(self.device.handle, 1, &entry.fence) };
            check("cannot reset a fence", reset)?;
            if let Some(mut entry) = self.busy.pop_front() {
                entry.uses.clear();
                self.idle.push(entry);
            }
        }
        Ok(())
    }

    /// An entry the GPU doesn't need.
    fn next(&mut self) -> Result<Entry, ClientError> {
        self.tidy()?;
        if let Some(entry) = self.idle.pop() {
            return Ok(entry);
        }
        if self.busy.len() >= MOST_BUFFERS {
            return Err(refuse(format_args!("the GPU doesn't get on; {MOST_BUFFERS} command buffers wait for it")));
        }
        let info = vk::CommandBufferAllocateInfo::default().command_pool(self.pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1);
        let (mut buffer, mut fence) = (vk::CommandBuffer::null(), vk::Fence::null());
        let functions = &self.device.functions;
        // SAFETY: the structures are complete.  Should the second call fail,
        // the buffer is freed together with the pool.
        unsafe {
            check("cannot make a command buffer", (functions.allocate_command_buffers)(self.device.handle, &info, &mut buffer))?;
            let info = vk::FenceCreateInfo::default();
            check("cannot make a fence", (functions.create_fence)(self.device.handle, &info, std::ptr::null(), &mut fence))?;
        }
        Ok(Entry { buffer, fence, uses: Vec::new() })
    }

    /// Give the GPU some work, and remember what it uses.
    fn submit(&mut self, mut entry: Entry, uses: Vec<Used>, info: &vk::SubmitInfo<'_>) -> Result<(), ClientError> {
        // SAFETY: the structure is complete, the fence isn't signalled, and
        // the program lets nobody else use the queue meanwhile.
        let result = unsafe { (self.device.functions.queue_submit)(self.queue, 1, info, entry.fence) };
        if result == vk::Result::SUCCESS {
            entry.uses = uses;
            self.busy.push_back(entry);
            return Ok(());
        }
        // The GPU got nothing, so everything can be used again.
        self.idle.push(entry);
        check("the queue takes no work", result)
    }

    /// Have the GPU do what `record` writes into a command buffer, after
    /// everything the queue was given before.  `uses` are kept alive until it
    /// has.
    pub(super) fn run(&mut self, uses: Vec<Used>, record: impl FnOnce(&Recorder<'_>)) -> Result<(), ClientError> {
        let entry = self.next()?;
        let info = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: the GPU doesn't use the buffer, and beginning resets it.
        let mut result = check("cannot begin a command buffer", unsafe { (self.device.functions.begin_command_buffer)(entry.buffer, &info) });
        if result.is_ok() {
            record(&Recorder { device: &self.device, buffer: entry.buffer });
            // SAFETY: the buffer is open.
            result = check("a command buffer is refused", unsafe { (self.device.functions.end_command_buffer)(entry.buffer) });
        }
        if let Err(error) = result {
            self.idle.push(entry);
            return Err(error);
        }
        let buffers = [entry.buffer];
        self.submit(entry, uses, &vk::SubmitInfo::default().command_buffers(&buffers))
    }

    /// Have the GPU set the fence behind `semaphore` to `value`, after
    /// everything the queue was given before.
    #[cfg(windows)]
    pub(super) fn signal(&mut self, semaphore: &Arc<SessionFence>, value: u64) -> Result<(), ClientError> {
        let entry = self.next()?;
        let (semaphores, values) = ([semaphore.handle], [value]);
        let mut as_fence = vk::D3D12FenceSubmitInfoKHR::default().signal_semaphore_values(&values);
        let mut as_timeline = vk::TimelineSemaphoreSubmitInfo::default().signal_semaphore_values(&values);
        let info = vk::SubmitInfo::default().signal_semaphores(&semaphores);
        let info = if semaphore.timeline { info.push_next(&mut as_timeline) } else { info.push_next(&mut as_fence) };
        self.submit(entry, vec![Arc::clone(semaphore) as Used], &info)
    }

    /// Have the compositor learn when the GPU is done with everything the
    /// queue was given before.
    #[cfg(target_os = "linux")]
    pub(super) fn signal(&mut self, finished: &Arc<SessionFence>, value: u64) -> Result<(), ClientError> {
        finished.signal(value)
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        let functions = &self.device.functions;
        let fences: Vec<_> = self.busy.iter().map(|entry| entry.fence).collect();
        if !fences.is_empty() {
            let patience = LAST_BUFFERS.as_nanos() as u64;
            // SAFETY: the fences are live.
            let result = unsafe { (functions.wait_for_fences)(self.device.handle, fences.len() as u32, fences.as_ptr(), vk::TRUE, patience) };
            // A lost device uses nothing any more.
            if result != vk::Result::SUCCESS && result != vk::Result::ERROR_DEVICE_LOST {
                tracing::warn!(?result, "the GPU still works on the program's last copies; their memory stays in use");
                for entry in self.busy.drain(..) {
                    // Freeing what the GPU uses would crash the program.
                    std::mem::forget(entry);
                }
                return;
            }
        }
        // SAFETY: all of it is ours, and the GPU is done with it.  The pool
        // takes its buffers with it.
        unsafe {
            for entry in self.busy.iter().chain(&self.idle) {
                (functions.destroy_fence)(self.device.handle, entry.fence, std::ptr::null());
            }
            (functions.destroy_command_pool)(self.device.handle, self.pool, std::ptr::null());
        }
    }
}
