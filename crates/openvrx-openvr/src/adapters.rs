//! The graphics card that the headset is connected to, as each graphics
//! interface names it.

use std::ffi::{c_char, c_void, CStr};

use ash::vk::{self, Handle};
use openvrx_client::graphics::vulkan::card_number;
use openvrx_core::display::PixelRect;
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

/// There is no DXGI on Linux.
#[cfg(not(windows))]
pub fn dxgi_index(_card: u64) -> Option<i32> {
    None
}

/// There is no DXGI on Linux.
#[cfg(not(windows))]
pub fn dxgi_output(_card: u64, _window: PixelRect) -> Option<i32> {
    None
}

/// Its number in DXGI's list, which is what `EnumAdapters` takes.
#[cfg(windows)]
pub fn dxgi_index(luid: u64) -> Option<i32> {
    // SAFETY: plain calls; the objects are let go of at the end.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().inspect_err(|error| tracing::warn!(%error, "DXGI can't be used")).ok()?;
        for index in 0.. {
            let description = factory.EnumAdapters1(index).ok()?.GetDesc1().ok()?;
            let found = description.AdapterLuid;
            if u64::from(found.HighPart as u32) << 32 | u64::from(found.LowPart) == luid {
                return i32::try_from(index).ok();
            }
        }
    }
    None
}

/// The number of the output whose part of the desktop this is.
#[cfg(windows)]
pub fn dxgi_output(luid: u64, window: PixelRect) -> Option<i32> {
    let index = u32::try_from(dxgi_index(luid)?).ok()?;
    // SAFETY: plain calls; the objects are let go of at the end.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = factory.EnumAdapters1(index).ok()?;
        for output in 0.. {
            let area = adapter.EnumOutputs(output).ok()?.GetDesc().ok()?.DesktopCoordinates;
            if (area.left, area.top) == (window.x, window.y) {
                return i32::try_from(output).ok();
            }
        }
    }
    None
}

/// Its `VkPhysicalDevice` in a program's `VkInstance`.
///
/// # Safety
/// `instance` is null or a live instance.
pub unsafe fn vulkan(instance: *mut c_void, luid: u64) -> Option<*mut c_void> {
    let instance = vk::Instance::from_raw(instance as u64);
    if instance == vk::Instance::null() {
        return None;
    }
    // SAFETY: the system's own library; a program with an instance has it
    // loaded already, and this reference keeps it.
    let entry = unsafe { ash::Entry::load() }.inspect_err(|error| tracing::warn!(%error, "Vulkan can't be used")).ok()?;
    let find = |name: &CStr| {
        let name: *const c_char = name.as_ptr();
        // SAFETY: the instance is live.
        unsafe { entry.get_instance_proc_addr(instance, name) }
    };
    let enumerate = find(c"vkEnumeratePhysicalDevices")?;
    // Part of Vulkan 1.1, and an extension before.  OpenVRX asks programs for
    // that extension.
    let Some(describe) = find(c"vkGetPhysicalDeviceProperties2").or_else(|| find(c"vkGetPhysicalDeviceProperties2KHR")) else {
        tracing::warn!("the program's Vulkan instance can't say which graphics card is which");
        return None;
    };
    // SAFETY: these are the types of the functions with these names, and
    // every structure is complete.
    unsafe {
        let enumerate = std::mem::transmute::<unsafe extern "system" fn(), vk::PFN_vkEnumeratePhysicalDevices>(enumerate);
        let describe = std::mem::transmute::<unsafe extern "system" fn(), vk::PFN_vkGetPhysicalDeviceProperties2>(describe);
        let mut count = 0;
        enumerate(instance, &mut count, std::ptr::null_mut()).result().ok()?;
        let mut cards = vec![vk::PhysicalDevice::null(); count as usize];
        enumerate(instance, &mut count, cards.as_mut_ptr()).result().ok()?;
        cards.truncate(count as usize);
        for card in cards {
            let mut id = vk::PhysicalDeviceIDProperties::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
            describe(card, &mut properties);
            if card_number(&id) == Some(luid) {
                return Some(card.as_raw() as *mut c_void);
            }
        }
    }
    tracing::warn!("Vulkan doesn't know the graphics card {luid:#x}, which drives the headset");
    None
}
