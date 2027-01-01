//! Images that other processes have too.
//!
//! The runtime allocates them, and programs open them.  An image goes to a
//! program as an opaque descriptor, and Vulkan only opens it for somebody who
//! describes it exactly as it was made: a [`Layout`] says that, and travels with
//! the descriptor ([`openvrx_ipc::descriptors`]).
//!
//! While nobody uses a shared image it lies as shader programs look at it
//! (`SHADER_READ_ONLY_OPTIMAL`) and belongs to nobody
//! (`VK_QUEUE_FAMILY_EXTERNAL`).  Whoever uses it takes it back first and gives it
//! away afterwards; [`crate::context::Context`] does both.  Whose turn it is, the
//! runtime and the program settle by frame numbers.

use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::sync::Arc;

use ash::vk;
use openvrx_ipc::descriptors::{Contents, Parcel};
use serde::{Deserialize, Serialize};

use crate::context::Context;
use crate::device::Device;
use crate::error::{Error, Result, Tried};
use crate::image::{Image, ImageRequest, State, Use};

const FILE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
/// Changes when a [`Layout`] means something else.
const VERSION: u32 = 1;

/// How an image was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    version: u32,
    /// [`crate::card::Card::number`].
    pub card: u64,
    /// [`crate::card::Card::driver_id`].
    pub driver: [u8; vk::UUID_SIZE],
    /// Its `VkFormat`.
    pub format: i32,
    /// Its `VkImageCreateFlags`.
    pub flags: u32,
    /// Its `VkImageUsageFlags`.
    pub usage: u32,
    /// Width and height.
    pub size: [u32; 2],
    /// Slices.
    pub layers: u32,
    /// Mip levels.
    pub mips: u32,
    /// Bytes of its memory.
    pub bytes: u64,
    /// The kind of memory it is in.
    pub memory_type: u32,
}

impl Layout {
    fn request(&self) -> ImageRequest {
        ImageRequest {
            size: self.size,
            format: vk::Format::from_raw(self.format),
            layers: self.layers,
            mips: self.mips,
            samples: 1,
            usage: vk::ImageUsageFlags::from_raw(self.usage),
            other_views: vk::ImageCreateFlags::from_raw(self.flags).contains(vk::ImageCreateFlags::MUTABLE_FORMAT),
        }
    }

