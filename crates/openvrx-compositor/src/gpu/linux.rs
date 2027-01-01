//! The Vulkan device, and the textures and fences that cross process
//! boundaries.
//!
//! Textures are allocated here, as images whose memory is an opaque descriptor,
//! and opened by the programs (`openvrx_vulkan::share`).  A program's fence is a
//! number in memory that it shares with this process
//! ([`openvrx_ipc::finished`]): it says how far the program's card is.  Who may
//! touch which image when is settled by submission numbers, as on Windows
//! (see [`openvrx_ipc::shared`]).

mod common;

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use openvrx_ipc::descriptors::Parcel;
use openvrx_ipc::finished::{Finished, ENDED};
use openvrx_ipc::formats::{self, Format, FORMATS};
use openvrx_ipc::session::{AppErrorCode, SwapchainRequest, USAGE_UNORDERED};
use openvrx_vulkan::ash::vk::ImageUsageFlags;
use openvrx_vulkan::formats::from_dxgi;
use openvrx_vulkan::{share, CardChoice, Context, Device, DeviceFile, DeviceRequest, Error, Image, ImageRequest, Instance, InstanceRequest, Kind};

pub use common::{FenceState, Vendor};
pub use openvrx_vulkan::Rank;

use crate::api::ApiError;
use common::checked;

/// Which graphics card to use.  Without a card `First` and `Fastest` fail rather
/// than take the software renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterChoice {
    /// The one the system puts first.
    First,
    /// The one with the most memory of its own: on a laptop the graphics card
    /// rather than the processor's graphics.
    Fastest,
    /// A particular one, by [`Card::luid`].
    Luid(u64),
    /// Mesa's software renderer, for tests.
    Software,
}

impl From<AdapterChoice> for CardChoice {
    fn from(choice: AdapterChoice) -> Self {
        match choice {
            AdapterChoice::First => Self::First,
            AdapterChoice::Fastest => Self::Fastest,
            AdapterChoice::Luid(number) => Self::Number(number),
            AdapterChoice::Software => Self::Software,
        }
    }
}

/// A graphics card of this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Its number, by which every program finds the same card.  It takes the
    /// place of the LUID that adapters have on Windows.
    pub luid: u64,
    /// Its name.
    pub name: String,
    /// Who made it.
    pub vendor: Vendor,
    /// Bytes of memory of its own; for integrated graphics what they may take of
    /// the PC's.
    pub memory: u64,
    /// `/dev/dri/card*`, where its displays are.
    pub displays: Option<DeviceFile>,
}

impl From<&openvrx_vulkan::Card> for Card {
    fn from(card: &openvrx_vulkan::Card) -> Self {
        Self { luid: card.number, name: card.name.clone(), vendor: Vendor::from_pci(card.vendor), memory: card.memory, displays: card.display_file }
    }
}

fn instance(debug: bool, extensions: &[&std::ffi::CStr]) -> Result<Arc<Instance>, Error> {
    Instance::new(&InstanceRequest { name: c"OpenVRX", extensions, debug })
}

/// The graphics cards of this PC, without the software renderer.  One with two
/// drivers is there twice, under the same number.
pub fn cards() -> Result<Vec<Card>, Error> {
    let cards = instance(false, &[])?.cards()?;
    Ok(cards.iter().filter(|card| card.kind != Kind::Software).map(Card::from).collect())
}

/// How to open a card.
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuRequest<'a> {
    /// Look for mistakes, if Khronos' validation layer is installed.
    pub debug: bool,
    /// Ask for this device's work to be done before that of other programs.
    pub first: bool,
    /// Extensions of Vulkan that are taken when they are there, such as those for
    /// displays.
    pub of_instance: &'a [&'a std::ffi::CStr],
    /// The same for those of the device.
    pub of_device: &'a [&'a std::ffi::CStr],
}

/// A Vulkan device with the one context that draws with it.
///
/// The device may be used from any thread; the context belongs to whoever draws,
/// one thread at a time.
#[derive(Clone)]
pub struct Gpu {
    /// The device.
    pub device: Arc<Device>,
    /// What draws.
    pub context: Arc<Context>,
    /// Number of the card, see [`Card::luid`].
    pub luid: u64,
    /// Name of the card.
    pub name: String,
    /// Who made it.
    pub vendor: Vendor,
    /// What loads things from other threads, one at a time.
    loader: Arc<Mutex<Arc<Context>>>,
    /// What [`Gpu::shareable_formats`] found out.
    shareable: Arc<OnceLock<Vec<u32>>>,
}

