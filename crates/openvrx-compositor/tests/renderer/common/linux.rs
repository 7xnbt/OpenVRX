//! Programs that draw with Vulkan.

use std::sync::{Arc, Mutex};

use openvrx_client::graphics::vulkan::{Vulkan, VulkanHandles};
use openvrx_client::graphics::OpenSwapchain;
use openvrx_compositor::api::MirrorTexture;
use openvrx_ipc::descriptors::{fetch, pass};
use openvrx_ipc::protocol::{endpoint, Endpoint};
use openvrx_vulkan::ash::vk::{Format, Handle, Image as RawImage, ImageUsageFlags};
use openvrx_vulkan::{share, CardChoice, Context, Device, DeviceRequest, Image, ImageRequest, Instance, InstanceRequest, Place, Use};

use super::{Drawing, SECOND};

/// What a program tells the client library about.
pub type Graphics = Vulkan;

/// A program's device.
pub struct Card {
    context: Arc<Context>,
    /// The pixels of the last picture.
    pixels: Mutex<Vec<u8>>,
}

fn context(number: u64) -> Arc<Context> {
    let instance = Instance::new(&InstanceRequest { name: c"openvrx test program", ..Default::default() }).expect("Vulkan");
    let device = Device::open(&instance, CardChoice::Number(number), &DeviceRequest::default()).expect("the compositor's card");
    Context::new(&device).expect("a context")
}

/// A linear colour as an image keeps it.
fn encoded(color: [f32; 4]) -> [u8; 4] {
    let gamma = |c: f32| if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    let [r, g, b, a] = color;
    [gamma(r), gamma(g), gamma(b), a].map(|c| (c * 255.0).round() as u8)
}

impl Card {
    /// The one with this number.
    pub fn open(number: u64) -> (Self, Graphics) {
        let context = context(number);
        let device = context.device();
        let handles = VulkanHandles {
            instance: device.instance().raw().handle(),
            physical_device: device.card().raw,
            device: device.raw().handle(),
            queue: *device.queue(),
            queue_family: device.queue_family(),
        };
        // SAFETY: a program drops its graphics before its card.
        let graphics = unsafe { Vulkan::new(handles) }.expect("a usable device");
        (Self { context, pixels: Mutex::default() }, graphics)
    }

    /// Have the card start with what it has so far.
    pub fn flush(&self) {
        self.context.flush().expect("the card has it");
    }

    /// Draw into an image that the program has.
    pub fn paint(&self, _: &Graphics, chain: &OpenSwapchain, image: u32, slice: u32, (ground, patches): Drawing) {
        let asked = chain.swapchain.request();
        let [width, height] = [asked.width, asked.height];
        let mut pixels = self.pixels.lock().expect("nobody has failed");
        pixels.clear();
        pixels.extend(encoded(ground).repeat((width * height) as usize));
        for ([left, top, right, bottom], color) in patches {
            let color = encoded(*color);
            let [left, right] = [left, right].map(|x| (*x).clamp(0, width as i32) as usize * 4);
            for row in pixels.chunks_exact_mut(width as usize * 4).take((*bottom).max(0) as usize).skip((*top).max(0) as usize) {
                row[left..right.max(left)].as_chunks_mut::<4>().0.fill(color);
            }
        }
        self.put(chain, image, slice, &pixels);
    }

    /// Put pixels into an image that the program has.
    pub fn put(&self, chain: &OpenSwapchain, image: u32, slice: u32, pixels: &[u8]) {
        let asked = chain.swapchain.request();
        let [width, height] = [asked.width, asked.height];
        let usage = ImageUsageFlags::COLOR_ATTACHMENT | ImageUsageFlags::TRANSFER_DST;
        let request = ImageRequest { layers: asked.array_size, ..ImageRequest::new([width, height], Format::R8G8B8A8_SRGB, usage) };
        let raw = RawImage::from_raw(chain.images.native()[image as usize]);
        // SAFETY: the program has the image, in the layout to draw into, until the
        // chain is gone, which waits for the card.
        let image = unsafe { Image::of_somebody(self.context.device(), raw, &request, Use::Target) };
        self.context.upload(&image, Place::layer(slice), [width, height], pixels, width as usize * 4);
        self.context.ready_for(&image, Use::Target);
        self.flush();
    }
}

/// A pixel of an eye's mirror texture, read by a device of its own.
pub fn pixel_of(card: u64, mirror: &MirrorTexture, [x, y]: [usize; 2]) -> [u8; 4] {
    let context = context(card);
    let remote = pass(std::process::id(), mirror.handle).expect("it is offered");
    let Endpoint::Unix(socket) = endpoint() else { panic!("the runtime listens on a socket") };
    let texture = share::open(context.device(), fetch(&socket, remote, SECOND).expect("it arrives")).expect("it opens");
    assert_eq!(texture.size(), mirror.size);
    let place = Place { at: [x as u32, y as u32], ..Place::default() };
    context.read(&texture, place, [1, 1]).expect("it can be read").try_into().expect("four bytes")
}