    /// The text that goes with the descriptor.
    pub fn to_text(&self) -> String {
        // Numbers and lists of numbers can always be written.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Read that text.
    pub fn from_text(text: &str) -> Result<Self> {
        let layout: Self = serde_json::from_str(text).map_err(|error| Error::refused(format!("a shared texture came without its description: {error}")))?;
        if layout.version != VERSION {
            return Err(Error::refused("the runtime describes its textures in another way: it has another version than this library"));
        }
        // What this crate makes has no other flags, and an image that is made
        // with others isn't the same one.
        if layout.request().flags().as_raw() != layout.flags {
            return Err(Error::refused(format!("a shared texture has the unknown flags {:#x}", layout.flags)));
        }
        Ok(layout)
    }
}

/// Whether the device can share such an image, and if not, why.
pub fn can_share(device: &Device, request: &ImageRequest) -> Result<()> {
    device.memory_files()?;
    let mut outside = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(FILE);
    let asked = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(request.format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(request.usage)
        .flags(request.flags())
        .push_next(&mut outside);
    let mut sharing = vk::ExternalImageFormatProperties::default();
    let mut found = vk::ImageFormatProperties2::default().push_next(&mut sharing);
    // SAFETY: the card belongs to the instance, and all structures outlive the
    // call.
    let result = unsafe { device.instance().raw().get_physical_device_image_format_properties2(device.card().raw, &asked, &mut found) };
    device.noted(result).tried("asking for a format that can be shared")?;
    let most = found.image_format_properties;
    let features = sharing.external_memory_properties.external_memory_features;
    let both = vk::ExternalMemoryFeatureFlags::EXPORTABLE | vk::ExternalMemoryFeatureFlags::IMPORTABLE;
    if !features.contains(both) {
        return Err(Error::refused(format!("{} doesn't share images in {:?}", device.card().name, request.format)));
    }
    let extent = most.max_extent;
    if request.size[0] > extent.width || request.size[1] > extent.height || request.layers > most.max_array_layers || request.mips > most.max_mip_levels {
        return Err(Error::refused(format!("{} has no images like {request:?}", device.card().name)));
    }
    Ok(())
}

/// Allocate images that other processes can open.  They are transparent black, or
/// distance 0.  Waits for the card.
pub fn allocate(context: &Context, request: &ImageRequest, count: u32) -> Result<Vec<(Arc<Image>, Parcel)>> {
    can_share(context.device(), request)?;
    // Everything can be filled and copied, whatever else is asked for.
    let request = &ImageRequest { usage: request.usage | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC, ..*request };
    let images = (0..count).map(|_| allocate_one(context.device(), request)).collect::<Result<Vec<_>>>()?;
    for (image, _) in &images {
        context.fill(image, [0.0; 4]);
        // From now on it changes hands: whoever opens it takes it from there.
        context.give_back(image, Use::CopyTo);
    }
    context.finish()?;
    Ok(images)
}

fn allocate_one(device: &Arc<Device>, request: &ImageRequest) -> Result<(Arc<Image>, Parcel)> {
    let calls = device.raw();
    let mut outside = vk::ExternalMemoryImageCreateInfo::default().handle_types(FILE);
    let described = request.describe().push_next(&mut outside);
    // SAFETY: the descriptions outlive the calls; `Image::bind` destroys what was
    // made when something fails.
    unsafe {
        let raw = device.noted(calls.create_image(&described, None)).tried("making a shared image")?;
        let needs = calls.get_image_memory_requirements(raw);
        let mut kind = 0;
        let memory = (|| {
            kind = device.memory_type(needs.memory_type_bits, vk::MemoryPropertyFlags::empty(), vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
            let mut only = vk::MemoryDedicatedAllocateInfo::default().image(raw);
            let mut shared = vk::ExportMemoryAllocateInfo::default().handle_types(FILE);
            let wanted = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind).push_next(&mut only).push_next(&mut shared);
            device.noted(calls.allocate_memory(&wanted, None)).tried("allocating memory for a shared image")
        })();
        let memory_handle = memory.as_ref().ok().copied();
        let image = Image::bind(device, raw, memory, request, true)?;
        // Nothing has given it away yet: it is new.
        *image.state() = State { used: Use::Nothing, given_away: false };
        let about = vk::MemoryGetFdInfoKHR::default().memory(memory_handle.unwrap_or_default()).handle_type(FILE);
        let file = device.noted(device.memory_files()?.get_memory_fd(&about)).tried("sharing the memory of an image")?;
        let file = OwnedFd::from_raw_fd(file);
        let layout = Layout {
            version: VERSION,
            card: device.card().number,
            driver: device.card().driver_id,
            format: request.format.as_raw(),
            flags: request.flags().as_raw(),
            usage: request.usage.as_raw(),
            size: request.size,
            layers: request.layers,
            mips: request.mips,
            bytes: needs.size,
            memory_type: kind,
        };
        let parcel = Parcel::new(file, layout.to_text()).map_err(|error| Error::refused(format!("a texture can't be passed on: {error}")))?;
        Ok((image, parcel))
    }
}

/// Open an image that another process has allocated.
pub fn open(device: &Arc<Device>, contents: Contents) -> Result<Arc<Image>> {
    device.memory_files()?;
    let layout = Layout::from_text(&contents.about)?;
    let card = device.card();
    if layout.card != card.number {
        return Err(Error::refused(format!(
            "the program draws with {}, and the headset's pictures are made on another graphics card. Both have to use the same one",
            card.name
        )));
    }
    if layout.driver != card.driver_id {
        return Err(Error::refused(format!(
            "the program uses another Vulkan driver for {} than OpenVRX ({}), so they can't share textures",
            card.name, card.driver
        )));
    }
    let request = layout.request();
    let mut outside = vk::ExternalMemoryImageCreateInfo::default().handle_types(FILE);
    let described = request.describe().push_next(&mut outside);
    let calls = device.raw();
    // SAFETY: the descriptions outlive the calls; `Image::bind` destroys what was
    // made when something fails.  Vulkan owns the file once it is imported, and
    // only then.
    unsafe {
        let raw = device.noted(calls.create_image(&described, None)).tried("making an image for a shared one")?;
        let needs = calls.get_image_memory_requirements(raw);
        let memory = (|| {
            if needs.size > layout.bytes || needs.memory_type_bits & 1u32.checked_shl(layout.memory_type).unwrap_or(0) == 0 {
                return Err(Error::refused(format!(
                    "the driver wants {} bytes in one of {:#x} for a shared image that has {} in {}",
                    needs.size, needs.memory_type_bits, layout.bytes, layout.memory_type
                )));
            }
            let file = contents.descriptor.into_raw_fd();
            let mut only = vk::MemoryDedicatedAllocateInfo::default().image(raw);
            let mut shared = vk::ImportMemoryFdInfoKHR::default().handle_type(FILE).fd(file);
            let wanted =
                vk::MemoryAllocateInfo::default().allocation_size(layout.bytes).memory_type_index(layout.memory_type).push_next(&mut only).push_next(&mut shared);
            device.noted(calls.allocate_memory(&wanted, None)).tried("opening a shared image").map_err(|error| {
                drop(OwnedFd::from_raw_fd(file));
                error
            })
        })();
        Image::bind(device, raw, memory, &request, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            version: VERSION,
            card: u64::MAX - 1,
            driver: [7; 16],
            format: vk::Format::R8G8B8A8_UNORM.as_raw(),
            flags: vk::ImageCreateFlags::MUTABLE_FORMAT.as_raw(),
            usage: 0x17,
            size: [2016, 2240],
            layers: 2,
            mips: 1,
            bytes: 1 << 33,
            memory_type: 7,
        }
    }

    #[test]
    fn a_description_survives_the_way() {
        let text = layout().to_text();
        assert!(text.len() < 1000, "{text}");
        assert_eq!(Layout::from_text(&text).unwrap(), layout());
        assert_eq!(layout().request().size, [2016, 2240]);
    }

    #[test]
    fn what_isnt_understood_is_refused() {
        assert!(Layout::from_text("").is_err());
        let newer = Layout { version: VERSION + 1, ..layout() };
        assert!(Layout::from_text(&newer.to_text()).unwrap_err().to_string().contains("another version"));
        let protected = Layout { flags: 0x808, ..layout() };
        assert!(Layout::from_text(&protected.to_text()).unwrap_err().to_string().contains("0x808"));
    }

    /// The software renderer doesn't care who owns an image and how it lies;
    /// graphics cards do.
    #[test]
    fn a_shared_image_belongs_to_nobody_between_two_uses() {
        let context = crate::context::tests::context().unwrap();
        let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::COLOR_ATTACHMENT;
        let request = ImageRequest::new([8, 8], vk::Format::R8G8B8A8_UNORM, usage);
        let (image, _) = allocate(&context, &request, 1).unwrap().remove(0);
        let nobodys = State { used: Use::Look, given_away: true };
        assert_eq!(*image.state(), nobodys, "a program takes it from there");
        context.read(&image, crate::context::Place::default(), [8, 8]).unwrap();
        assert_eq!(*image.state(), nobodys);
        // Work that is dropped has changed nothing.
        context.fill(&image, [1.0; 4]);
        context.fail(Error::refused("a test"));
        assert!(context.flush().is_err());
        assert_eq!(*image.state(), nobodys);
    }
}
