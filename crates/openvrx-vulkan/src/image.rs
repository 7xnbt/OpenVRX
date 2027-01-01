//! Images and views of them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ash::vk;

use crate::device::Device;
use crate::error::{Error, Result, Tried};
use crate::formats;

/// What an image was last used for.  Before it is used for something else the
/// card has to finish that and may have to arrange the image differently;
/// [`crate::context::Context`] sees to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Nothing yet, or what is in it doesn't matter.
    Nothing,
    /// It is drawn to.
    Target,
    /// Its distances are compared and written.
    Depth,
    /// Shader programs look at it.  Shared images lie like that while nobody
    /// uses them.
    Look,
    /// It is copied.
    CopyFrom,
    /// It is copied to.
    CopyTo,
    /// It goes to a display.
    Present,
    /// Whatever a program does with it: `VK_IMAGE_LAYOUT_GENERAL`.
    Anything,
}

impl Use {
    /// How the image has to lie for it.
    pub fn layout(self) -> vk::ImageLayout {
        match self {
            Self::Nothing => vk::ImageLayout::UNDEFINED,
            Self::Target => vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            Self::Depth => vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            Self::Look => vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            Self::CopyFrom => vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            Self::CopyTo => vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            Self::Present => vk::ImageLayout::PRESENT_SRC_KHR,
            Self::Anything => vk::ImageLayout::GENERAL,
        }
    }

    /// When and how the card touches the image.
    pub(crate) fn touches(self) -> (vk::PipelineStageFlags, vk::AccessFlags) {
        use vk::{AccessFlags as Access, PipelineStageFlags as Stage};
        match self {
            // What came before is unknown, but may have been waited for.
            Self::Nothing => (Stage::ALL_COMMANDS, Access::empty()),
            Self::Target => (Stage::COLOR_ATTACHMENT_OUTPUT, Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE),
            Self::Depth => (
                Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS,
                Access::DEPTH_STENCIL_ATTACHMENT_READ | Access::DEPTH_STENCIL_ATTACHMENT_WRITE,
            ),
            Self::Look => (Stage::VERTEX_SHADER | Stage::FRAGMENT_SHADER, Access::SHADER_READ),
            Self::CopyFrom => (Stage::TRANSFER, Access::TRANSFER_READ),
            Self::CopyTo => (Stage::TRANSFER, Access::TRANSFER_WRITE),
            // A semaphore orders the display's reading.  One that says when the
            // picture may be written is waited for at the output stage.
            Self::Present => (Stage::COLOR_ATTACHMENT_OUTPUT, Access::empty()),
            Self::Anything => (Stage::ALL_COMMANDS, Access::MEMORY_READ | Access::MEMORY_WRITE),
        }
    }

    /// Doing it twice needs nothing in between.
    pub(crate) fn only_reads(self) -> bool {
        matches!(self, Self::Look | Self::CopyFrom)
    }
}

/// An image to allocate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageRequest {
    /// Width and height.
    pub size: [u32; 2],
    /// Its format.
    pub format: vk::Format,
    /// Slices.
    pub layers: u32,
    /// Mip levels.
    pub mips: u32,
    /// Samples per pixel.
    pub samples: u32,
    /// What it may be used for.
    pub usage: vk::ImageUsageFlags,
    /// Views may have another format of the same size, such as the one that
    /// decodes the gamma.
    pub other_views: bool,
}

impl ImageRequest {
    /// One slice, one level, one sample, and views only in its own format.
    pub fn new(size: [u32; 2], format: vk::Format, usage: vk::ImageUsageFlags) -> Self {
        Self { size, format, layers: 1, mips: 1, samples: 1, usage, other_views: false }
    }

    pub(crate) fn flags(&self) -> vk::ImageCreateFlags {
        if !self.other_views {
            return vk::ImageCreateFlags::empty();
        }
        // Compute programs can write to it only through a view that doesn't
        // encode the gamma, although the image has a format that does.
        let encoded = formats::plain(self.format) != self.format;
        if encoded && self.usage.contains(vk::ImageUsageFlags::STORAGE) {
            vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE
        } else {
            vk::ImageCreateFlags::MUTABLE_FORMAT
        }
    }

    /// The description Vulkan takes.
    pub(crate) fn describe(&self) -> vk::ImageCreateInfo<'static> {
        vk::ImageCreateInfo::default()
            .flags(self.flags())
            .image_type(vk::ImageType::TYPE_2D)
            .format(self.format)
            .extent(vk::Extent3D { width: self.size[0], height: self.size[1], depth: 1 })
            .mip_levels(self.mips)
            .array_layers(self.layers)
            .samples(vk::SampleCountFlags::from_raw(self.samples))
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(self.usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
    }
}

