//! A device: one card, opened, with its queue.

use std::ffi::{CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ash::{ext, khr, vk};

use crate::card::{Card, CardChoice};
use crate::error::{Error, Result, Tried};
use crate::instance::Instance;

/// How to open a card.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeviceRequest<'a> {
    /// Extensions without which the caller can't do anything.
    pub needed: &'a [&'a CStr],
    /// Extensions that are taken when they are there; [`Device::has`] tells.
    pub wanted: &'a [&'a CStr],
    /// Ask for the work of this device to be done before that of other programs.
    /// [`Device::rank`] says what came of it.
    pub first: bool,
}

/// Before whose work the card does that of this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rank {
    /// Before everything else.
    Realtime,
    /// Before that of usual programs.
    High,
    /// When its turn comes.
    Usual,
}

/// Drawing without render passes: Vulkan 1.3 has the calls of the extension
/// under names of its own.
enum Rendering {
    Extension(khr::dynamic_rendering::Device),
    OfVulkan,
}

/// Calls that aren't there on every device.
struct Calls {
    /// Without it nothing can be drawn, only copied.
    rendering: Option<Rendering>,
    #[cfg(target_os = "linux")]
    memory_files: Option<khr::external_memory_fd::Device>,
    names: Option<ext::debug_utils::Device>,
}

/// An open graphics card.  May be used from any thread.
pub struct Device {
    instance: Arc<Instance>,
    card: Card,
    raw: ash::Device,
    calls: Calls,
    extensions: Vec<CString>,
    memory: vk::PhysicalDeviceMemoryProperties,
    limits: vk::PhysicalDeviceLimits,
    /// Samplers may look at more than the four nearest texels.
    anisotropic: bool,
    queue_family: u32,
    /// Bits of a time stamp that count; 0 when the queue has no clock.
    time_bits: u32,
    /// One thread at a time.
    queue: Mutex<vk::Queue>,
    rank: Rank,
    lost: AtomicBool,
    /// What the driver keeps of compiled programs.
    pub(crate) cache: vk::PipelineCache,
    own: bool,
}

/// Extensions this crate needs to draw, and since when Vulkan has them itself.
const TO_DRAW: [(&CStr, u32); 3] = [
    (khr::dynamic_rendering::NAME, vk::API_VERSION_1_3),
    (khr::depth_stencil_resolve::NAME, vk::API_VERSION_1_2),
    (khr::create_renderpass2::NAME, vk::API_VERSION_1_2),
];

/// Extensions a program's device needs so that this crate can share textures
/// with it.  The rest of what sharing takes is part of Vulkan 1.1.
#[cfg(target_os = "linux")]
pub const TO_SHARE: [&CStr; 1] = [khr::external_memory_fd::NAME];
/// The same where this crate doesn't share anything.
#[cfg(not(target_os = "linux"))]
pub const TO_SHARE: [&CStr; 0] = [];

/// The family whose queues can do everything: draw, compute and copy.
fn family(instance: &Instance, card: &Card) -> Result<(u32, u32)> {
    // SAFETY: the card belongs to the instance.
    let families = unsafe { instance.raw().get_physical_device_queue_family_properties(card.raw) };
    let index = families
        .iter()
        .position(|family| family.queue_flags.contains(vk::QueueFlags::GRAPHICS) && family.queue_count > 0)
        .ok_or_else(|| Error::refused(format!("{} can't draw", card.name)))?;
    Ok((index as u32, families[index].timestamp_valid_bits))
}

