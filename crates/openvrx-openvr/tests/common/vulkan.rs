//! Programs that draw with Vulkan, on Mesa's software renderer.

use std::sync::{Arc, OnceLock};

use ash::vk::{self, Handle as _};
use openvrx_openvr::types::{color_space, texture_kind, Texture, VulkanTexture, VulkanTextureArray};
use openvrx_vulkan::{formats, CardChoice, Context, Device, DeviceRequest, Image, ImageRequest, Instance, InstanceRequest, Place, Use};

/// The program's device.  Programs leave VR before they destroy it, and tests
/// end in any order, so it just stays.
pub fn context() -> &'static Arc<Context> {
    static CONTEXT: OnceLock<Arc<Context>> = OnceLock::new();
    CONTEXT.get_or_init(|| {
        let instance = Instance::new(&InstanceRequest { name: c"openvrx test", ..Default::default() }).expect("Vulkan");
        let device = Device::open(&instance, CardChoice::Software, &DeviceRequest::default()).expect("Mesa's software renderer");
        Context::new(&device).expect("a context")
    })
}

/// A texture of the program, and what it says about it.
pub struct Picture {
    _image: Arc<Image>,
    data: Box<VulkanTextureArray>,
}

impl Picture {
    /// One with these bytes in each slice.
    pub fn new(size: [u32; 2], format: vk::Format, slices: &[Vec<u8>]) -> Self {
        let context = context();
        let drawn = match formats::is_depth(format) {
            true => vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            false => vk::ImageUsageFlags::COLOR_ATTACHMENT,
        };
        let usage = drawn | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        let request = ImageRequest { layers: slices.len() as u32, ..ImageRequest::new(size, format, usage) };
        let image = Image::new(context.device(), &request).expect("a texture");
        let row = (size[0] * formats::bytes(format).expect("a format with pixels")) as usize;
        for (slice, bytes) in slices.iter().enumerate() {
            context.upload(&image, Place::layer(slice as u32), size, bytes, row);
        }
        // As OpenVR wants it.  The library copies on the same queue later.
        context.ready_for(&image, Use::CopyFrom);
        context.flush().expect("the card takes the work");
        let device = context.device();
        let texture = VulkanTexture {
            image: image.raw().as_raw(),
            device: device.raw().handle().as_raw() as *mut _,
            physical_device: device.card().raw.as_raw() as *mut _,
            instance: device.instance().raw().handle().as_raw() as *mut _,
            queue: device.queue().as_raw() as *mut _,
            queue_family: device.queue_family(),
            width: size[0],
            height: size[1],
            format: format.as_raw() as u32,
            samples: 1,
        };
        Self { _image: image, data: Box::new(VulkanTextureArray { texture, index: 0, size: slices.len() as u32 }) }
    }

    /// What the program hands over: `VRVulkanTextureData_t`.
    pub fn given(&self) -> Texture {
        Texture { handle: (&raw const self.data.texture).cast_mut().cast(), kind: texture_kind::VULKAN, color_space: color_space::AUTO }
    }

    /// The same with `VRVulkanTextureArrayData_t`, for this slice.
    #[allow(dead_code)]
    pub fn array(&self, slice: u32) -> VulkanTextureArray {
        VulkanTextureArray { index: slice, ..*self.data }
    }
}

impl Drop for Picture {
    /// The library's copies may still be under way.
    fn drop(&mut self) {
        context().device().wait_idle().expect("the card finishes");
    }
}