/// How an image lies, and whether this process may use it at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct State {
    pub used: Use,
    /// It was handed over to the other processes that have it, and has to be
    /// taken back first.
    pub given_away: bool,
}

/// An image on the graphics card.  It goes with its last [`Arc`]; work that the
/// card still does holds one.
pub struct Image {
    device: Arc<Device>,
    raw: vk::Image,
    /// None when the image belongs to somebody else, such as a swapchain.
    memory: Option<vk::DeviceMemory>,
    request: ImageRequest,
    shared: bool,
    state: Mutex<State>,
}

impl Image {
    /// Allocate one.  What is in it is undefined.
    pub fn new(device: &Arc<Device>, request: &ImageRequest) -> Result<Arc<Self>> {
        // Drivers don't check that, and what they make then can't be used.
        let most = device.limits().max_image_dimension2_d;
        if let Some(side) = request.size.into_iter().find(|side| !(1..=most).contains(side)) {
            return Err(Error::refused(format!("{} has images of 1 to {most} pixels a side, not {side}", device.card().name)));
        }
        // SAFETY: the description outlives the call; the image is destroyed
        // below or by the returned value.
        unsafe {
            let raw = device.noted(device.raw().create_image(&request.describe(), None)).tried("making an image")?;
            let made = (|| {
                let needs = device.raw().get_image_memory_requirements(raw);
                let kind = device.memory_type(needs.memory_type_bits, vk::MemoryPropertyFlags::empty(), vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
                let mut only = vk::MemoryDedicatedAllocateInfo::default().image(raw);
                let wanted = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind).push_next(&mut only);
                device.noted(device.raw().allocate_memory(&wanted, None)).tried("allocating memory for an image")
            })();
            Self::bind(device, raw, made, request, false)
        }
    }

    /// Put an image into its memory.  Both are destroyed when that fails.
    ///
    /// # Safety
    /// `raw` was made as `request` says and belongs to nobody else, and so does
    /// the memory.
    pub(crate) unsafe fn bind(
        device: &Arc<Device>,
        raw: vk::Image,
        memory: Result<vk::DeviceMemory>,
        request: &ImageRequest,
        shared: bool,
    ) -> Result<Arc<Self>> {
        let bound = memory.and_then(|memory| {
            device.noted(device.raw().bind_image_memory(raw, memory, 0)).tried("putting an image into its memory").map(|()| memory).map_err(|error| {
                device.raw().free_memory(memory, None);
                error
            })
        });
        match bound {
            Ok(memory) => Ok(Arc::new(Self {
                device: Arc::clone(device),
                raw,
                memory: Some(memory),
                request: *request,
                shared,
                state: Mutex::new(State { used: if shared { Use::Look } else { Use::Nothing }, given_away: shared }),
            })),
            Err(error) => {
                device.raw().destroy_image(raw, None);
                Err(error)
            }
        }
    }

    /// Use an image that somebody else made, such as one of a swapchain or of
    /// the program this library is loaded into.  Its owner destroys it.
    ///
    /// # Safety
    /// `raw` belongs to the device, was made as `request` says, lies as `used`
    /// says, and stays until the card has done everything that this crate does
    /// with it.
    pub unsafe fn of_somebody(device: &Arc<Device>, raw: vk::Image, request: &ImageRequest, used: Use) -> Arc<Self> {
        let state = Mutex::new(State { used, given_away: false });
        Arc::new(Self { device: Arc::clone(device), raw, memory: None, request: *request, shared: false, state })
    }

    /// Its device.
    pub fn device(&self) -> &Arc<Device> {
        &self.device
    }

    /// The image.
    pub fn raw(&self) -> vk::Image {
        self.raw
    }

    /// Width and height.
    pub fn size(&self) -> [u32; 2] {
        self.request.size
    }

    /// What it was made as.
    pub fn request(&self) -> &ImageRequest {
        &self.request
    }

    /// Other processes have it too.
    pub fn is_shared(&self) -> bool {
        self.shared
    }

