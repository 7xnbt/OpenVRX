//! Programs that draw with Vulkan.
//!
//! Everything goes through `vkGetInstanceProcAddr` of the `vulkan-1.dll` (or
//! `libvulkan.so.1`) the program has loaded, so that its own layers see what is done here.

mod commands;
mod device;
mod formats;
mod functions;
#[cfg_attr(target_os = "linux", path = "sharing/linux.rs")]
mod sharing;

use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::{Arc, Mutex, Weak};

use ash::vk;
use ash::vk::Handle as _;
use openvrx_core::display::PixelRect;
use openvrx_ipc::formats as shared_formats;
use openvrx_ipc::session::SwapchainRequest;

use self::commands::{Commands, Place, Used};
use self::device::{refuse, Device, Image};
pub use self::sharing::card_number;
use self::sharing::SessionFence;
use super::copying::{self, Kept, Texture};
use super::{GraphicsDevice, Source, SourceInfo, SwapchainImages};
use crate::connection::lock;
use crate::handles::{Fence, Handle};
use crate::ClientError;

/// What a program tells about its Vulkan device.
#[derive(Debug, Clone, Copy)]
pub struct VulkanHandles {
    /// Its instance.
    pub instance: vk::Instance,
    /// The graphics card.
    pub physical_device: vk::PhysicalDevice,
    /// Its device.
    pub device: vk::Device,
    /// The queue it draws on.
    pub queue: vk::Queue,
    /// Family of that queue.
    pub queue_family: u32,
}

/// An image of the program, for [`Source::texture`].  Vulkan can't be asked
/// what an image is, so whoever passes one has to say it.
///
/// The image must allow being copied from (`TRANSFER_SRC`) and belong to the
/// family of the program's queue.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VulkanImage {
    /// The image.
    pub image: vk::Image,
    /// The format it was created with.
    pub format: vk::Format,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Number of array layers.  0 means 1.
    pub array_size: u32,
    /// Samples per pixel.  0 means 1.
    pub samples: u32,
    /// The layout it is in, before and after the copy.  OpenVR programs hand
    /// their images over in `TRANSFER_SRC_OPTIMAL`.
    pub layout: vk::ImageLayout,
}

impl VulkanImage {
    /// The compositor has images of its format.
    #[cfg(target_os = "linux")]
    pub fn can_be_shown(&self) -> bool {
        formats::from_vulkan(self.format).is_some()
    }

    /// What [`copying::check`] wants to know.
    fn shape(&self) -> Result<Texture, ClientError> {
        if self.image.is_null() {
            return Err(refuse("the program passed no image"));
        }
        let format = formats::from_vulkan(self.format).ok_or_else(|| refuse(format_args!("images of format {:?} can't be shown", self.format)))?;
        Ok(Texture { width: self.width, height: self.height, slices: self.array_size.max(1), samples: self.samples.max(1), format })
    }
}

/// A program's Vulkan device.
///
/// # Threads
///
/// Vulkan lets only one thread at a time use a queue.  These functions use
/// the program's: [`GraphicsDevice::signal`], [`GraphicsDevice::copy`],
/// [`SwapchainImages::hand_out`] and [`SwapchainImages::take_back`], and
/// therefore [`OpenSwapchain::acquire`] and [`OpenSwapchain::release`].  They
/// may be called where the API says that the runtime uses the queue.  For
/// OpenXR that is inside `xrBeginFrame`, `xrEndFrame`,
/// `xrAcquireSwapchainImage` and `xrReleaseSwapchainImage`, and nowhere else.
/// For OpenVR it is inside `IVRCompositor::Submit` and the functions that
/// show a texture on an overlay.  Nothing else in here touches the queue,
/// creating and destroying included.
///
/// # Images
///
/// Swapchain images are in the layouts OpenXR promises while the program has
/// them: `COLOR_ATTACHMENT_OPTIMAL` or `DEPTH_STENCIL_ATTACHMENT_OPTIMAL`,
/// owned by the family of its queue.  Between `release` and `acquire` they
/// belong to the compositor.
///
/// [`OpenSwapchain::acquire`]: super::OpenSwapchain::acquire
/// [`OpenSwapchain::release`]: super::OpenSwapchain::release
pub struct Vulkan {
    device: Arc<Device>,
    commands: Arc<Mutex<Commands>>,
    fence: Mutex<Option<Arc<SessionFence>>>,
    /// The swapchain images there are.  Vulkan can't be asked about them.
    images: Mutex<HashMap<u64, Weak<Image>>>,
    /// Where multisampled images are resolved to.
    resolved: Kept<Arc<Image>>,
}

