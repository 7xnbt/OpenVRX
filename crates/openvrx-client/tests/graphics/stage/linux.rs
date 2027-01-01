//! The compositor's side with Vulkan.

use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_client::handles::{Fence, Handle};
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_ipc::descriptors::Contents;
use openvrx_ipc::finished::Finished;
use openvrx_vulkan::{formats, share, CardChoice, Context, Device, DeviceRequest, Image, Instance, InstanceRequest, Place};

use super::{Picture, PATIENCE};

/// A texture of the runtime as this side has it.
pub type Texture = Arc<Image>;

/// Reads textures with a Vulkan device of its own, as the compositor would.
pub struct Reader {
    context: Arc<Context>,
    finished: Finished,
}

impl Reader {
    pub fn new(adapter: AdapterChoice, fence: &Fence) -> Self {
        assert_eq!(adapter, AdapterChoice::Software, "these tests need no graphics card");
        let instance = Instance::new(&InstanceRequest { name: c"openvrx test", ..Default::default() }).expect("Vulkan");
        let device = Device::open(&instance, CardChoice::Software, &DeviceRequest::default()).expect("a device to read with");
        let finished = fence.try_clone().expect("the number opens").into_number();
        Self { context: Context::new(&device).expect("a context"), finished }
    }

    /// Wait until the program's GPU work before signal `value` is done.
    pub fn wait(&self, value: u64) {
        let deadline = Instant::now() + PATIENCE;
        while self.finished.number() < value {
            assert!(Instant::now() < deadline, "the number never reached {value}");
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    pub fn open(&self, image: &Handle) -> Texture {
        let descriptor = image.descriptor.try_clone().expect("another descriptor");
        share::open(self.context.device(), Contents { descriptor, about: image.about.clone() }).expect("the image opens")
    }

    /// Copy one mip level of one slice to the CPU.
    pub fn read(&self, texture: &Texture, mip: u32, slice: u32) -> Picture {
        let [width, height] = texture.size().map(|side| (side >> mip).max(1));
        let pixel_bytes = formats::bytes(texture.request().format).expect("a format of the list") as usize;
        let bytes = self.context.read(texture, Place { layer: slice, mip, at: [0, 0] }, [width, height]).expect("the pixels");
        Picture { width, height, pixel_bytes, bytes }
    }
}
