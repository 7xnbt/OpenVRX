//! The images of a window or a panel, as Vulkan hands them out.
//!
//! Everything here is one image at a time: it is taken when the display has let
//! go of one, drawn to together with the rest of the picture, and handed over
//! once that work is with the graphics card.  Nothing waits, except when the
//! images are made and when they go.

use std::sync::Arc;
use std::time::Duration;

use openvrx_vulkan::ash::{khr, vk};
use openvrx_vulkan::{Error, Image, ImageRequest, Instance, Submit, Tried, Use, View, ViewRequest};

use crate::gpu::Gpu;
use crate::renderer::output::Refused;
use crate::renderer::paint::{Canvas, Painter};

/// How long a display may take for its first picture.
const FIRST: Duration = Duration::from_secs(2);

/// Where Vulkan shows pictures: a window or a panel.
pub struct Surface {
    instance: Arc<Instance>,
    calls: khr::surface::Instance,
    raw: vk::SurfaceKHR,
    /// What it is on.  Goes after it.
    _on: Box<dyn Send + Sync>,
}

impl Surface {
    /// Look after a surface.
    ///
    /// # Safety
    /// `raw` belongs to the instance and to nobody else, and what it is on stays
    /// until `on` is dropped.
    pub unsafe fn new(instance: &Arc<Instance>, raw: vk::SurfaceKHR, on: Box<dyn Send + Sync>) -> Self {
        let calls = khr::surface::Instance::new(instance.entry(), instance.raw());
        Self { instance: Arc::clone(instance), calls, raw, _on: on }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: it is this one's, and its images are gone.
        unsafe { self.calls.destroy_surface(self.raw, None) };
        let _ = &self.instance;
    }
}

/// How pictures follow each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Each one replaces the last, whenever the desktop is put together.
    Newest,
    /// Each one is shown at a refresh of its own, in order.
    InOrder,
    /// They come one at a refresh, and one that is late is replaced by the next.
    /// Under Wayland handing them over in order can take until the desktop shows
    /// the window, which it doesn't while the screen is locked.
    Timely,
}

/// What the images have to be like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainRequest {
    /// Their size, where the surface leaves it open.
    pub size: [u32; 2],
    pub pace: Pace,
    /// How many there should be at least.
    pub images: u32,
    /// They may get another size: that of a window.
    pub follows: bool,
}

/// The way pictures are handed over, of those the surface has.
fn present_mode(pace: Pace, offered: &[vk::PresentModeKHR]) -> vk::PresentModeKHR {
    use vk::PresentModeKHR as Mode;
    let liked: &[Mode] = match pace {
        Pace::Newest => &[Mode::MAILBOX, Mode::IMMEDIATE],
        Pace::Timely => &[Mode::MAILBOX],
        Pace::InOrder => &[],
    };
    // Every surface has this one.
    liked.iter().copied().find(|mode| offered.contains(mode)).unwrap_or(Mode::FIFO)
}

/// How many images to ask for.
fn image_count(limits: &vk::SurfaceCapabilitiesKHR, wanted: u32) -> u32 {
    let most = if limits.max_image_count == 0 { u32::MAX } else { limits.max_image_count };
    wanted.max(limits.min_image_count).min(most)
}

/// The size of the images; `None` while there is no room for any, such as in a
/// minimized window.
fn image_size(limits: &vk::SurfaceCapabilitiesKHR, wanted: [u32; 2]) -> Option<[u32; 2]> {
    let current = limits.current_extent;
    let size = if current.width != u32::MAX {
        [current.width, current.height]
    } else {
        let (least, most) = (limits.min_image_extent, limits.max_image_extent);
        [wanted[0].max(least.width).min(most.width), wanted[1].max(least.height).min(most.height)]
    };
    (!size.contains(&0)).then_some(size)
}

/// Pixels that are written with the brightness curve, as the painters expect it
/// of their target.
fn pixels(offered: &[vk::SurfaceFormatKHR]) -> Option<vk::SurfaceFormatKHR> {
    const KINDS: [vk::Format; 3] = [vk::Format::B8G8R8A8_SRGB, vk::Format::R8G8B8A8_SRGB, vk::Format::A8B8G8R8_SRGB_PACK32];
    let usual = |format: &&vk::SurfaceFormatKHR| format.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR;
    KINDS.iter().find_map(|kind| offered.iter().filter(usual).find(|format| format.format == *kind)).copied()
}

