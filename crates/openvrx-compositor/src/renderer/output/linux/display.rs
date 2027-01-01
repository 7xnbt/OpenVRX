//! A display that Vulkan controls itself, and what has to be given back
//! afterwards.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};

use openvrx_vulkan::ash::{ext, khr, vk};
use openvrx_vulkan::{Device, DeviceFile, Tried};

use super::chain::Surface;
use super::decide::{best_mode, best_plane, Mode, Plane};
use super::locked;
use super::refreshes::power;
use super::session::driver_lacks;
use crate::gpu::Gpu;
use crate::renderer::output::{distinct_rates, Refused};

/// The desktop's word that the display is this program's.  Dropping it gives
/// the display back.
pub trait Lease: Send {
    /// Why it doesn't hold any more, if the desktop has said so.  Doesn't wait.
    fn lost(&mut self) -> Option<String>;
}

/// The lease, for the display and for whoever asks whether it still holds.
pub type Leased = Arc<Mutex<dyn Lease>>;

/// Which file of the kernel this is.
pub fn device_file(file: &impl AsRawFd) -> Option<DeviceFile> {
    // SAFETY: the structure is filled in by the call, and zero is a valid value
    // for all of it.
    let about = unsafe {
        let mut about: libc::stat = std::mem::zeroed();
        (libc::fstat(file.as_raw_fd(), &mut about) == 0).then_some(about)?
    };
    let (major, minor) = (libc::major(about.st_rdev), libc::minor(about.st_rdev));
    (about.st_mode & libc::S_IFMT == libc::S_IFCHR).then(|| DeviceFile { major: major.into(), minor: minor.into() })
}

/// The kernel's file for the display, which the driver uses as well.
///
/// Vulkan doesn't say who closes it afterwards: Mesa does when the display is
/// released.  So the driver gets a copy, and afterwards the kernel is asked
/// whether that number still stands for this file.
struct Shared {
    ours: OwnedFd,
    drivers: RawFd,
}

impl Shared {
    fn new(ours: OwnedFd) -> std::io::Result<Self> {
        let drivers = std::os::fd::IntoRawFd::into_raw_fd(ours.try_clone()?);
        Ok(Self { ours, drivers })
    }

    /// The number still stands for the same open file.
    fn is_still_open(&self) -> bool {
        const KCMP_FILE: libc::c_long = 0;
        // SAFETY: plain call that compares two numbers of this process.
        let order = unsafe {
            let long = |number: i32| libc::c_long::from(number);
            let this = long(libc::getpid());
            libc::syscall(libc::SYS_kcmp, this, this, KCMP_FILE, long(self.ours.as_raw_fd()), long(self.drivers))
        };
        // Where the kernel doesn't answer, one number stays open for nothing.
        // The lease ends all the same.
        order == 0
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if self.is_still_open() {
            // SAFETY: it is this one's copy, which nobody else has closed.
            drop(unsafe { OwnedFd::from_raw_fd(self.drivers) });
        }
    }
}

/// A display that is this program's until this is dropped.
pub struct Taken {
    device: Arc<Device>,
    display: vk::DisplayKHR,
    // In the order in which things have to go, after the display was released.
    _file: Option<Shared>,
    _lease: Leased,
}

impl Taken {
    /// Take a display that was lent as a file of the kernel.
    pub fn by_file(gpu: &Gpu, connector: u32, file: OwnedFd, lease: Leased) -> Result<Self, Refused> {
        let instance = gpu.device.instance();
        needs(gpu, &[ext::acquire_drm_display::NAME])?;
        let calls = ext::acquire_drm_display::Instance::new(instance.entry(), instance.raw());
        let card = gpu.device.card().raw;
        let file = Shared::new(file).map_err(|e| Refused::for_now(format!("the headset's display can't be opened: {e}")))?;
        // SAFETY: the card belongs to the instance, and the file is open.
        let display = unsafe { calls.get_drm_display(card, file.drivers, connector) }.tried("finding the headset's display");
        let display = display.map_err(Refused::from)?;
        if display == vk::DisplayKHR::null() {
            return Err(Refused::for_now(
                "The graphics driver doesn't know the connector of the headset's display. Restart the PC after an update of the driver.",
            ));
        }
        // SAFETY: as above; the display is one of the card's.
        unsafe { calls.acquire_drm_display(card, file.drivers, display) }.map_err(|result| {
            Refused::for_now(format!(
                "The graphics driver doesn't take over the headset's display, although the desktop lends it ({result:?}). Close SteamVR \
                 and everything else for headsets."
            ))
        })?;
        Ok(Self { device: Arc::clone(&gpu.device), display, _file: Some(file), _lease: lease })
    }

    /// Look after a display that the driver has taken over by itself.
    ///
    /// # Safety
    /// The display belongs to the device's card, and this program has it.
    pub unsafe fn already(device: &Arc<Device>, display: vk::DisplayKHR, lease: Leased) -> Self {
        Self { device: Arc::clone(device), display, _file: None, _lease: lease }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let instance = self.device.instance();
        // SAFETY: the display is this program's, and nothing shows pictures on it
        // any more.
        let released = unsafe {
            power(&self.device, self.display, false);
            let calls = ext::direct_mode_display::Instance::new(instance.entry(), instance.raw());
            (calls.fp().release_display_ext)(self.device.card().raw, self.display).result()
        };
        if let Err(error) = released {
            tracing::warn!("the headset's display wasn't given back properly: {error:?}");
        }
    }
}