impl Vulkan {
    /// For the program's device.
    ///
    /// # Safety
    /// The handles must be live and belong together, and come from the
    /// `vulkan-1.dll` the program has loaded.  The device must stay alive
    /// until this object and every swapchain opened with it are gone.  It
    /// must have been made with [`Vulkan::device_extensions`]; what is
    /// missing is reported as an error.
    pub unsafe fn new(handles: VulkanHandles) -> Result<Self, ClientError> {
        if handles.instance.is_null() || handles.physical_device.is_null() || handles.device.is_null() || handles.queue.is_null() {
            return Err(refuse("the program passed no instance, graphics card, device or queue"));
        }
        // SAFETY: passed on to the caller.
        let device = Arc::new(unsafe { Device::new(&handles) }?);
        let commands = Commands::new(Arc::clone(&device), handles.queue)?;
        Ok(Self {
            device,
            commands: Arc::new(Mutex::new(commands)),
            fence: Mutex::default(),
            images: Mutex::default(),
            resolved: Kept::new(),
        })
    }

    /// Extensions the program's instance needs.  All of them are part of
    /// Vulkan 1.1 and may be enabled there as well.
    pub fn instance_extensions() -> &'static [&'static CStr] {
        sharing::INSTANCE_EXTENSIONS
    }

    /// Extensions the program's device needs.  All but those for Windows or
    /// for file descriptors are part of Vulkan 1.1 and may be enabled there as well.  No features
    /// are needed.
    pub fn device_extensions() -> &'static [&'static CStr] {
        sharing::DEVICE_EXTENSIONS
    }

    /// The graphics card with this LUID (on Linux: the number made of its
    /// UUID, see [`card_number`]).  A program has to make its device on
    /// the compositor's, `DisplayDetail::adapter_luid`.
    ///
    /// # Safety
    /// `instance` must be live, come from the `vulkan-1.dll` the program has
    /// loaded, and have [`Vulkan::instance_extensions`].
    pub unsafe fn physical_device(instance: vk::Instance, luid: u64) -> Result<vk::PhysicalDevice, ClientError> {
        if instance.is_null() {
            return Err(refuse("the program passed no instance"));
        }
        // SAFETY: passed on to the caller.
        unsafe { device::find_card(instance, luid) }
    }

    /// An image to resolve into: an earlier one if it fits.
    fn resolve_target(&self, format: vk::Format, width: u32, height: u32) -> Result<Arc<Image>, ClientError> {
        let fits = |image: &Arc<Image>| (image.format, image.shape.width, image.shape.height) == (format, width, height);
        self.resolved.get(fits, || Image::for_resolving(&self.device, format, width, height).map(Arc::new))
    }
}

struct Images {
    images: Vec<Arc<Image>>,
    native: Vec<u64>,
    commands: Arc<Mutex<Commands>>,
}

impl Images {
    /// Take all of an image to the program or back.  `places` gets where it
    /// is while the program has it.
    fn change(&self, image: u32, places: impl FnOnce(Place) -> (Place, Place)) -> Result<(), ClientError> {
        let image = self.images.get(image as usize).ok_or_else(|| refuse(format_args!("the swapchain has no image {image}")))?;
        let aspect = image.aspect();
        let (from, to) = places(Place::program(match aspect {
            vk::ImageAspectFlags::DEPTH => vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            _ => vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        }));
        let all = vk::ImageSubresourceRange::default()
            .aspect_mask(aspect)
            .level_count(vk::REMAINING_MIP_LEVELS)
            .layer_count(vk::REMAINING_ARRAY_LAYERS);
        lock(&self.commands).run(vec![Arc::clone(image) as Used], |record| record.barrier(image.handle, all, from, to))
    }
}

impl SwapchainImages for Images {
    fn native(&self) -> &[u64] {
        &self.native
    }

    fn changes_hands(&self) -> bool {
        true
    }

    fn hand_out(&self, image: u32) -> Result<(), ClientError> {
        self.change(image, |program| (Place::FROM_COMPOSITOR, program))
    }

    fn take_back(&self, image: u32) -> Result<(), ClientError> {
        self.change(image, |program| (program, Place::TO_COMPOSITOR))
    }
}

impl GraphicsDevice for Vulkan {
    fn adapter_luid(&self) -> Option<u64> {
        self.device.card()
    }

    fn import_fence(&self, fence: Fence) -> Result<(), ClientError> {
        let semaphore = SessionFence::import(&self.device, fence)?;
        *lock(&self.fence) = Some(Arc::new(semaphore));
        Ok(())
    }

    fn signal(&self, value: u64) -> Result<(), ClientError> {
        let fence = lock(&self.fence).clone().ok_or_else(|| ClientError::Graphics("the session's fence isn't open".into()))?;
        lock(&self.commands).signal(&fence, value)
    }

    fn native_format(&self, format: u32) -> Option<i64> {
        formats::to_vulkan(format).map(|f| i64::from(f.as_raw()))
    }

    /// Without those whose textures the driver can't open.
    fn formats(&self) -> Vec<i64> {
        let opens = |format: &&shared_formats::Format| {
            let request = SwapchainRequest::new(16, 16, 1, format.format);
            Image::can_import(&self.device, &request).inspect_err(|error| tracing::info!(%error, "a format is left out")).is_ok()
        };
        shared_formats::FORMATS.iter().filter(opens).filter_map(|format| self.native_format(format.format)).collect()
    }

    fn adapt_request(&self, request: SwapchainRequest) -> SwapchainRequest {
        super::with_matching_slices(request)
    }