    /// All of it.
    pub(crate) fn whole(&self) -> vk::ImageSubresourceRange {
        vk::ImageSubresourceRange {
            aspect_mask: formats::aspects(self.request.format),
            base_mip_level: 0,
            level_count: self.request.mips,
            base_array_layer: 0,
            layer_count: self.request.layers,
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Somebody else has used it meanwhile and left it like this: the program it
    /// belongs to, or a display that has shown it.
    pub fn left_as(&self, used: Use) {
        self.state().used = used;
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the work of the card holds on to what it uses, so nobody uses
        // it any more.
        unsafe {
            if let Some(memory) = self.memory {
                self.device.raw().destroy_image(self.raw, None);
                self.device.raw().free_memory(memory, None);
            }
        }
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image").field("request", &self.request).field("shared", &self.shared).finish_non_exhaustive()
    }
}

/// The part of an image that a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewRequest {
    /// Format to see it in.
    pub format: vk::Format,
    /// First slice.
    pub layer: u32,
    /// Slices.
    pub layers: u32,
    /// First mip level.
    pub mip: u32,
    /// Mip levels.
    pub mips: u32,
    /// Shader programs see it as an array (`Texture2DArray`), also when it is
    /// only one slice.
    pub array: bool,
}

impl ViewRequest {
    /// The first slice with all its levels, as a plain image (`Texture2D`).
    pub fn plain(image: &Image, format: vk::Format) -> Self {
        Self { format, layer: 0, layers: 1, mip: 0, mips: image.request.mips, array: false }
    }

    /// One slice as an array of one, with its first `mips` levels.
    pub fn slice(format: vk::Format, layer: u32, mips: u32) -> Self {
        Self { format, layer, layers: 1, mip: 0, mips, array: true }
    }

    /// One level of one slice, to draw to.
    pub fn target(format: vk::Format, layer: u32, mip: u32) -> Self {
        Self { format, layer, layers: 1, mip, mips: 1, array: false }
    }
}

struct OneView {
    image: Arc<Image>,
    raw: vk::ImageView,
    request: ViewRequest,
}

impl Drop for OneView {
    fn drop(&mut self) {
        // SAFETY: as for images.
        unsafe { self.image.device.raw().destroy_image_view(self.raw, None) };
    }
}

/// Part of an image, to look at or to draw to.  Copies of a view are the same
/// view, and keep the image.
#[derive(Clone)]
pub struct View(Arc<OneView>);

impl View {
    /// Make one.
    pub fn new(image: &Arc<Image>, request: &ViewRequest) -> Result<Self> {
        let whole = image.request;
        let fits = request.layers > 0 && request.mips > 0 && request.layer + request.layers <= whole.layers && request.mip + request.mips <= whole.mips;
        if !fits || (request.layers > 1 && !request.array) {
            return Err(Error::refused(format!("an image with {} slices and {} levels has no such view: {request:?}", whole.layers, whole.mips)));
        }
        if request.format != whole.format && !whole.other_views {
            return Err(Error::refused(format!("an image in {:?} was made without views in {:?}", whole.format, request.format)));
        }
        let mut usage = whole.usage;
        if formats::plain(request.format) != request.format {
            usage &= !vk::ImageUsageFlags::STORAGE;
        }
        let mut narrowed = vk::ImageViewUsageCreateInfo::default().usage(usage);
        let aspects = formats::aspects(request.format);
        // Shader programs can only see one of them at a time.
        let both = vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL;
        let aspects = if aspects == both && whole.usage.contains(vk::ImageUsageFlags::SAMPLED) { vk::ImageAspectFlags::DEPTH } else { aspects };
        let about = vk::ImageViewCreateInfo::default()
            .image(image.raw)
            .view_type(if request.array { vk::ImageViewType::TYPE_2D_ARRAY } else { vk::ImageViewType::TYPE_2D })
            .format(request.format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: aspects,
                base_mip_level: request.mip,
                level_count: request.mips,
                base_array_layer: request.layer,
                layer_count: request.layers,
            })
            .push_next(&mut narrowed);
        let device = &image.device;
        // SAFETY: the image is alive and has this part.
        let raw = device.noted(unsafe { device.raw().create_image_view(&about, None) }).tried("making a view of an image")?;
        Ok(Self(Arc::new(OneView { image: Arc::clone(image), raw, request: *request })))
    }

    /// The view.
    pub fn raw(&self) -> vk::ImageView {
        self.0.raw
    }

    /// Its image.
    pub fn image(&self) -> &Arc<Image> {
        &self.0.image
    }

    /// What it shows.
    pub fn request(&self) -> &ViewRequest {
        &self.0.request
    }

    /// Width and height of its first level.
    pub fn size(&self) -> [u32; 2] {
        self.0.image.request.size.map(|side| (side >> self.0.request.mip).max(1))
    }

    /// Something that keeps it.
    pub(crate) fn hold(&self) -> Arc<dyn std::any::Any + Send + Sync> {
        Arc::clone(&self.0) as _
    }

    /// Whether both are the same view.
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("View").field("request", &self.0.request).field("image", &self.0.image).finish()
    }
}