/// Whether the driver has what a headset's display takes, besides `also`.
pub fn needs(gpu: &Gpu, also: &[&std::ffi::CStr]) -> Result<(), Refused> {
    let instance = gpu.device.instance();
    let all = [khr::surface::NAME, khr::display::NAME, ext::direct_mode_display::NAME];
    match all.iter().chain(also).find(|name| !instance.has(name)) {
        None => Ok(()),
        Some(missing) => Err(driver_lacks(&gpu.name, gpu.vendor, &missing.to_string_lossy())),
    }
}

/// How a panel runs.
pub struct Running {
    pub surface: Surface,
    pub display: vk::DisplayKHR,
    pub hz: f64,
    pub rates: Vec<f32>,
}

/// Choose the mode and prepare the panel for pictures.
pub fn run(taken: Taken, headset: &str, size: [u32; 2], hz: f64) -> Result<Running, Refused> {
    let device = Arc::clone(&taken.device);
    let (instance, card, display) = (device.instance(), device.card().raw, taken.display);
    let calls = khr::display::Instance::new(instance.entry(), instance.raw());
    // SAFETY: the card and the display belong to the instance, and every
    // structure outlives its call.
    unsafe {
        let offered = calls.get_display_mode_properties(card, display).tried("asking the headset's display for its modes")?;
        let modes: Vec<_> = offered
            .iter()
            .map(|mode| Mode {
                size: [mode.parameters.visible_region.width, mode.parameters.visible_region.height],
                hz: f64::from(mode.parameters.refresh_rate) / 1000.0,
            })
            .collect();
        tracing::debug!(?modes, "modes of the headset's display");
        let Some(chosen) = best_mode(&modes, size, hz) else { return Err(Refused::no_mode(headset, size)) };
        let mode = offered[chosen].display_mode;
        let about = calls.get_physical_device_display_plane_properties(card).tried("asking for the planes of the graphics card")?;
        let mut planes = Vec::new();
        for (index, plane) in (0u32..).zip(&about) {
            let displays = calls.get_display_plane_supported_displays(card, index).tried("asking for the planes of the graphics card")?;
            let whole = |limits: vk::DisplayPlaneCapabilitiesKHR| {
                limits.supported_alpha.contains(vk::DisplayPlaneAlphaFlagsKHR::OPAQUE)
                    && limits.max_dst_extent.width >= size[0]
                    && limits.max_dst_extent.height >= size[1]
            };
            let fits = displays.contains(&display) && calls.get_display_plane_capabilities(card, mode, index).is_ok_and(whole);
            let elsewhere = plane.current_display != vk::DisplayKHR::null() && plane.current_display != display;
            planes.push(Plane { fits, elsewhere, level: plane.current_stack_index });
        }
        let Some(plane) = best_plane(&planes) else {
            tracing::debug!(?planes, "planes of the graphics card");
            return Err(Refused::for_now(format!(
                "The graphics card can't run the display of the {headset} besides the monitors. Unplug or switch off one of them."
            )));
        };
        let create = vk::DisplaySurfaceCreateInfoKHR::default()
            .display_mode(mode)
            .plane_index(plane as u32)
            .plane_stack_index(planes[plane].level)
            .transform(vk::SurfaceTransformFlagsKHR::IDENTITY)
            .global_alpha(1.0)
            .alpha_mode(vk::DisplayPlaneAlphaFlagsKHR::OPAQUE)
            .image_extent(vk::Extent2D { width: size[0], height: size[1] });
        let raw = calls.create_display_plane_surface(&create, None).tried("preparing the headset's display")?;
        let rates = distinct_rates(modes.iter().filter(|mode| mode.size == size).map(|mode| mode.hz));
        power(&device, display, true);
        let surface = Surface::new(instance, raw, Box::new(Mutex::new(taken)));
        Ok(Running { surface, display, hz: modes[chosen].hz, rates })
    }
}

/// Asks a lease once in a while whether it still holds.
pub struct Asked {
    lease: Leased,
    at_ns: u64,
}

/// How often.
const EVERY_NS: u64 = 250_000_000;

impl Asked {
    pub fn new(lease: Leased) -> Self {
        Self { lease, at_ns: 0 }
    }

    /// Why the lease is over, if it is.
    pub fn lost(&mut self, now_ns: u64) -> Option<String> {
        if now_ns.saturating_sub(self.at_ns) < EVERY_NS {
            return None;
        }
        self.at_ns = now_ns;
        locked(&*self.lease).lost()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_the_kernel_is_known_by_its_numbers() {
        let null = std::fs::File::open("/dev/null").expect("it is there");
        assert_eq!(device_file(&null), Some(DeviceFile { major: 1, minor: 3 }));
        assert_eq!(device_file(&std::fs::File::open("/proc/self/exe").expect("this program")), None);
    }

    #[test]
    fn the_drivers_copy_is_closed_once_whoever_does_it() {
        let open = || OwnedFd::from(std::fs::File::open("/dev/null").expect("it is there"));
        let is_open = |fd: RawFd| {
            // SAFETY: plain call.
            unsafe { libc::fcntl(fd, libc::F_GETFD) != -1 }
        };
        // A driver that leaves it alone.
        let shared = Shared::new(open()).expect("a copy");
        assert!(shared.is_still_open());
        // One that closes it, and somebody opens something else under that number.
        let closed = Shared::new(open()).expect("a copy");
        let other = open();
        // SAFETY: the number belongs to the test, which hands it on.
        assert_eq!(unsafe { libc::dup2(other.as_raw_fd(), closed.drivers) }, closed.drivers);
        assert!(!closed.is_still_open(), "it is another file now");
        let number = closed.drivers;
        drop(closed);
        assert!(is_open(number), "that one isn't this one's to close");
        // SAFETY: as above.
        unsafe { libc::close(number) };
        drop(shared);
    }
}
