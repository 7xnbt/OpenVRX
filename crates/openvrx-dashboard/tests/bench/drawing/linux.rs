//! Programs that draw with Vulkan.

use openvrx_client::graphics::vulkan::{Vulkan, VulkanHandles};
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::Session;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu, Target};
use openvrx_vulkan::ash::vk::{Format, Handle, Image as RawImage, ImageUsageFlags as Usage};
use openvrx_vulkan::{Image, ImageRequest, Use};

/// What a program tells the client library about.
pub type Graphics = Vulkan;

/// A program's device on the compositor's card.
pub fn open(session: &Session) -> (Gpu, Graphics) {
    let number = session.link().display().and_then(|d| d.adapter_luid).expect("the compositor's card");
    let gpu = Gpu::new(Adapter::Luid(number)).unwrap();
    let device = gpu.context.device();
    let handles = VulkanHandles {
        instance: device.instance().raw().handle(),
        physical_device: device.card().raw,
        device: device.raw().handle(),
        queue: *device.queue(),
        queue_family: device.queue_family(),
    };
    // SAFETY: the tests drop a program's graphics before its device.
    let graphics = unsafe { Vulkan::new(handles) }.expect("a usable device");
    graphics.import_fence(session.take_fence().unwrap()).unwrap();
    (gpu, graphics)
}

/// Put a picture into the first image of a chain.
pub fn put(gpu: &Gpu, chain: &OpenSwapchain, canvas: &Canvas) {
    let asked = chain.swapchain.request();
    let usage = Usage::COLOR_ATTACHMENT | Usage::SAMPLED | Usage::TRANSFER_SRC | Usage::TRANSFER_DST;
    let request = ImageRequest { mips: asked.mip_count, ..ImageRequest::new([asked.width, asked.height], Format::R8G8B8A8_SRGB, usage) };
    let raw = RawImage::from_raw(chain.images.native()[0]);
    // SAFETY: the program has the image, in the layout to draw into, until the
    // chain is gone, which waits for the card.
    let image = unsafe { Image::of_somebody(gpu.context.device(), raw, &request, Use::Target) };
    gpu.publish(canvas, &Target::new(&image).unwrap());
    gpu.context.ready_for(&image, Use::Target);
    gpu.context.flush().unwrap();
}