/// Whether pictures for a display can be given numbers, and be waited for by
/// them.  The two extensions for it do nothing without a feature each: when one
/// of the four is missing, they are taken out of the list.  So is the one that
/// tells of refreshes when the instance lacks its counterpart.
fn numbers_presents(instance: &Instance, card: &Card, extensions: &mut Vec<&CStr>) -> bool {
    if !instance.has(ext::display_surface_counter::NAME) {
        extensions.retain(|name| *name != ext::display_control::NAME);
    }
    let both = [khr::present_id::NAME, khr::present_wait::NAME];
    let mut ids = vk::PhysicalDevicePresentIdFeaturesKHR::default();
    let mut waits = vk::PhysicalDevicePresentWaitFeaturesKHR::default();
    let there = both.iter().all(|name| extensions.contains(name));
    if there {
        let mut all = vk::PhysicalDeviceFeatures2::default().push_next(&mut ids).push_next(&mut waits);
        // SAFETY: the card belongs to the instance, and the structures outlive the
        // call.
        unsafe { instance.raw().get_physical_device_features2(card.raw, &mut all) };
    }
    let works = there && ids.present_id == vk::TRUE && waits.present_wait == vk::TRUE;
    if !works {
        extensions.retain(|name| !both.contains(name));
    }
    works
}

impl Device {
    /// Open the card that is meant.
    pub fn open(instance: &Arc<Instance>, choice: CardChoice, request: &DeviceRequest<'_>) -> Result<Arc<Self>> {
        Self::open_card(instance, instance.card(choice)?, request)
    }

