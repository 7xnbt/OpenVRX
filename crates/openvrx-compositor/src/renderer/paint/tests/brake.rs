//! Holds the graphics card up, for tests of what others do meanwhile.

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D11::ID3D11Fence;

use crate::gpu::{handle, AdapterChoice, Gpu, SharedFence};

/// Holds the graphics card up: it goes on with what it has already, and what
/// comes after that waits.
pub struct Brake {
    gpu: Gpu,
    fence: SharedFence,
    other: Gpu,
    /// The same fence on the other device, which isn't held up.
    theirs: ID3D11Fence,
    value: u64,
    /// Lets go at the end, whatever happens.
    _rescue: Sender<()>,
}

impl Brake {
    /// If the test is stuck for so long, the card goes on by itself.
    pub const PATIENCE: Duration = Duration::from_secs(10);

    /// For the card of this device.  It isn't held up yet.
    pub fn new(gpu: &Gpu) -> Self {
        let fence = gpu.create_shared_fence().expect("a fence");
        let other = Gpu::new(AdapterChoice::Luid(gpu.luid), false).expect("a second device");
        let mut theirs = None;
        // SAFETY: plain COM call with the handle of a fence that exists.
        unsafe { other.device.OpenSharedFence(handle(fence.handle()), &mut theirs) }.expect("the fence opens");
        let (rescue, over) = channel::<()>();
        let (device, name) = (Gpu::new(AdapterChoice::Luid(gpu.luid), false).expect("a third device"), fence.handle());
        std::thread::spawn(move || {
            let mut fence: Option<ID3D11Fence> = None;
            // SAFETY: plain COM calls; the handle exists as long as the test
            // runs, and the context is this thread's own.
            unsafe { device.device.OpenSharedFence(handle(name), &mut fence) }.expect("the fence opens");
            if over.recv_timeout(Self::PATIENCE) == Err(RecvTimeoutError::Timeout) {
                unsafe {
                    device.context.Signal(&fence.expect("a fence"), u64::from(u32::MAX)).expect("the device can signal");
                    device.context.Flush();
                }
            }
        });
        Self { gpu: gpu.clone(), fence, other, theirs: theirs.expect("a fence"), value: 0, _rescue: rescue }
    }

    /// What the device does from now on waits.
    pub fn hold(&mut self) {
        self.value += 1;
        // SAFETY: plain COM call on the context of this thread.
        unsafe { self.gpu.context.Wait(&self.fence.fence, self.value) }.expect("the card can wait");
    }

    /// Let the card go on.
    pub fn release(&self) {
        // SAFETY: plain COM calls on the context of this thread.
        unsafe {
            self.other.context.Signal(&self.theirs, self.value).expect("the other device can signal");
            self.other.context.Flush();
        }
    }
}