/// One of the images.
struct Slot {
    image: Arc<Image>,
    view: View,
    /// It is drawn, and can be shown.
    drawn: vk::Semaphore,
}

/// Says when the display has let go of an image.
struct Free {
    raw: vk::Semaphore,
    /// The work that waits for it.
    used: u64,
}

/// The image that is drawn to next.
struct Held {
    slot: usize,
    /// Which of [`Chain::free`] says that it can be written.
    free: usize,
    /// Its drawing was recorded once already.
    recorded: bool,
}

/// The images as they are now.
struct Made {
    raw: vk::SwapchainKHR,
    slots: Vec<Slot>,
    size: [u32; 2],
}

/// The images of a surface.
pub struct Chain {
    gpu: Gpu,
    calls: khr::swapchain::Device,
    request: ChainRequest,
    made: Option<Made>,
    held: Option<Held>,
    free: Vec<Free>,
    /// For work that only has to take up what is left over.
    last: vk::Semaphore,
    /// Pictures have numbers that can be waited for.
    numbered: bool,
    surface: Surface,
}

fn semaphore(gpu: &Gpu) -> Result<vk::Semaphore, Error> {
    // SAFETY: plain call.
    gpu.device.noted(unsafe { gpu.device.raw().create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }).tried("making a semaphore")
}

/// What an error at a display means for the user.
fn refused(what: &'static str, result: vk::Result) -> Refused {
    use vk::Result as R;
    match result {
        // It isn't there any more, or is about to be another one.
        R::ERROR_SURFACE_LOST_KHR | R::ERROR_OUT_OF_DATE_KHR | R::ERROR_INITIALIZATION_FAILED => {
            tracing::debug!(what, ?result, "a display is gone");
            Refused::for_now("The display doesn't take pictures any more: it was unplugged, switched off, or another program has it now.")
        }
        _ => Error::Vulkan { what, result }.into(),
    }
}

impl Chain {
    /// Make images for a surface.
    pub fn new(gpu: &Gpu, surface: Surface, request: ChainRequest) -> Result<Self, Refused> {
        let device = &gpu.device;
        if !device.has(khr::swapchain::NAME) {
            let problem = format!("The driver of {} can't show pictures (VK_KHR_swapchain is missing). Update it.", gpu.name);
            return Err(Refused::for_good(problem));
        }
        // SAFETY: the card, the family and the surface belong to the instance.
        let works = unsafe { surface.calls.get_physical_device_surface_support(device.card().raw, device.queue_family(), surface.raw) };
        if !works.tried("asking whether the graphics card shows pictures there")? {
            let problem = format!("{} can't show pictures on this display. Plug the headset into the card it draws with.", gpu.name);
            return Err(Refused::for_now(problem));
        }
        let mut chain = Self {
            calls: khr::swapchain::Device::new(device.instance().raw(), device.raw()),
            request,
            made: None,
            held: None,
            free: Vec::new(),
            last: semaphore(gpu)?,
            numbered: request.pace != Pace::Newest && device.has(khr::present_wait::NAME),
            surface,
            gpu: gpu.clone(),
        };
        chain.make()?;
        Ok(chain)
    }

    /// Size of the images, while there are any.
    pub fn size(&self) -> Option<[u32; 2]> {
        self.made.as_ref().map(|made| made.size)
    }

    /// How many images there are.
    pub fn count(&self) -> u32 {
        self.made.as_ref().map_or(0, |made| made.slots.len() as u32)
    }

    /// Vulkan's name for them, while there are any.
    pub fn raw(&self) -> Option<vk::SwapchainKHR> {
        self.made.as_ref().map(|made| made.raw)
    }

    /// The pictures' numbers can be waited for.
    pub fn is_numbered(&self) -> bool {
        self.numbered
    }

    /// An image waits to be drawn to.
    pub fn has_image(&self) -> bool {
        self.held.is_some()
    }