    /// Open a card.
    pub fn open_card(instance: &Arc<Instance>, card: Card, request: &DeviceRequest<'_>) -> Result<Arc<Self>> {
        // SAFETY: the card belongs to the instance.
        let there = unsafe { instance.raw().enumerate_device_extension_properties(card.raw) }.tried("asking a graphics card what it can do")?;
        let is_there = |name: &CStr| there.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        let version = card.version.min(instance.version());

        let to_draw = TO_DRAW.iter().filter(|(_, since)| version < *since).map(|(name, _)| *name);
        let mut extensions: Vec<&CStr> = to_draw.chain(TO_SHARE).chain(request.needed.iter().copied()).collect();
        let missing: Vec<_> = extensions.iter().filter(|name| !is_there(name)).map(|name| name.to_string_lossy()).collect();
        if !missing.is_empty() {
            return Err(Error::refused(format!(
                "the driver of {} ({}, Vulkan {}) lacks {}. A newer one may have it",
                card.name,
                card.driver,
                card.version_text(),
                missing.join(" and ")
            )));
        }
        extensions.extend(request.wanted.iter().filter(|name| is_there(name)));
        let numbered = numbers_presents(instance, &card, &mut extensions);
        // The older extension has the same content.
        let priority = [khr::global_priority::NAME, ext::global_priority::NAME].into_iter().find(|name| request.first && is_there(name));
        extensions.extend(priority);
        extensions.sort_unstable();
        extensions.dedup();

        // SAFETY: the card belongs to the instance.
        let features = unsafe { instance.raw().get_physical_device_features(card.raw) };
        let family = family(instance, &card)?;
        let mut rendering = vk::PhysicalDeviceDynamicRenderingFeatures::default();
        // SAFETY: as above; the structure outlives the call.
        unsafe {
            instance.raw().get_physical_device_features2(card.raw, &mut vk::PhysicalDeviceFeatures2::default().push_next(&mut rendering));
        }
        if rendering.dynamic_rendering != vk::TRUE {
            return Err(Error::refused(format!("the driver of {} ({}) can't draw without render passes", card.name, card.driver)));
        }

        let names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
        let wanted_features = vk::PhysicalDeviceFeatures::default().sampler_anisotropy(features.sampler_anisotropy == vk::TRUE);
        let create = |rank: Rank| {
            let mut global = vk::DeviceQueueGlobalPriorityCreateInfoKHR::default().global_priority(match rank {
                Rank::Realtime => vk::QueueGlobalPriorityKHR::REALTIME,
                Rank::High => vk::QueueGlobalPriorityKHR::HIGH,
                Rank::Usual => vk::QueueGlobalPriorityKHR::MEDIUM,
            });
            let mut queue = vk::DeviceQueueCreateInfo::default().queue_family_index(family.0).queue_priorities(&[1.0]);
            if rank != Rank::Usual {
                queue = queue.push_next(&mut global);
            }
            let queues = [queue];
            let mut rendering = vk::PhysicalDeviceDynamicRenderingFeatures::default().dynamic_rendering(true);
            let mut ids = vk::PhysicalDevicePresentIdFeaturesKHR::default().present_id(true);
            let mut waits = vk::PhysicalDevicePresentWaitFeaturesKHR::default().present_wait(true);
            let mut create = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queues)
                .enabled_extension_names(&names)
                .enabled_features(&wanted_features)
                .push_next(&mut rendering);
            if numbered {
                create = create.push_next(&mut ids).push_next(&mut waits);
            }
            // SAFETY: every structure outlives the call, and what they ask for
            // was found to be there.
            unsafe { instance.raw().create_device(card.raw, &create, None) }
        };
        let mut rank = if priority.is_some() { Rank::Realtime } else { Rank::Usual };
        let raw = loop {
            rank = match (create(rank), rank) {
                (Ok(raw), _) => break raw,
                (Err(error), Rank::Usual) => return Err(error).tried("opening the graphics card"),
                // Which rank is given, and to whom, is up to the driver and the
                // rights of this program.
                (Err(error), refused) => {
                    tracing::debug!(card = card.name, ?error, "the rank {refused:?} on the graphics card isn't given");
                    if refused == Rank::Realtime { Rank::High } else { Rank::Usual }
                }
            }
        };
        // SAFETY: a queue of the family that the device was made with.
        let queue = unsafe { raw.get_device_queue(family.0, 0) };
        tracing::info!(card = card.name, driver = card.driver, vulkan = card.version_text(), ?rank, "opened the graphics card");
        let anisotropic = wanted_features.sampler_anisotropy == vk::TRUE;
        let extensions = extensions.into_iter().map(CStr::to_owned).collect();
        Self::with(Arc::clone(instance), card, raw, extensions, family, queue, rank, anisotropic, true)
    }

    /// Use the device of the program this library is loaded into.  Only what
    /// the program enabled can be used: `extensions` are those it made the
    /// device with, as far as they are known.
    ///
    /// The queue has to be one that can draw.  Vulkan allows one thread at a
    /// time to use it, and only this crate's own threads know of each other: the
    /// program must not use it while a call of this crate runs that hands over
    /// work ([`crate::context::Context::flush`], [`crate::announcer::Announcer::signal`]).
    ///
    /// # Safety
    /// `raw`, `physical` and `queue`, a queue of the family `queue_family`,
    /// belong together and to `instance`, and live longer than the returned
    /// value and everything made with it.
    pub unsafe fn of_program(
        instance: Arc<Instance>,
        physical: vk::PhysicalDevice,
        raw: vk::Device,
        queue_family: u32,
        queue: vk::Queue,
        extensions: &[&CStr],
    ) -> Result<Arc<Self>> {
        let card = instance.card_of(physical)?;
        let raw = ash::Device::load(instance.raw().fp_v1_0(), raw);
        let extensions = extensions.iter().map(|name| (*name).to_owned()).collect();
        Self::with(instance, card, raw, extensions, (queue_family, 0), queue, Rank::Usual, false, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn with(
        instance: Arc<Instance>,
        card: Card,
        raw: ash::Device,
        extensions: Vec<CString>,
        (queue_family, time_bits): (u32, u32),
        queue: vk::Queue,
        rank: Rank,
        anisotropic: bool,
        own: bool,
    ) -> Result<Arc<Self>> {
        // SAFETY: the card belongs to the instance.
        let (memory, limits) = unsafe {
            (instance.raw().get_physical_device_memory_properties(card.raw), instance.raw().get_physical_device_properties(card.raw).limits)
        };
        let has = |name: &CStr| extensions.iter().any(|e| e.as_c_str() == name);
        let calls = Calls {
            rendering: own.then(|| match has(khr::dynamic_rendering::NAME) {
                true => Rendering::Extension(khr::dynamic_rendering::Device::new(instance.raw(), &raw)),
                false => Rendering::OfVulkan,
            }),
            #[cfg(target_os = "linux")]
            memory_files: has(khr::external_memory_fd::NAME).then(|| khr::external_memory_fd::Device::new(instance.raw(), &raw)),
            names: instance.has(ext::debug_utils::NAME).then(|| ext::debug_utils::Device::new(instance.raw(), &raw)),
        };
        // SAFETY: nothing else is needed for an empty cache.
        let cache = unsafe { raw.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) };
        // It only saves time.
        let cache = cache.unwrap_or_else(|error| {
            tracing::debug!(?error, "the graphics driver has no cache for programs");
            vk::PipelineCache::null()
        });
        Ok(Arc::new(Self {
            instance,
            card,
            raw,
            calls,
            extensions,
            memory,
            limits,
            anisotropic,
            queue_family,
            time_bits,
            queue: Mutex::new(queue),
            rank,
            lost: AtomicBool::new(false),
            cache,
            own,
        }))
    }

    /// The instance it was made with.
    pub fn instance(&self) -> &Arc<Instance> {
        &self.instance
    }

    /// Its card.
    pub fn card(&self) -> &Card {
        &self.card
    }

    /// The device with its calls, for what this crate doesn't do.
    pub fn raw(&self) -> &ash::Device {
        &self.raw
    }

    /// Whether it was opened with an extension.
    pub fn has(&self, extension: &CStr) -> bool {
        self.extensions.iter().any(|name| name.as_c_str() == extension)
    }

    /// What the card is limited to.
    pub fn limits(&self) -> &vk::PhysicalDeviceLimits {
        &self.limits
    }

    /// Whether samplers may look at more than the four nearest texels.
    pub fn is_anisotropic(&self) -> bool {
        self.anisotropic
    }

    /// Whether images of this format can be used like that.
    pub fn takes(&self, format: vk::Format, uses: vk::FormatFeatureFlags) -> bool {
        // SAFETY: plain call.
        let about = unsafe { self.instance.raw().get_physical_device_format_properties(self.card.raw, format) };
        about.optimal_tiling_features.contains(uses)
    }

    /// The family its queue belongs to.
    pub fn queue_family(&self) -> u32 {
        self.queue_family
    }

    /// Bits of a time stamp that count.
    pub fn time_bits(&self) -> u32 {
        self.time_bits
    }

    /// The queue.  Whoever hands over work, or a finished picture to a display,
    /// has it for itself until the guard is dropped.
    pub fn queue(&self) -> MutexGuard<'_, vk::Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before whose work that of this device is done.
    pub fn rank(&self) -> Rank {
        self.rank
    }

    /// True once the card has stopped working: everything made with this device
    /// is gone, and a new one is needed.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// Remember it when a call says that the device is lost.  Vulkan tells it
    /// to whoever happens to ask, and callers that use [`Self::raw`] should pass
    /// their results through here as well.
    pub fn noted<T>(&self, result: std::result::Result<T, vk::Result>) -> std::result::Result<T, vk::Result> {
        if matches!(result, Err(vk::Result::ERROR_DEVICE_LOST)) && !self.lost.swap(true, Ordering::AcqRel) {
            tracing::error!(card = self.card.name, driver = self.card.driver, "the graphics card stopped working or its driver was replaced");
        }
        result
    }

    /// Wait until the card has nothing to do for this device.
    pub fn wait_idle(&self) -> Result<()> {
        let _queue = self.queue();
        // SAFETY: nobody else uses the queue meanwhile.
        self.noted(unsafe { self.raw.device_wait_idle() }).tried("waiting for the graphics card")
    }

    /// Give something a name for debuggers and the validation layer.
    pub fn name<H: vk::Handle>(&self, thing: H, name: &str) {
        let Some(calls) = &self.calls.names else { return };
        let Ok(name) = CString::new(name) else { return };
        let about = vk::DebugUtilsObjectNameInfoEXT::default().object_handle(thing).object_name(&name);
        // SAFETY: the callers' things belong to this device.  Without the name
        // everything works as well.
        let _ = unsafe { calls.set_debug_utils_object_name(&about) };
    }

    /// Whether anything can be drawn with it.
    pub fn can_draw(&self) -> bool {
        self.calls.rendering.is_some()
    }

    /// # Safety
    /// As `vkCmdBeginRendering`, and [`Self::can_draw`].
    pub(crate) unsafe fn begin_rendering(&self, commands: vk::CommandBuffer, how: &vk::RenderingInfo<'_>) {
        match &self.calls.rendering {
            Some(Rendering::Extension(calls)) => calls.cmd_begin_rendering(commands, how),
            Some(Rendering::OfVulkan) => self.raw.cmd_begin_rendering(commands, how),
            None => {}
        }
    }

    /// # Safety
    /// As `vkCmdEndRendering`.
    pub(crate) unsafe fn end_rendering(&self, commands: vk::CommandBuffer) {
        match &self.calls.rendering {
            Some(Rendering::Extension(calls)) => calls.cmd_end_rendering(commands),
            Some(Rendering::OfVulkan) => self.raw.cmd_end_rendering(commands),
            None => {}
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn memory_files(&self) -> Result<&khr::external_memory_fd::Device> {
        self.calls
            .memory_files
            .as_ref()
            .ok_or_else(|| Error::refused("the program made its Vulkan device without VK_KHR_external_memory_fd, so it can't share textures"))
    }

    /// The kind of memory for something that may be in the kinds `allowed`: one
    /// with all of `needed`, and with `liked` if there is one.
    pub(crate) fn memory_type(&self, allowed: u32, needed: vk::MemoryPropertyFlags, liked: vk::MemoryPropertyFlags) -> Result<u32> {
        memory_type(&self.memory, allowed, needed, liked)
            .ok_or_else(|| Error::refused(format!("{} has no memory for this ({allowed:#x}, {needed:?})", self.card.name)))
    }
}

fn memory_type(
    memory: &vk::PhysicalDeviceMemoryProperties,
    allowed: u32,
    needed: vk::MemoryPropertyFlags,
    liked: vk::MemoryPropertyFlags,
) -> Option<u32> {
    let find = |flags: vk::MemoryPropertyFlags| {
        let types = memory.memory_types_as_slice().iter().enumerate();
        // The driver lists the faster ones first.
        types.filter(|(index, _)| allowed & (1 << index) != 0).find(|(_, kind)| kind.property_flags.contains(flags)).map(|(index, _)| index as u32)
    };
    find(needed | liked).or_else(|| find(needed))
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: everything made with the device holds on to it, so it is gone
        // by now, and nothing of it is in use.
        unsafe {
            self.raw.destroy_pipeline_cache(self.cache, None);
            if self.own {
                let _ = self.raw.device_wait_idle();
                self.raw.destroy_device(None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_taken_where_it_is_best() {
        let (local, visible) = (vk::MemoryPropertyFlags::DEVICE_LOCAL, vk::MemoryPropertyFlags::HOST_VISIBLE);
        let mut memory = vk::PhysicalDeviceMemoryProperties { memory_type_count: 3, ..Default::default() };
        for (kind, flags) in memory.memory_types.iter_mut().zip([visible, local, local | visible]) {
            kind.property_flags = flags;
        }
        let none = vk::MemoryPropertyFlags::empty();
        assert_eq!(memory_type(&memory, 0b111, visible, local), Some(2));
        assert_eq!(memory_type(&memory, 0b011, visible, local), Some(0), "what is liked isn't needed");
        assert_eq!(memory_type(&memory, 0b111, none, none), Some(0));
        assert_eq!(memory_type(&memory, 0b001, local, none), None);
    }
}
