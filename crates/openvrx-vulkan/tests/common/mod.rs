//! A card to try things on: Mesa's software renderer on Linux, which is all
//! that machines without a graphics card have, and the first card on Windows.

use std::sync::Arc;

use openvrx_vulkan::ash::vk;
use openvrx_vulkan::{CardChoice, Context, Device, DeviceRequest, Image, ImageRequest, Instance, InstanceRequest, Place, View, ViewRequest};

pub const PLAIN: vk::Format = vk::Format::R8G8B8A8_UNORM;
pub const GAMMA: vk::Format = vk::Format::R8G8B8A8_SRGB;

pub struct Bench {
    pub device: Arc<Device>,
    pub context: Arc<Context>,
}

impl Bench {
    /// `None` when there is no Vulkan here.  On Linux there has to be, or
    /// nothing would be tested and nobody would notice.
    pub fn new() -> Option<Self> {
        // Programs that record or draw over games hook themselves into every
        // Vulkan program.  Some of them crash when a device isn't given at the
        // first attempt, which happens here when the driver refuses the rank.
        #[cfg(windows)]
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        // The validation layer also looks for missing barriers.
        std::env::set_var("VK_LAYER_VALIDATE_SYNC", "1");
        let request = InstanceRequest { name: c"openvrx test", debug: true, ..Default::default() };
        let choice = if cfg!(target_os = "linux") { CardChoice::Software } else { CardChoice::First };
        let opened = Instance::new(&request).and_then(|instance| Device::open(&instance, choice, &DeviceRequest { first: true, ..Default::default() }));
        match opened {
            Ok(device) => Some(Self { context: Context::new(&device).expect("a context"), device }),
            Err(error) if cfg!(target_os = "linux") => panic!("{error}"),
            Err(error) => {
                println!("skipped: {error}");
                None
            }
        }
    }

    /// An image to draw to, to look at and to read.
    pub fn image(&self, size: [u32; 2]) -> Arc<Image> {
        use vk::ImageUsageFlags as Usage;
        let usage = Usage::COLOR_ATTACHMENT | Usage::SAMPLED | Usage::TRANSFER_SRC | Usage::TRANSFER_DST;
        Image::new(&self.device, &ImageRequest { other_views: true, ..ImageRequest::new(size, PLAIN, usage) }).expect("an image")
    }

    pub fn view(&self, image: &Arc<Image>, format: vk::Format) -> View {
        View::new(image, &ViewRequest::plain(image, format)).expect("a view")
    }

    /// All pixels of the first level.
    pub fn pixels(&self, image: &Arc<Image>) -> Vec<[u8; 4]> {
        let bytes = self.context.read(image, Place::default(), image.size()).expect("pixels");
        bytes.chunks_exact(4).map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]]).collect()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        self.context.finish().expect("nothing is left undone");
        match self.device.instance().complaints() {
            Some(complaints) => assert!(complaints.is_empty(), "the validation layer found: {complaints:#?}"),
            None => println!("nobody looked for mistakes: the validation layer isn't installed"),
        }
    }
}