    fn make(&mut self) -> Result<(), Refused> {
        let (device, card) = (Arc::clone(&self.gpu.device), self.gpu.device.card().raw);
        let surface = &self.surface;
        // SAFETY: the card and the surface belong to the instance.
        let (limits, modes, formats) = unsafe {
            (
                surface.calls.get_physical_device_surface_capabilities(card, surface.raw),
                surface.calls.get_physical_device_surface_present_modes(card, surface.raw),
                surface.calls.get_physical_device_surface_formats(card, surface.raw),
            )
        };
        let limits = limits.map_err(|result| refused("asking about a display", result))?;
        let (modes, formats) = (modes.tried("asking about a display")?, formats.tried("asking about a display")?);
        let Some(size) = image_size(&limits, self.request.size) else {
            self.clear();
            return Ok(());
        };
        let Some(pixels) = pixels(&formats) else {
            tracing::debug!(?formats, "kinds of pixels that the display takes");
            let problem = format!("The driver of {} shows no pictures with 8 bits per colour on this display.", self.gpu.name);
            return Err(Refused::for_good(problem));
        };
        let mode = present_mode(self.request.pace, &modes);
        let opaque = vk::CompositeAlphaFlagsKHR::OPAQUE;
        let alpha = if limits.supported_composite_alpha.contains(opaque) { opaque } else { vk::CompositeAlphaFlagsKHR::INHERIT };
        // Tests look at the images.
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | (limits.supported_usage_flags & vk::ImageUsageFlags::TRANSFER_SRC);
        self.clear();
        let create = vk::SwapchainCreateInfoKHR::default()
            .surface(self.surface.raw)
            .min_image_count(image_count(&limits, self.request.images))
            .image_format(pixels.format)
            .image_color_space(pixels.color_space)
            .image_extent(vk::Extent2D { width: size[0], height: size[1] })
            .image_array_layers(1)
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(limits.current_transform)
            .composite_alpha(alpha)
            .present_mode(mode)
            .clipped(true);
        // SAFETY: the description outlives the call, and no older images of the
        // surface are left.
        let raw = device.noted(unsafe { self.calls.create_swapchain(&create, None) });
        let raw = raw.map_err(|result| refused("making images for a display", result))?;
        self.made = Some(Made { raw, slots: Vec::new(), size });
        // SAFETY: they were just made.
        let images = device.noted(unsafe { self.calls.get_swapchain_images(raw) }).tried("making images for a display")?;
        for image in images {
            // SAFETY: the image is one of this device's, made as described, and
            // `clear` waits for the card before it goes.
            let image = unsafe { Image::of_somebody(&device, image, &ImageRequest::new(size, pixels.format, usage), Use::Nothing) };
            let view = View::new(&image, &ViewRequest::target(pixels.format, 0, 0))?;
            let drawn = semaphore(&self.gpu)?;
            if let Some(made) = &mut self.made {
                made.slots.push(Slot { image, view, drawn });
            }
        }
        // One more than the images, so that one is always free.
        while self.free.len() <= self.count() as usize {
            self.free.push(Free { raw: semaphore(&self.gpu)?, used: 0 });
        }
        tracing::debug!(?size, ?mode, format = ?pixels.format, images = self.count(), "made the images of a display");
        Ok(())
    }

    /// Give the images back.  Waits until nobody uses them.
    fn clear(&mut self) {
        let Some(made) = self.made.take() else { return };
        if self.held.take().is_some_and(|held| held.recorded) {
            // The next work would wait for something that is gone by then.
            if let Err(error) = self.gpu.context.flush_with(Submit { wait: &[], signal: &[self.last] }) {
                tracing::debug!(%error, "the last work for a display was dropped");
            }
        }
        if let Err(error) = self.gpu.device.wait_idle() {
            tracing::debug!(%error, "didn't wait for the last picture of a display");
        }
        // Finished work lets go of the images.
        self.gpu.context.done();
        // If the last work was dropped, the next one would still wait.
        let semaphores: Vec<_> = self.free.iter().map(|free| free.raw).chain(made.slots.iter().map(|slot| slot.drawn)).chain([self.last]).collect();
        self.gpu.context.forget(&semaphores);
        // An image that was taken and never drawn to left its semaphore set, so
        // all of them start anew.
        // SAFETY: the card has nothing left to do.
        unsafe {
            for slot in &made.slots {
                self.gpu.device.raw().destroy_semaphore(slot.drawn, None);
            }
            for free in self.free.drain(..) {
                self.gpu.device.raw().destroy_semaphore(free.raw, None);
            }
            self.gpu.device.raw().destroy_semaphore(self.last, None);
        }
        drop(made.slots);
        // SAFETY: as above; all semaphores around it are gone.
        unsafe { self.calls.destroy_swapchain(made.raw, None) };
        self.last = semaphore(&self.gpu).unwrap_or_else(|error| {
            tracing::debug!(%error, "no semaphore for the next images");
            vk::Semaphore::null()
        });
    }

