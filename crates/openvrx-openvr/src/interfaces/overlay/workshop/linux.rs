//! A graphics device of the library's own, for pictures that are on none of
//! the program's: pixels and files.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard};

use ash::vk::{self, Handle as _};
use openvrx_client::handles::Handle;
use openvrx_ipc::descriptors::Contents;
use openvrx_vulkan::{share, CardChoice, Context, Device, DeviceRequest, Error, Image, ImageRequest, Instance, InstanceRequest, Place, Use};

use crate::program::lock;
use crate::types::{texture_kind, VulkanTexture};

type Result<T> = std::result::Result<T, Error>;

/// A texture of the workshop.
pub struct Painting {
    image: Arc<Image>,
    texture: Box<VulkanTexture>,
}

/// What programs would say such a texture is.
pub const PAINTING: i32 = texture_kind::VULKAN;

/// The texture as programs hand theirs over.
pub fn address_of(painting: &Painting) -> *mut c_void {
    std::ptr::from_ref(&*painting.texture).cast_mut().cast()
}

/// The device, on the graphics card that the headset is connected to.
pub struct Workshop {
    context: Arc<Context>,
    busy: Mutex<()>,
}

/// Pixels that were read back: eight bits each of red, green, blue, alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    /// Width and height.
    pub size: [u32; 2],
    /// Row by row from the top.
    pub bytes: Vec<u8>,
}

/// The devices of this process, with the cards that were asked for.
///
/// They stay until it ends.  What programs hand over is remembered along with
/// its Vulkan device, and nothing would tell when that one is gone; and drivers
/// don't like it when somebody starts and ends Vulkan again and again.
static CONTEXTS: Mutex<Vec<(Option<u64>, Arc<Context>)>> = Mutex::new(Vec::new());

fn context_on(card: Option<u64>) -> Result<Arc<Context>> {
    let mut contexts = lock(&CONTEXTS);
    if let Some((_, context)) = contexts.iter().rev().find(|(of, context)| *of == card && !context.device().is_lost()) {
        return Ok(Arc::clone(context));
    }
    let instance = Instance::new(&InstanceRequest { name: c"OpenVRX overlays", ..Default::default() })?;
    let device = Device::open(&instance, card.map_or(CardChoice::First, CardChoice::Number), &DeviceRequest::default())?;
    let context = Context::new(&device)?;
    contexts.push((card, Arc::clone(&context)));
    Ok(context)
}

impl Workshop {
    /// Make one on the graphics card with this number, or the first one.
    pub fn new(card: Option<u64>) -> Result<Self> {
        Ok(Self { context: context_on(card)?, busy: Mutex::new(()) })
    }

    /// Whoever does several things in a row holds this.
    pub fn reserve(&self) -> MutexGuard<'_, ()> {
        lock(&self.busy)
    }

    /// A texture with these pixels.
    pub fn paint(&self, width: u32, height: u32, pixels: &[u8]) -> Result<Painting> {
        if pixels.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            return Err(Error::refused(format!("{} bytes aren't {width} x {height} pixels", pixels.len())));
        }
        let most = self.context.device().limits().max_image_dimension2_d;
        if width > most || height > most {
            return Err(Error::refused(format!("the graphics card has no pictures larger than {most} pixels")));
        }
        let usage = vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC;
        let image = Image::new(self.context.device(), &ImageRequest::new([width, height], vk::Format::R8G8B8A8_UNORM, usage))?;
        // The queue takes work from one thread at a time.
        let _ours = self.reserve();
        self.context.upload(&image, Place::default(), [width, height], pixels, width as usize * 4);
        // That is how OpenVR wants textures.
        self.context.ready_for(&image, Use::CopyFrom);
        self.context.flush()?;
        Ok(self.painting(image))
    }

    fn painting(&self, image: Arc<Image>) -> Painting {
        let device = self.context.device();
        let request = image.request();
        let texture = VulkanTexture {
            image: image.raw().as_raw(),
            device: device.raw().handle().as_raw() as *mut c_void,
            physical_device: device.card().raw.as_raw() as *mut c_void,
            instance: device.instance().raw().handle().as_raw() as *mut c_void,
            queue: device.queue().as_raw() as *mut c_void,
            queue_family: device.queue_family(),
            width: request.size[0],
            height: request.size[1],
            format: request.format.as_raw() as u32,
            samples: request.samples,
        };
        Painting { image, texture: Box::new(texture) }
    }

    /// Open a texture of the runtime.
    pub fn open_from_runtime(&self, handle: &Handle) -> Result<Painting> {
        let descriptor = handle.descriptor.try_clone().map_err(|error| Error::refused(format!("cannot open a shared texture: {error}")))?;
        let image = share::open(self.context.device(), Contents { descriptor, about: handle.about.clone() })?;
        Ok(self.painting(image))
    }

    /// Wait until the graphics card has done everything it was asked to do, also
    /// what came to the queue past the context.
    pub fn finish(&self) -> Result<()> {
        // Work of the context's own, even if it is empty, ends after all that.
        // SAFETY: nothing is recorded.
        unsafe { self.context.with_commands(|_, _| {}) };
        self.context.finish()
    }

    /// What is in a texture with eight bits per colour.
    pub fn read(&self, painting: &Painting) -> Result<Pixels> {
        let image = &painting.image;
        let blue_first = match image.request().format {
            vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => false,
            vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB => true,
            other => return Err(Error::refused(format!("only pictures with eight bits per colour can be read, and not {other:?}"))),
        };
        let mut bytes = self.context.read(image, Place::default(), image.size())?;
        if blue_first {
            bytes.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
        }
        Ok(Pixels { size: image.size(), bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_come_back_as_they_were() {
        let instance = Instance::new(&InstanceRequest { name: c"test", ..Default::default() }).unwrap();
        let card = instance.card(CardChoice::Software).unwrap().number;
        let workshop = Workshop::new(Some(card)).unwrap();
        let pixels: Vec<u8> = (0..5 * 3 * 4).collect();
        let painting = workshop.paint(5, 3, &pixels).unwrap();
        workshop.finish().unwrap();
        assert_eq!(workshop.read(&painting).unwrap(), Pixels { size: [5, 3], bytes: pixels.clone() });
        assert!(workshop.paint(5, 4, &pixels).is_err(), "there are too few");
        let again = Workshop::new(Some(card)).unwrap();
        assert!(Arc::ptr_eq(&workshop.context, &again.context), "one device is enough");
        assert!(Workshop::new(Some(card ^ 1)).is_err(), "there is no such card");
    }
}
