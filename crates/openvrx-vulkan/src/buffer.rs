//! Memory for vertices, constants and pixels on their way.

use std::ptr::NonNull;
use std::sync::Arc;

use ash::vk;

use crate::device::Device;
use crate::error::{Result, Tried};

/// Who uses a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Written once by this program and read by the card: vertices, constants,
    /// pixels to upload.
    ToCard,
    /// Written by the card and read by this program.
    FromCard,
}

/// A buffer that this program sees at all times.
pub struct Buffer {
    device: Arc<Device>,
    raw: vk::Buffer,
    memory: vk::DeviceMemory,
    at: NonNull<u8>,
    size: usize,
}

// SAFETY: the memory stays mapped until this is dropped, and it is only written
// through `write`, whose callers see to it that nobody else reads or writes that
// part.
unsafe impl Send for Buffer {}
// SAFETY: as above.
unsafe impl Sync for Buffer {}

impl Buffer {
    /// Allocate one of at least a byte.
    pub fn new(device: &Arc<Device>, size: usize, usage: vk::BufferUsageFlags, reach: Reach) -> Result<Self> {
        let size = size.max(1);
        let about = vk::BufferCreateInfo::default().size(size as u64).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE);
        let calls = device.raw();
        // SAFETY: the descriptions outlive the calls, and what was made is
        // destroyed when something after it fails.
        unsafe {
            let raw = device.noted(calls.create_buffer(&about, None)).tried("making a buffer")?;
            let made = (|| {
                let needs = calls.get_buffer_memory_requirements(raw);
                let needed = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
                let liked = match reach {
                    Reach::ToCard => vk::MemoryPropertyFlags::DEVICE_LOCAL,
                    // Reading memory that isn't cached is very slow.
                    Reach::FromCard => vk::MemoryPropertyFlags::HOST_CACHED,
                };
                let kind = device.memory_type(needs.memory_type_bits, needed, liked)?;
                let wanted = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind);
                let memory = match calls.allocate_memory(&wanted, None) {
                    // The card's memory that programs can write to may be small.
                    Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY) => {
                        let kind = device.memory_type(needs.memory_type_bits, needed, vk::MemoryPropertyFlags::empty())?;
                        calls.allocate_memory(&wanted.memory_type_index(kind), None)
                    }
                    other => other,
                };
                let memory = device.noted(memory).tried("allocating memory for a buffer")?;
                let mapped = calls.bind_buffer_memory(raw, memory, 0).and_then(|()| calls.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()));
                let mapped = mapped.and_then(|at| NonNull::new(at.cast::<u8>()).ok_or(vk::Result::ERROR_MEMORY_MAP_FAILED));
                device.noted(mapped).tried("mapping a buffer").map(|at| (memory, at)).inspect_err(|_| calls.free_memory(memory, None))
            })();
            match made {
                Ok((memory, at)) => Ok(Self { device: Arc::clone(device), raw, memory, at, size }),
                Err(error) => {
                    calls.destroy_buffer(raw, None);
                    Err(error)
                }
            }
        }
    }

    /// Allocate one with this content, for vertices or indices.
    pub fn with<T: Copy>(device: &Arc<Device>, data: &[T], usage: vk::BufferUsageFlags) -> Result<Arc<Self>> {
        let buffer = Self::new(device, std::mem::size_of_val(data), usage, Reach::ToCard)?;
        // SAFETY: nobody else knows the buffer yet, and it has room for `data`.
        // `T` may have gaps, whose content nobody looks at.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), buffer.at.as_ptr(), std::mem::size_of_val(data)) };
        Ok(Arc::new(buffer))
    }

    /// Write these from its beginning on, one after the other.  Returns whether it
    /// has room for them.
    ///
    /// Whoever holds the only `Arc` of a buffer ([`Arc::get_mut`]) can do so: the
    /// work of the card keeps one until it is done.
    pub fn fill<T: Copy>(&mut self, parts: &[&[T]]) -> bool {
        if parts.iter().map(|part| std::mem::size_of_val(*part)).sum::<usize>() > self.size {
            return false;
        }
        let mut at = 0;
        for part in parts {
            // SAFETY: nobody else has the buffer, and it has room for all of them.
            // `T` may have gaps, whose content nobody looks at.
            unsafe { std::ptr::copy_nonoverlapping(part.as_ptr().cast::<u8>(), self.at.as_ptr().add(at), std::mem::size_of_val(*part)) };
            at += std::mem::size_of_val(*part);
        }
        true
    }

    /// The buffer.
    pub fn raw(&self) -> vk::Buffer {
        self.raw
    }

    /// Its size in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Write bytes.
    ///
    /// # Safety
    /// Neither the card nor another thread uses that part meanwhile.
    pub(crate) unsafe fn write(&self, at: usize, data: &[u8]) {
        assert!(at.checked_add(data.len()).is_some_and(|end| end <= self.size), "{} bytes at {at} of {}", data.len(), self.size);
        std::ptr::copy_nonoverlapping(data.as_ptr(), self.at.as_ptr().add(at), data.len());
    }

    /// Read all of it.
    ///
    /// # Safety
    /// The card has finished writing to it.
    pub(crate) unsafe fn read(&self) -> &[u8] {
        std::slice::from_raw_parts(self.at.as_ptr(), self.size)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: the work of the card holds on to what it uses, so nobody uses
        // it any more.
        unsafe {
            self.device.raw().destroy_buffer(self.raw, None);
            self.device.raw().free_memory(self.memory, None);
        }
    }
}