    /// Follow a window to another size.
    pub fn resize(&mut self, size: [u32; 2]) -> Result<(), Refused> {
        if self.request.size != size && !size.contains(&0) {
            self.request.size = size;
            self.make()?;
        }
        Ok(())
    }

    /// Take an image that the display has let go of, if there is one now.
    pub fn take(&mut self) -> Result<bool, Refused> {
        if self.held.is_some() {
            return Ok(true);
        }
        if self.made.is_none() {
            self.make()?;
        }
        let Some(raw) = self.raw() else { return Ok(false) };
        let done = self.gpu.context.done();
        let Some(free) = self.free.iter().position(|free| free.used <= done) else { return Ok(false) };
        // SAFETY: nobody waits for the semaphore, and it isn't set.
        let taken = unsafe { self.calls.acquire_next_image(raw, 0, self.free[free].raw, vk::Fence::null()) };
        match self.gpu.device.noted(taken) {
            Ok((slot, _)) => {
                self.held = Some(Held { slot: slot as usize, free, recorded: false });
                Ok(true)
            }
            Err(vk::Result::NOT_READY | vk::Result::TIMEOUT) => Ok(false),
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) if self.request.follows => {
                self.make()?;
                Ok(false)
            }
            Err(result) => Err(refused("taking an image of a display", result)),
        }
    }

    /// Draw the panel's picture, together with whatever else the next work does.
    /// False when there is no image for it.
    pub fn draw(&mut self, painter: &Painter, canvas: &Canvas) -> Result<bool, Refused> {
        if !self.take()? {
            return Ok(false);
        }
        let (Some(held), Some(made)) = (&mut self.held, &self.made) else { return Ok(false) };
        let slot = &made.slots[held.slot];
        slot.image.left_as(Use::Nothing);
        painter.show(canvas, &slot.view, made.size)?;
        let context = &self.gpu.context;
        context.ready_for(&slot.image, Use::Present);
        // When the last work was dropped, the one after it waits for the image
        // already.
        let wait = [(self.free[held.free].raw, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)];
        context.around_next(Submit { wait: if held.recorded { &[] } else { &wait }, signal: &[slot.drawn] });
        held.recorded = true;
        Ok(true)
    }

    /// Hand the image over that was drawn to, once that work is with the card.
    /// The number has to be higher than the last one's.
    pub fn show(&mut self, number: u64) -> Result<(), Refused> {
        let Some(held) = self.held.take_if(|held| held.recorded) else { return Ok(()) };
        self.free[held.free].used = self.gpu.context.submitted();
        let Some(made) = &self.made else { return Ok(()) };
        self.present(made.raw, held.slot, &[made.slots[held.slot].drawn], number)
    }

    fn present(&self, swapchain: vk::SwapchainKHR, slot: usize, drawn: &[vk::Semaphore], number: u64) -> Result<(), Refused> {
        let (swapchains, slots, numbers) = ([swapchain], [slot as u32], [number]);
        let mut id = vk::PresentIdKHR::default().present_ids(&numbers);
        let mut present = vk::PresentInfoKHR::default().wait_semaphores(drawn).swapchains(&swapchains).image_indices(&slots);
        if self.numbered && number != 0 {
            present = present.push_next(&mut id);
        }
        let device = &self.gpu.device;
        let queue = device.queue();
        // SAFETY: the image was taken and is ready, and the queue is this
        // thread's while the guard exists.
        match device.noted(unsafe { self.calls.queue_present(*queue, &present) }) {
            // The size is looked at before every picture, and nothing else that
            // isn't the best gets better by making the images anew.
            Ok(_) => Ok(()),
            // The next picture gets new images.
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) if self.request.follows => Ok(()),
            Err(result) => Err(refused("showing a picture", result)),
        }
    }

    /// Show black, which switches a panel on.  That takes some time, so it isn't
    /// for the frame loop.
    pub fn begin(&mut self) -> Result<(), Refused> {
        let device = Arc::clone(&self.gpu.device);
        let Some(made) = &self.made else { return Ok(()) };
        // SAFETY: plain calls; the fence goes before anything it is used with, and
        // after it was waited for.
        let taken = unsafe {
            let fence = device.noted(device.raw().create_fence(&vk::FenceCreateInfo::default(), None)).tried("making a fence")?;
            let longest = FIRST.as_nanos() as u64;
            let taken = device.noted(self.calls.acquire_next_image(made.raw, longest, vk::Semaphore::null(), fence));
            let arrived = || device.noted(device.raw().wait_for_fences(&[fence], true, longest));
            let taken = taken.and_then(|(slot, _)| arrived().map(|()| slot as usize));
            if matches!(taken, Err(vk::Result::TIMEOUT)) {
                // It may still be set later.
                let _ = device.wait_idle();
            }
            device.raw().destroy_fence(fence, None);
            taken
        };
        let slot = taken.map_err(|result| refused("taking an image of a display", result))?;
        let Slot { image, view, .. } = &made.slots[slot];
        image.left_as(Use::Nothing);
        self.gpu.load(|context| {
            context.clear(view, [0.0, 0.0, 0.0, 1.0]);
            context.ready_for(image, Use::Present);
        })?;
        self.present(made.raw, slot, &[], 0)
    }

    /// What is in the image that was drawn to, before it is shown.
    #[cfg(test)]
    pub fn drawn_image(&self) -> Option<Arc<Image>> {
        let (held, made) = (self.held.as_ref()?, self.made.as_ref()?);
        Some(Arc::clone(&made.slots[held.slot].image))
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        self.clear();
        // SAFETY: nothing uses it.
        unsafe { self.gpu.device.raw().destroy_semaphore(self.last, None) };
    }
}

