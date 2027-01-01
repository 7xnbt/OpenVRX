//! Tells the runtime when the card has finished a program's frame.
//!
//! See [`openvrx_ipc::finished`] for why this isn't a semaphore that both share.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use ash::vk;
use openvrx_ipc::finished::Finished;

use crate::device::Device;
use crate::error::{Error, Result, Tried};

/// How long the thread waits at a time, in nanoseconds.
const A_WHILE: u64 = 1_000_000_000;

/// Fences that can be used again.
type Free = Mutex<Vec<vk::Fence>>;

/// Waits for the card in a thread of its own.
pub struct Announcer {
    device: Arc<Device>,
    /// None only while this is dropped.
    waiting: Option<Sender<(vk::Fence, u64)>>,
    free: Arc<Free>,
    thread: Option<JoinHandle<()>>,
}

fn wait(device: &Device, finished: &Finished, waiting: &Receiver<(vk::Fence, u64)>, free: &Free) {
    let mut lost = false;
    // The rest is still waited for when the announcer is dropped, so that nobody
    // destroys a fence that the card has yet to signal.
    while let Ok((fence, number)) = waiting.recv() {
        while !lost {
            // SAFETY: the fence is destroyed only when this thread has ended.
            match device.noted(unsafe { device.raw().wait_for_fences(&[fence], true, A_WHILE) }) {
                Ok(()) => {
                    finished.reached(number);
                    break;
                }
                Err(vk::Result::TIMEOUT) => tracing::debug!(number, "the graphics card needs very long for a frame"),
                Err(error) => {
                    // The runtime goes on showing the last finished frame.
                    tracing::error!(?error, number, "the program's frames can't be waited for any more");
                    lost = true;
                }
            }
        }
        if !lost {
            // SAFETY: the card is done with it, and nobody else has it.
            if device.noted(unsafe { device.raw().reset_fences(&[fence]) }).is_err() {
                lost = true;
            }
        }
        free.lock().unwrap_or_else(PoisonError::into_inner).push(fence);
    }
}

impl Announcer {
    /// Announce what is finished on this device's queue in `finished`.
    pub fn new(device: &Arc<Device>, finished: Finished) -> Result<Self> {
        let (sender, receiver) = channel();
        let free: Arc<Free> = Arc::default();
        let thread = std::thread::Builder::new()
            .name("openvrx-finished".into())
            .spawn({
                let (device, free) = (Arc::clone(device), Arc::clone(&free));
                move || wait(&device, &finished, &receiver, &free)
            })
            .map_err(|error| Error::refused(format!("cannot start a thread: {error}")))?;
        Ok(Self { device: Arc::clone(device), waiting: Some(sender), free, thread: Some(thread) })
    }

    /// Once the card has done everything that was handed to the device's queue so
    /// far, the runtime learns that `number` is finished.  Numbers go up.
    pub fn signal(&self, number: u64) -> Result<()> {
        if self.device.is_lost() {
            return Err(vk::Result::ERROR_DEVICE_LOST).tried("announcing a finished frame");
        }
        let calls = self.device.raw();
        let known = self.free.lock().unwrap_or_else(PoisonError::into_inner).pop();
        // SAFETY: plain calls; the fence is new or was reset, and the thread gets
        // it only when the card will signal it.
        unsafe {
            let fence = match known {
                Some(fence) => fence,
                None => self.device.noted(calls.create_fence(&vk::FenceCreateInfo::default(), None)).tried("making a fence")?,
            };
            let queue = self.device.queue();
            if let Err(error) = self.device.noted(calls.queue_submit(*queue, &[], fence)) {
                calls.destroy_fence(fence, None);
                return Err(error).tried("announcing a finished frame");
            }
            drop(queue);
            let sent = self.waiting.as_ref().is_some_and(|waiting| waiting.send((fence, number)).is_ok());
            if !sent {
                return Err(Error::refused("the thread that announces finished frames has ended"));
            }
        }
        Ok(())
    }
}

impl Drop for Announcer {
    /// Waits for the last frame.
    fn drop(&mut self) {
        self.waiting = None;
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("the thread that announces finished frames has crashed");
            }
        }
        for fence in self.free.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            // SAFETY: the thread that waited for it has ended.
            unsafe { self.device.raw().destroy_fence(fence, None) };
        }
    }
}