impl Gpu {
    /// Create a device whose work goes first, if the driver allows that.
    pub fn new(choice: AdapterChoice, debug: bool) -> Result<Self, Error> {
        Self::open(choice, &GpuRequest { debug, first: true, ..Default::default() })
    }

    /// Create a device.
    pub fn open(choice: AdapterChoice, request: &GpuRequest<'_>) -> Result<Self, Error> {
        let instance = instance(request.debug, request.of_instance)?;
        let device = Device::open(&instance, choice.into(), &DeviceRequest { needed: &[], wanted: request.of_device, first: request.first })?;
        let card = Card::from(device.card());
        Ok(Self {
            context: Context::new(&device)?,
            loader: Arc::new(Mutex::new(Context::new(&device)?)),
            device,
            luid: card.luid,
            name: card.name,
            vendor: card.vendor,
            shareable: Arc::default(),
        })
    }

    /// Put something on the card from any thread, without coming between the work
    /// of whoever draws.  Waits until it is there, so afterwards everybody may
    /// use it.
    pub fn load(&self, what: impl FnOnce(&Context)) -> Result<(), Error> {
        self.apart(|loader| {
            what(loader);
            loader.finish()
        })
    }

    /// Do something with the context that isn't used to draw.
    fn apart<T>(&self, what: impl FnOnce(&Context) -> T) -> T {
        what(&self.loader.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Before whose work the card does that of this device.  Unlike on Windows
    /// that is settled when the device is made.
    pub fn rank(&self) -> Rank {
        self.device.rank()
    }

    /// The formats of [`formats::FORMATS`] that this card shares with other
    /// programs.  A small texture of each tells, once per device.
    pub fn shareable_formats(&self) -> &[u32] {
        self.shareable.get_or_init(|| {
            let works = |format: &&Format| {
                self.apart(|loader| share::allocate(loader, &shared_request(format, [16; 2]), 1))
                    .inspect_err(|e| tracing::info!("{} doesn't share textures of format {}: {e}", self.name, format.format))
                    .is_ok()
            };
            formats::FORMATS.iter().filter(works).map(|format| format.format).collect()
        })
    }

    /// Allocate the images of a swapchain.  Waits until the card has cleared
    /// them.
    pub fn create_shared_images(&self, request: &SwapchainRequest) -> Result<Vec<SharedTexture>, ApiError> {
        let (format, levels) = checked(request)?;
        let mut wanted = shared_request(format, [request.width, request.height]);
        wanted.mips = levels;
        wanted.layers = request.array_size;
        if request.usage & USAGE_UNORDERED != 0 && !format.depth {
            wanted.usage |= ImageUsageFlags::STORAGE;
        }
        // Programs get theirs while pictures are drawn.
        let images = self.apart(|loader| share::allocate(loader, &wanted, request.images)).map_err(|e| {
            // Another format helps only where this one never works.
            let never = !self.shareable_formats().contains(&request.format);
            ApiError::new(
                if never { AppErrorCode::UnsupportedFormat } else { AppErrorCode::Internal },
                format!("cannot allocate a shared {}x{} texture of format {}: {e}", request.width, request.height, request.format),
            )
        })?;
        Ok(images.into_iter().map(|(image, parcel)| SharedTexture { image, parcel }).collect())
    }

    /// Create the number by which another process says how far its card is.
    pub fn create_shared_fence(&self) -> std::io::Result<SharedFence> {
        let finished = Finished::create()?;
        let parcel = Parcel::new(finished.descriptor()?, String::new())?;
        Ok(SharedFence { finished, parcel, program: None })
    }

    /// True once the device was lost (driver update, crash of the GPU):
    /// everything made with it is gone.
    pub fn is_lost(&self) -> bool {
        self.device.is_lost()
    }
}

/// An image other processes can open, with one slice and one mip level.
fn shared_request(format: &Format, size: [u32; 2]) -> ImageRequest {
    let drawn = if format.depth { ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT } else { ImageUsageFlags::COLOR_ATTACHMENT };
    // Drivers store images better when they know that there is only one way to
    // look at them.
    let ways = FORMATS.iter().filter(|other| other.texture == format.texture).count();
    ImageRequest {
        other_views: ways > 1,
        // Unknown ones are found out by whoever allocates it.
        ..ImageRequest::new(size, from_dxgi(format.format).unwrap_or_default(), ImageUsageFlags::SAMPLED | drawn)
    }
}

/// A texture other processes can open.
pub struct SharedTexture {
    /// The image.
    pub image: Arc<Image>,
    parcel: Parcel,
}

impl SharedTexture {
    /// The number of its parcel ([`openvrx_ipc::descriptors::pass`]), valid
    /// while `self` exists.
    pub fn handle(&self) -> u64 {
        self.parcel.number()
    }
}

/// How far another process' card is.
pub struct SharedFence {
    finished: Finished,
    parcel: Parcel,
    /// The program, to notice when it ends.
    program: Option<OwnedFd>,
}

#[cfg(all(test, feature = "renderer"))]
impl Gpu {
    /// What a program does when its card has got as far as `value`.
    pub fn reach(&self, fence: &SharedFence, value: u64) {
        fence.finished.reached(value);
    }
}

impl SharedFence {
    /// The number of its parcel, valid while `self` exists.
    pub fn handle(&self) -> u64 {
        self.parcel.number()
    }

    /// From now on, notice when the process `pid` ends: the memory they share
    /// doesn't tell, as a fence of Windows does.
    pub fn watch(&mut self, pid: u32) {
        let Ok(number) = libc::pid_t::try_from(pid) else { return };
        // SAFETY: plain call; the new descriptor gets one owner.
        self.program = unsafe {
            let file = libc::syscall(libc::SYS_pidfd_open, number, 0);
            (file >= 0).then(|| OwnedFd::from_raw_fd(file as RawFd))
        };
        if self.program.is_none() {
            // The end of its connection tells as well, only later.
            tracing::debug!(pid, error = %std::io::Error::last_os_error(), "a program's process can't be watched");
        }
    }

    fn has_ended(&self) -> bool {
        self.program.as_ref().is_some_and(|program| {
            let mut poll = libc::pollfd { fd: program.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one structure that outlives the call, which doesn't wait.
            unsafe { libc::poll(&mut poll, 1, 0) == 1 }
        })
    }

    /// Whether `value` was reached.
    pub fn state(&self, value: u64) -> FenceState {
        let mut done = self.finished.number();
        // 0 is asked for to find out whether the program is still there.
        if done != ENDED && (value == 0 || done < value) && self.has_ended() {
            // Its last word may have come in between, but nobody needs the
            // picture of a program that has ended.
            self.finished.end();
            done = ENDED;
        }
        match done {
            ENDED => FenceState::Lost,
            done if done >= value => FenceState::Reached,
            _ => FenceState::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::formats::{BGRA8_SRGB, D32F, RGBA16F, RGBA8_SRGB};
    use openvrx_ipc::session::USAGE_ALL_MIPS;
    use openvrx_vulkan::Place;

    fn software() -> Gpu {
        Gpu::new(AdapterChoice::Software, true).expect("the software renderer")
    }

    /// Only looks.
    #[test]
    fn the_cards_of_this_pc_are_listed() {
        let cards = cards().expect("Vulkan lists its cards");
        for card in &cards {
            println!("{} ({}, {} MB, displays at {:?})", card.name, card.vendor.name(), card.memory >> 20, card.displays);
        }
        let software = software();
        assert!(cards.iter().all(|card| card.luid != software.luid));
        for choice in [AdapterChoice::First, AdapterChoice::Fastest] {
            assert!(Gpu::new(choice, false).map_or(cards.is_empty(), |gpu| cards.iter().any(|card| card.luid == gpu.luid)), "{choice:?}");
        }
        // Again after it was lost, by its number.
        assert_eq!(Gpu::new(AdapterChoice::Luid(software.luid), false).expect("the same one").name, software.name);
    }

    #[test]
    fn every_listed_format_can_be_shared() {
        let gpu = software();
        assert_eq!(gpu.shareable_formats(), FORMATS.map(|format| format.format));
        for format in &FORMATS {
            let mut request = SwapchainRequest::new(64, 32, 2, format.format);
            request.mip_count = 3;
            request.usage = USAGE_UNORDERED;
            let images = gpu.create_shared_images(&request).unwrap_or_else(|e| panic!("{format:?}: {e}"));
            assert_eq!(images.len(), 3);
            let made = images[0].image.request();
            assert_eq!((made.size, made.layers, made.mips), ([64, 32], 2, 3));
            assert_eq!(made.other_views, [RGBA8_SRGB, BGRA8_SRGB, 28, 87].contains(&format.format));
            let bytes = gpu.context.read(&images[2].image, Place { layer: 1, mip: 2, at: [15, 7] }, [1, 1]).expect("pixels");
            assert_eq!(bytes, vec![0; format.bytes as usize], "{format:?}");
        }
        assert_eq!(gpu.device.instance().complaints().unwrap_or_default(), Vec::<String>::new());
    }

    /// Swapchains are made on other threads than the one that draws.
    #[test]
    fn making_textures_leaves_the_drawing_alone() {
        let gpu = software();
        let request = SwapchainRequest::new(16, 16, 1, RGBA8_SRGB);
        let mine = gpu.create_shared_images(&request).unwrap();
        let before = gpu.context.submitted();
        // Something was begun, and it goes wrong.
        gpu.context.fill(&mine[0].image, [1.0; 4]);
        gpu.context.fail(Error::refused("mine"));
        std::thread::scope(|scope| scope.spawn(|| gpu.create_shared_images(&request).map(|_| ()).expect("that is nothing to them")).join().unwrap());
        gpu.shareable_formats();
        assert_eq!(gpu.context.submitted(), before, "nobody else hands it over");
        assert!(gpu.context.flush().unwrap_err().to_string().contains("mine"));
    }

    #[test]
    fn a_card_that_shares_fewer_formats_says_so() {
        let poor = Gpu { shareable: Arc::new(OnceLock::from(vec![RGBA8_SRGB])), ..software() };
        assert_eq!(poor.shareable_formats(), [RGBA8_SRGB]);
    }

    #[test]
    fn a_whole_chain_is_allocated_for_whoever_needs_it() {
        let gpu = software();
        let mut request = SwapchainRequest::new(100, 60, 2, RGBA8_SRGB);
        request.mip_count = 2;
        for (usage, levels) in [(0, 2), (USAGE_ALL_MIPS, 7)] {
            request.usage = usage;
            assert_eq!(gpu.create_shared_images(&request).unwrap()[0].image.request().mips, levels);
        }
    }

    #[test]
    fn impossible_textures_are_refused() {
        let gpu = software();
        let refused = |change: fn(&mut SwapchainRequest)| {
            let mut request = SwapchainRequest::new(64, 64, 1, RGBA8_SRGB);
            change(&mut request);
            gpu.create_shared_images(&request).err().expect("must be refused").code
        };
        assert_eq!(refused(|r| r.width = 0), AppErrorCode::Invalid);
        assert_eq!(refused(|r| r.height = 1 << 20), AppErrorCode::Invalid);
        assert_eq!(refused(|r| r.array_size = 2048), AppErrorCode::Invalid);
        assert_eq!(refused(|r| r.mip_count = 9), AppErrorCode::Invalid);
        assert_eq!(refused(|r| r.images = 1000), AppErrorCode::Invalid);
        assert_eq!(refused(|r| r.format = 45), AppErrorCode::UnsupportedFormat);
        assert!(gpu.create_shared_images(&SwapchainRequest::new(64, 64, 1, D32F)).is_ok());
        assert!(gpu.create_shared_images(&SwapchainRequest::new(64, 64, 1, RGBA16F)).is_ok());
    }

    #[test]
    fn fences_report_progress() {
        let fence = software().create_shared_fence().unwrap();
        assert_eq!((fence.state(0), fence.state(1)), (FenceState::Reached, FenceState::Pending));
        fence.finished.reached(3);
        assert_eq!((fence.state(3), fence.state(4)), (FenceState::Reached, FenceState::Pending));
    }

    #[test]
    fn a_program_that_ends_leaves_nothing_finished() {
        let mut fence = software().create_shared_fence().unwrap();
        let mut program = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        fence.watch(program.id());
        fence.finished.reached(1);
        assert_eq!((fence.state(0), fence.state(1), fence.state(2)), (FenceState::Reached, FenceState::Reached, FenceState::Pending));
        program.kill().unwrap();
        program.wait().unwrap();
        assert_eq!(fence.state(0), FenceState::Lost);
        assert_eq!(fence.state(1), FenceState::Lost, "it stays like that");
        // One that nobody can watch isn't taken for one that has ended.
        let mut fence = software().create_shared_fence().unwrap();
        fence.watch(u32::MAX);
        fence.watch(program.id());
        assert_eq!(fence.state(0), FenceState::Reached);
    }
}