#[cfg(test)]
pub mod tests {
    use openvrx_vulkan::ash::ext;
    use openvrx_vulkan::Place;

    use super::*;
    use crate::gpu::{AdapterChoice, GpuRequest};
    use crate::renderer::output::{OF_DEVICE, OF_INSTANCE};
    use crate::renderer::paint::shaders::Compiled;
    use crate::renderer::paint::tests::bench::{close, display};
    use crate::renderer::picture::Picture;

    /// The software renderer with everything displays need, and with surfaces
    /// that show nothing.
    pub fn gpu() -> Gpu {
        let of_instance: Vec<_> = OF_INSTANCE.iter().copied().chain([ext::headless_surface::NAME]).collect();
        let request = GpuRequest { debug: true, first: false, of_instance: &of_instance, of_device: OF_DEVICE };
        Gpu::open(AdapterChoice::Software, &request).expect("lavapipe")
    }

    fn nowhere(gpu: &Gpu) -> Surface {
        let instance = gpu.device.instance();
        let calls = ext::headless_surface::Instance::new(instance.entry(), instance.raw());
        // SAFETY: the surface is on nothing.
        unsafe {
            let raw = calls.create_headless_surface(&vk::HeadlessSurfaceCreateInfoEXT::default(), None).expect("a surface");
            Surface::new(instance, raw, Box::new(()))
        }
    }

    fn request(pace: Pace) -> ChainRequest {
        ChainRequest { size: [400, 200], pace, images: 3, follows: false }
    }

    #[test]
    fn pictures_go_the_way_the_output_needs() {
        use vk::PresentModeKHR as Mode;
        let all = [Mode::FIFO, Mode::IMMEDIATE, Mode::MAILBOX, Mode::FIFO_RELAXED];
        assert_eq!(present_mode(Pace::Newest, &all), Mode::MAILBOX);
        assert_eq!(present_mode(Pace::Newest, &all[..2]), Mode::IMMEDIATE);
        assert_eq!(present_mode(Pace::Newest, &[]), Mode::FIFO);
        assert_eq!(present_mode(Pace::InOrder, &all), Mode::FIFO);
        assert_eq!((present_mode(Pace::Timely, &all), present_mode(Pace::Timely, &all[..2])), (Mode::MAILBOX, Mode::FIFO));
    }

    #[test]
    fn the_images_keep_to_what_the_surface_allows() {
        let extent = |width, height| vk::Extent2D { width, height };
        let mut limits = vk::SurfaceCapabilitiesKHR {
            min_image_count: 2,
            max_image_count: 0,
            current_extent: extent(u32::MAX, u32::MAX),
            min_image_extent: extent(1, 1),
            max_image_extent: extent(1000, 1000),
            ..Default::default()
        };
        assert_eq!((image_count(&limits, 3), image_count(&limits, 1)), (3, 2));
        assert_eq!(image_size(&limits, [2000, 500]), Some([1000, 500]));
        limits.max_image_count = 2;
        assert_eq!(image_count(&limits, 3), 2);
        limits.current_extent = extent(640, 480);
        assert_eq!(image_size(&limits, [2000, 500]), Some([640, 480]));
        limits.current_extent = extent(0, 0);
        assert_eq!(image_size(&limits, [2000, 500]), None);
    }