    fn import_images(&self, images: Vec<Handle>, request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError> {
        let images = images.iter().map(|image| Image::import(&self.device, image, request).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
        let native: Vec<_> = images.iter().map(|image| image.handle.as_raw()).collect();
        let mut known = lock(&self.images);
        known.retain(|_, image| image.strong_count() > 0);
        known.extend(native.iter().copied().zip(images.iter().map(Arc::downgrade)));
        Ok(Box::new(Images { images, native, commands: Arc::clone(&self.commands) }))
    }

    unsafe fn describe(&self, source: &Source) -> Result<SourceInfo, ClientError> {
        // SAFETY: the caller vouches for the pointer.
        let image = unsafe { source.texture.cast::<VulkanImage>().as_ref() }.ok_or_else(|| refuse("the program passed no image"))?;
        let shape = image.shape()?;
        Ok(SourceInfo { width: shape.width, height: shape.height, samples: shape.samples, format: shape.format })
    }

    unsafe fn copy(&self, source: &Source, region: PixelRect, target: u64, slice: u32) -> Result<(), ClientError> {
        // SAFETY: the caller vouches for the pointer.
        let from = unsafe { source.texture.cast::<VulkanImage>().as_ref() }.ok_or_else(|| refuse("the program passed no image"))?;
        let to = lock(&self.images).get(&target).and_then(Weak::upgrade).ok_or_else(|| refuse("that is no image of a swapchain"))?;
        let shape = from.shape()?;
        if matches!(from.layout, vk::ImageLayout::UNDEFINED | vk::ImageLayout::PREINITIALIZED) {
            // Nothing can be copied from there, nor taken back there.
            return Err(refuse(format_args!("an image in the layout {:?} has no content", from.layout)));
        }
        let area = copying::check(&shape, source.slice, region, &to.shape, slice)?;
        let mut copy = Copy {
            from: from.image,
            layout: from.layout,
            to: to.handle,
            between: None,
            resolve: shape.samples > 1,
            from_part: layers(to.aspect(), source.slice),
            to_part: layers(to.aspect(), slice),
            offset: vk::Offset3D { x: area.left as i32, y: area.top as i32, z: 0 },
            extent: vk::Extent3D { width: region.width, height: region.height, depth: 1 },
        };
        let mut uses = vec![Arc::clone(&to) as Used];
        if copy.resolve {
            if !self.device.draws {
                return Err(refuse("multisampled images can only be copied on a queue that can draw"));
            }
            if from.format != to.format {
                // Resolving can't change the format.
                let between = self.resolve_target(from.format, region.width, region.height)?;
                copy.between = Some(between.handle);
                uses.push(between);
            }
        }
        lock(&self.commands).run(uses, |record| copy.record(record))
    }
}

/// The first mip level of one layer.
fn layers(aspect: vk::ImageAspectFlags, slice: u32) -> vk::ImageSubresourceLayers {
    vk::ImageSubresourceLayers::default().aspect_mask(aspect).base_array_layer(slice).layer_count(1)
}

/// The same as a barrier wants it.
fn range(part: vk::ImageSubresourceLayers) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default().aspect_mask(part.aspect_mask).level_count(1).base_array_layer(part.base_array_layer).layer_count(1)
}

/// A copy from an image of the program into one of a swapchain.
struct Copy {
    from: vk::Image,
    from_part: vk::ImageSubresourceLayers,
    /// Layout of `from`, before and after.
    layout: vk::ImageLayout,
    offset: vk::Offset3D,
    extent: vk::Extent3D,
    /// `from` is multisampled.
    resolve: bool,
    /// Where to resolve to when that can't be `to`.
    between: Option<vk::Image>,
    to: vk::Image,
    to_part: vk::ImageSubresourceLayers,
}

impl Copy {
    fn record(&self, record: &commands::Recorder<'_>) {
        let program = Place::program(self.layout);
        record.barrier(self.from, range(self.from_part), program, Place::SOURCE);
        record.barrier(self.to, range(self.to_part), Place::FROM_COMPOSITOR, Place::TARGET);
        let between = layers(self.to_part.aspect_mask, 0);
        let copy = vk::ImageCopy::default().dst_subresource(self.to_part).extent(self.extent);
        let resolve = vk::ImageResolve::default().src_subresource(self.from_part).src_offset(self.offset).extent(self.extent);
        match self.between {
            Some(image) => {
                record.barrier(image, range(between), Place::USED_UP, Place::TARGET);
                record.resolve(self.from, image, &resolve.dst_subresource(between));
                record.barrier(image, range(between), Place::TARGET, Place::SOURCE);
                record.copy(image, self.to, &copy.src_subresource(between));
            }
            None if self.resolve => record.resolve(self.from, self.to, &resolve.dst_subresource(self.to_part)),
            None => record.copy(self.from, self.to, &copy.src_subresource(self.from_part).src_offset(self.offset)),
        }
        record.barrier(self.to, range(self.to_part), Place::TARGET, Place::TO_COMPOSITOR);
        record.barrier(self.from, range(self.from_part), Place::SOURCE, program);
    }
}
