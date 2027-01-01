//! With events of Vulkan that the processor sets.

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openvrx_vulkan::ash::vk;
use openvrx_vulkan::Device;

use crate::gpu::Gpu;
use crate::renderer::reports::lock;

/// What the card waits for.
struct Events {
    device: Arc<Device>,
    /// One each time it is held up.
    all: Mutex<Vec<vk::Event>>,
}

impl Events {
    fn set(&self) {
        for event in lock(&self.all).iter() {
            // SAFETY: plain call; events are destroyed only with this.
            unsafe { self.device.raw().set_event(*event) }.expect("an event can be set");
        }
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.set();
        // An error means that the card does nothing any more.
        let _ = self.device.wait_idle();
        for event in lock(&self.all).drain(..) {
            // SAFETY: the card is done with everything.
            unsafe { self.device.raw().destroy_event(event, None) };
        }
    }
}

/// Holds the graphics card up: it goes on with what it has already, and what
/// comes after that waits.
pub struct Brake {
    gpu: Gpu,
    events: Arc<Events>,
    /// Lets go at the end, whatever happens.
    _rescue: Sender<()>,
}

impl Brake {
    /// If the test is stuck for so long, the card goes on by itself.
    pub const PATIENCE: Duration = Duration::from_secs(10);

    /// For the card of this device.  It isn't held up yet.
    pub fn new(gpu: &Gpu) -> Self {
        let events = Arc::new(Events { device: Arc::clone(&gpu.device), all: Mutex::default() });
        let (rescue, over) = channel::<()>();
        let held = Arc::clone(&events);
        std::thread::spawn(move || {
            if over.recv_timeout(Self::PATIENCE) == Err(RecvTimeoutError::Timeout) {
                held.set();
            }
        });
        Self { gpu: gpu.clone(), events, _rescue: rescue }
    }

    /// What the device does from now on waits.
    pub fn hold(&mut self) {
        // SAFETY: plain call; the result is checked.
        let event = unsafe { self.gpu.device.raw().create_event(&vk::EventCreateInfo::default(), None) }.expect("an event");
        lock(&self.events.all).push(event);
        let (from, to) = (vk::PipelineStageFlags::HOST, vk::PipelineStageFlags::ALL_COMMANDS);
        // SAFETY: the event stays until the card is done with everything.
        unsafe { self.gpu.context.with_commands(|calls, commands| calls.cmd_wait_events(commands, &[event], from, to, &[], &[], &[])) };
    }

    /// Let the card go on.
    pub fn release(&self) {
        self.events.set();
    }
}