    #[test]
    fn only_pixels_with_the_brightness_curve_will_do() {
        let format = |format, color_space| vk::SurfaceFormatKHR { format, color_space };
        let usual = vk::ColorSpaceKHR::SRGB_NONLINEAR;
        let plain = format(vk::Format::B8G8R8A8_UNORM, usual);
        let wide = format(vk::Format::B8G8R8A8_SRGB, vk::ColorSpaceKHR::HDR10_ST2084_EXT);
        let good = format(vk::Format::R8G8B8A8_SRGB, usual);
        assert_eq!(pixels(&[plain, wide]).map(|p| p.format), None);
        assert_eq!(pixels(&[plain, wide, good]).map(|p| p.format), Some(vk::Format::R8G8B8A8_SRGB));
    }

    /// Everything that happens to a chain, on lavapipe.
    #[test]
    fn pictures_are_drawn_shown_dropped_and_drawn_again() {
        let gpu = gpu();
        let painter = Painter::new(&gpu, &Compiled::get().expect("the shaders")).expect("a painter");
        let canvas = Canvas::new(&gpu, &Arc::new(display())).expect("a canvas");
        for eye in 0..2 {
            gpu.context.fill(&canvas.eye(eye).texture, [1.0, 0.0, 0.0, 1.0]);
        }
        gpu.context.flush().expect("the eyes are red");
        let mut chain = Chain::new(&gpu, nowhere(&gpu), request(Pace::InOrder)).expect("images");
        chain.begin().expect("black");
        assert!(chain.count() >= 3 && chain.size() == Some([400, 200]));
        for number in 1..40 {
            // A surface that shows nothing lets go of its images at once, but
            // on a thread of its own.
            let start = std::time::Instant::now();
            while !chain.draw(&painter, &canvas).expect("it draws") {
                assert!(start.elapsed() < FIRST, "no image is let go of");
                std::thread::sleep(Duration::from_millis(1));
            }
            if number % 5 == 0 {
                // Something else in the same work goes wrong: all of it is dropped.
                gpu.context.fail(Error::refused("a test"));
                assert!(gpu.context.flush().is_err());
                assert!(chain.draw(&painter, &canvas).expect("it is drawn again"));
            }
            if number == 7 {
                gpu.context.flush().expect("work");
                let image = chain.drawn_image().expect("one is held");
                if image.request().usage.contains(vk::ImageUsageFlags::TRANSFER_SRC) {
                    let pixel = gpu.context.read(&image, Place::default(), [1, 1]).expect("a pixel");
                    let red = [pixel[0].max(pixel[2]), pixel[1], pixel[0].min(pixel[2])];
                    close(red, [255, 0, 0], 2);
                    gpu.context.ready_for(&image, Use::Present);
                }
            }
            gpu.context.flush().expect("work");
            chain.show(number).expect("it is shown");
        }
        // It goes with a picture that was drawn and dropped, and the next work
        // isn't held up by that.
        while !chain.draw(&painter, &canvas).expect("it draws") {
            std::thread::sleep(Duration::from_millis(1));
        }
        gpu.context.fail(Error::refused("a test"));
        assert!(gpu.context.flush().is_err());
        drop(chain);
        painter.draw(&canvas, &Picture::default()).expect("a picture");
        gpu.context.finish().expect("it is drawn");
        // The same when nobody has noticed yet that something went wrong.
        let mut chain = Chain::new(&gpu, nowhere(&gpu), request(Pace::InOrder)).expect("images");
        while !chain.draw(&painter, &canvas).expect("it draws") {
            std::thread::sleep(Duration::from_millis(1));
        }
        gpu.context.fail(Error::refused("a test"));
        drop(chain);
        painter.draw(&canvas, &Picture::default()).expect("a picture");
        gpu.context.finish().expect("it is drawn");
        assert_eq!(gpu.device.instance().complaints().unwrap_or_default(), Vec::<String>::new());
    }
}
