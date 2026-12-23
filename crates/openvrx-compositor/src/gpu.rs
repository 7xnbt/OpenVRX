//! The Direct3D 11 device, and the textures and fences that cross process
//! boundaries.
//!
//! Textures are allocated here and opened by the applications, as NT handles
//! without a keyed mutex: `D3D11_RESOURCE_MISC_SHARED | SHARED_NTHANDLE`.
//! Who may touch which image when is settled by submission numbers and a
//! shared fence per session (see [`openvrx_ipc::shared`]), which works for
//! Direct3D 11, Direct3D 12, Vulkan and OpenGL alike.

mod adapter_kind;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, OnceLock};

use openvrx_ipc::formats::{self, Format};
use openvrx_ipc::session::{AppErrorCode, SwapchainRequest, USAGE_ALL_MIPS, USAGE_UNORDERED};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device5, ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D, D3D11_BIND_DEPTH_STENCIL, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_DEBUG, D3D11_CREATE_DEVICE_FLAG,
    D3D11_FENCE_FLAG_SHARED, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIAdapter1, IDXGIDevice, IDXGIFactory4, IDXGIFactory6, IDXGIResource1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_NOT_FOUND, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::api::ApiError;

/// Largest texture side (a Direct3D 11 limit).
const MAX_SIZE: u32 = 16384;
/// Most array slices a program may ask for; two eyes need two.
const MAX_SLICES: u32 = 8;
/// Most images a program may ask for.
const MAX_IMAGES: u32 = 8;
/// `GENERIC_ALL`, the only access a shared fence takes.
const GENERIC_ALL: u32 = 0x1000_0000;

/// Which graphics adapter to use.  Without a card `First` and `Fastest` fail
/// rather than take Microsoft's software renderer, which Windows lists last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterChoice {
    /// The one Windows puts first: the one of the main monitor, or the one
    /// the user has chosen for OpenVRX in Windows' graphics settings.
    First,
    /// The one Windows names for high performance: on a laptop the graphics
    /// card rather than the processor's graphics.  The first one on a Windows
    /// that can't tell.
    Fastest,
    /// A particular one.
    Luid(u64),
    /// Microsoft's software renderer, for tests.
    Software,
}

impl AdapterChoice {
    /// This adapter was meant.  While the driver of the only card is being
    /// replaced, Windows lists nothing but its software renderer.
    fn allows(self, desc: &DXGI_ADAPTER_DESC1) -> bool {
        !matches!(self, Self::First | Self::Fastest) || !is_software(desc)
    }
}

/// Who made a graphics card, by its PCI vendor number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    /// NVIDIA.
    Nvidia,
    /// AMD, ATI's cards included.
    Amd,
    /// Intel.
    Intel,
    /// Anybody else, Microsoft's software renderer included.
    Other(u32),
}

impl Vendor {
    /// The maker with this PCI vendor number.
    pub fn from_pci(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            // ATI's number, which AMD's cards carry, and AMD's own.
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            other => Self::Other(other),
        }
    }

    /// Its name, for the user.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
            Self::Intel => "Intel",
            Self::Other(_) => "another maker",
        }
    }
}

/// A graphics card of this PC, as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// LUID of its adapter.
    pub luid: u64,
    /// Its name.
    pub name: String,
    /// Who made it.
    pub vendor: Vendor,
    /// Bytes of memory of its own; zero for graphics that use the main
    /// memory.  The card with more of it is nearly always the faster one.
    pub memory: u64,
    /// It is no card of its own, but stands for the monitors a program makes
    /// up, such as those for streaming the desktop.  Windows lists it under the
    /// name and with the memory of the card that draws for them.
    pub made_up: bool,
}

impl Card {
    fn from_desc(desc: &DXGI_ADAPTER_DESC1) -> Self {
        Self {
            luid: luid_to_u64(desc.AdapterLuid),
            name: String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned(),
            vendor: Vendor::from_pci(desc.VendorId),
            memory: desc.DedicatedVideoMemory as u64,
            made_up: adapter_kind::stands_for_made_up_monitors(desc.AdapterLuid),
        }
    }
}

/// The graphics cards of this PC, without Microsoft's software renderer.  One
/// can be there twice, see [`Card::made_up`].
pub fn cards() -> windows::core::Result<Vec<Card>> {
    // SAFETY: plain COM calls whose results are checked.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let mut found = Vec::new();
        for index in 0.. {
            let adapter = match factory.EnumAdapters1(index) {
                Ok(adapter) => adapter,
                // `DXGI_ERROR_NOT_FOUND` past the last one.
                Err(_) => break,
            };
            let desc = adapter.GetDesc1()?;
            if !is_software(&desc) {
                found.push(Card::from_desc(&desc));
            }
        }
        Ok(found)
    }
}

/// Vendor and device number of Microsoft's basic adapter.
const BASIC_ADAPTER: (u32, u32) = (0x1414, 0x8C);

/// It is Microsoft's software renderer.  While the driver of a graphics card
/// doesn't work, Windows puts it in the card's place, and it isn't marked as
/// software there: then only its numbers tell.
fn is_software(desc: &DXGI_ADAPTER_DESC1) -> bool {
    desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || (desc.VendorId, desc.DeviceId) == BASIC_ADAPTER
}

/// LUID as one number: the high part in the upper half.
pub fn luid_to_u64(luid: LUID) -> u64 {
    (luid.HighPart as u32 as u64) << 32 | u64::from(luid.LowPart)
}

/// The inverse of [`luid_to_u64`].
pub fn luid_from_u64(value: u64) -> LUID {
    LUID { LowPart: value as u32, HighPart: (value >> 32) as i32 }
}

/// A Direct3D 11 device with its immediate context.
///
/// The device may be used from any thread; the context belongs to whoever
/// draws, one thread at a time.
#[derive(Clone)]
pub struct Gpu {
    /// The device.
    pub device: ID3D11Device5,
    /// Its immediate context.
    pub context: ID3D11DeviceContext4,
    /// LUID of the adapter.
    pub luid: u64,
    /// Name of the adapter.
    pub name: String,
    /// Who made it.
    pub vendor: Vendor,
    /// What [`Gpu::shareable_formats`] found out.
    shareable: Arc<OnceLock<Vec<u32>>>,
}

/// Before whose work the graphics card runs that of this process.
///
/// Measured on an RTX 4060 with Windows 11, where the card does its scheduling
/// itself, while another program kept it busy: with `High` the compositor's
/// pictures waited as long as without any rank, with `Realtime` nearly as short
/// as on an idle card.  See `renderer/output/race.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rank {
    /// `D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH`.
    High,
    /// `D3DKMT_SCHEDULINGPRIORITYCLASS_REALTIME`.  Windows versions differ in
    /// whom they give it to; where it is refused, `High` is taken.  NVIDIA's
    /// video encoder is known to get stuck in a process that has it, so it is
    /// only for pictures that no driver in this process encodes.
    Realtime,
}

impl Rank {
    fn class(self) -> i32 {
        match self {
            Self::High => 4,
            Self::Realtime => 5,
        }
    }

    /// Give it to this process, or the next lower one if Windows doesn't.
    /// Returns which one it has now.
    pub fn take(self) -> Result<Self, String> {
        match (set_process_class(self.class()), self) {
            (Ok(()), rank) => Ok(rank),
            (Err(refused), Self::Realtime) => {
                tracing::debug!("the realtime rank on the graphics card isn't given: {refused}");
                Self::High.take()
            }
            (Err(refused), Self::High) => Err(refused),
        }
    }
}

/// The highest value of `IDXGIDevice::SetGPUThreadPriority`.
const GPU_THREAD_PRIORITY: i32 = 7;

impl Gpu {
    /// Run this device's work before that of others of the same [`Rank`].
    pub fn go_first(&self) -> windows::core::Result<()> {
        // SAFETY: a plain COM call on a live device.
        self.device.cast::<IDXGIDevice>().and_then(|device| unsafe { device.SetGPUThreadPriority(GPU_THREAD_PRIORITY) })
    }

    /// Create a device.  With `debug`, the Direct3D debug layer is used when
    /// it is installed.
    pub fn new(choice: AdapterChoice, debug: bool) -> windows::core::Result<Self> {
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let adapter: IDXGIAdapter1 = match choice {
                AdapterChoice::First => factory.EnumAdapters1(0)?,
                AdapterChoice::Fastest => match factory.cast::<IDXGIFactory6>() {
                    Ok(newer) => newer.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)?,
                    // Older than Windows 10 1803.
                    Err(_) => factory.EnumAdapters1(0)?,
                },
                AdapterChoice::Luid(luid) => factory.EnumAdapterByLuid(luid_from_u64(luid))?,
                AdapterChoice::Software => factory.EnumWarpAdapter()?,
            };
            let desc = adapter.GetDesc1()?;
            if !choice.allows(&desc) {
                return Err(DXGI_ERROR_NOT_FOUND.into());
            }
            let create = |flags: D3D11_CREATE_DEVICE_FLAG| {
                let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
                let (mut device, mut context) = (None, None);
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
                Ok::<_, windows::core::Error>((device, context))
            };
            let debugged = debug.then(|| create(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_DEBUG).ok()).flatten();
            let (device, context) = match debugged {
                Some(pair) => pair,
                None => create(D3D11_CREATE_DEVICE_BGRA_SUPPORT)?,
            };
            let missing = || windows::core::Error::from(windows::Win32::Foundation::E_POINTER);
            let card = Card::from_desc(&desc);
            Ok(Self {
                device: device.ok_or_else(missing)?.cast()?,
                context: context.ok_or_else(missing)?.cast()?,
                luid: card.luid,
                name: card.name,
                vendor: card.vendor,
                shareable: Arc::default(),
            })
        }
    }

    /// The formats of [`formats::FORMATS`] that this card shares with other
    /// programs.
    ///
    /// Direct3D promises that only for some of them; the packed floats and
    /// the depth formats are up to the driver.  A small texture of each tells,
    /// once per device.
    pub fn shareable_formats(&self) -> &[u32] {
        self.shareable.get_or_init(|| {
            let works = |format: &&Format| {
                let desc = shared_desc(format, [16; 2]);
                self.create_shared_texture(&desc)
                    .inspect_err(|e| tracing::info!("{} doesn't share textures of format {}: {e}", self.name, format.format))
                    .is_ok()
            };
            formats::FORMATS.iter().filter(works).map(|format| format.format).collect()
        })
    }

    /// Allocate the images of a swapchain.
    pub fn create_shared_images(&self, request: &SwapchainRequest) -> Result<Vec<SharedTexture>, ApiError> {
        let invalid = |message: String| ApiError::new(AppErrorCode::Invalid, message);
        let format = formats::find(request.format)
            .ok_or_else(|| ApiError::new(AppErrorCode::UnsupportedFormat, format!("textures of format {} can't be shared", request.format)))?;
        if !(1..=MAX_SIZE).contains(&request.width) || !(1..=MAX_SIZE).contains(&request.height) {
            return Err(invalid(format!("textures of {}x{} pixels", request.width, request.height)));
        }
        let most_mips = 32 - request.width.max(request.height).leading_zeros();
        if !(1..=MAX_SLICES).contains(&request.array_size)
            || !(1..=most_mips).contains(&request.mip_count)
            || !(1..=MAX_IMAGES).contains(&request.images)
        {
            return Err(invalid(format!(
                "{} images with {} slices and {} mip levels",
                request.images, request.array_size, request.mip_count
            )));
        }
        let mut desc = shared_desc(format, [request.width, request.height]);
        desc.MipLevels = if request.usage & USAGE_ALL_MIPS != 0 { most_mips } else { request.mip_count };
        desc.ArraySize = request.array_size;
        if request.usage & USAGE_UNORDERED != 0 && !format.depth {
            desc.BindFlags |= D3D11_BIND_UNORDERED_ACCESS.0 as u32;
        }
        (0..request.images)
            .map(|_| {
                self.create_shared_texture(&desc).map_err(|e| {
                    // Another format helps only where this one never works.
                    let never = !self.shareable_formats().contains(&request.format);
                    ApiError::new(
                        if never { AppErrorCode::UnsupportedFormat } else { AppErrorCode::Internal },
                        format!("cannot allocate a shared {}x{} texture of format {}: {e}", request.width, request.height, request.format),
                    )
                })
            })
            .collect()
    }

    fn create_shared_texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> windows::core::Result<SharedTexture> {
        // SAFETY: plain COM calls whose results are checked; the handle is
        // new and owned by nobody else.
        unsafe {
            let mut texture = None;
            self.device.CreateTexture2D(desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(
                None,
                DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                PCWSTR::null(),
            )?;
            Ok(SharedTexture { texture, handle: OwnedHandle::from_raw_handle(handle.0) })
        }
    }

    /// Create a fence another process can signal.
    pub fn create_shared_fence(&self) -> windows::core::Result<SharedFence> {
        // SAFETY: as above.
        unsafe {
            let mut fence: Option<ID3D11Fence> = None;
            self.device.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence)?;
            let fence = fence.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            let handle = fence.CreateSharedHandle(None, GENERIC_ALL, PCWSTR::null())?;
            Ok(SharedFence { fence, handle: OwnedHandle::from_raw_handle(handle.0) })
        }
    }

    /// True once the device was lost (driver update, crash of the GPU):
    /// everything made with it is gone.
    pub fn is_lost(&self) -> bool {
        // SAFETY: plain COM call.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }
}

/// A texture other processes can open, with one slice and one mip level.
fn shared_desc(format: &Format, [width, height]: [u32; 2]) -> D3D11_TEXTURE2D_DESC {
    let drawn = if format.depth { D3D11_BIND_DEPTH_STENCIL } else { D3D11_BIND_RENDER_TARGET };
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT(format.texture as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | drawn.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
    }
}

/// A texture other processes can open.
pub struct SharedTexture {
    /// The texture.
    pub texture: ID3D11Texture2D,
    handle: OwnedHandle,
}

impl SharedTexture {
    /// Its NT handle, valid while `self` exists.
    pub fn handle(&self) -> u64 {
        self.handle.as_raw_handle() as u64
    }
}

/// Whether a fence reached a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceState {
    /// The work is done.
    Reached,
    /// Not yet.
    Pending,
    /// The program that signals the fence died; nothing it left unfinished
    /// will ever be.
    Lost,
}

/// A fence another process signals.
pub struct SharedFence {
    /// The fence.
    pub fence: ID3D11Fence,
    handle: OwnedHandle,
}

impl SharedFence {
    /// Its NT handle, valid while `self` exists.
    pub fn handle(&self) -> u64 {
        self.handle.as_raw_handle() as u64
    }

    /// Whether `value` was reached.
    ///
    /// When a program ends without releasing its graphics device, Windows
    /// sets its fences to the highest number there is, so a plain comparison
    /// would take every unfinished image for a finished one.
    pub fn state(&self, value: u64) -> FenceState {
        // SAFETY: plain COM call.
        match unsafe { self.fence.GetCompletedValue() } {
            u64::MAX => FenceState::Lost,
            done if done >= value => FenceState::Reached,
            _ => FenceState::Pending,
        }
    }
}

/// A handle number as the Windows type.
pub fn handle(value: u64) -> HANDLE {
    HANDLE(value as *mut core::ffi::c_void)
}

/// `D3DKMTSetProcessSchedulingPriorityClass` of `gdi32.dll`, which Windows
/// documents for drivers' headers only, so it is looked up by name.
fn set_process_class(class: i32) -> Result<(), String> {
    type SetClass = unsafe extern "system" fn(HANDLE, i32) -> i32;
    // SAFETY: gdi32 is part of every Windows; the function has had this
    // signature since Windows Vista.  Both calls are checked.
    unsafe {
        let gdi = LoadLibraryW(windows::core::w!("gdi32.dll")).map_err(|e| e.to_string())?;
        let found = GetProcAddress(gdi, windows::core::s!("D3DKMTSetProcessSchedulingPriorityClass"))
            .ok_or_else(|| "this Windows doesn't have D3DKMTSetProcessSchedulingPriorityClass".to_owned())?;
        let set: SetClass = std::mem::transmute(found);
        match set(GetCurrentProcess(), class) {
            0 => Ok(()),
            status => Err(format!("Windows answered with status {:#010x}", status as u32)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::formats::{D32F, FORMATS, RGBA8_SRGB};

    #[test]
    fn luids_survive_the_round_trip() {
        let luid = LUID { LowPart: 0xD9D6, HighPart: -2 };
        assert_eq!(luid_from_u64(luid_to_u64(luid)), luid);
        assert_eq!(luid_to_u64(LUID { LowPart: 0xFFFF_FFFF, HighPart: 1 }), 0x1_FFFF_FFFF);
    }

    #[test]
    fn makers_are_known_by_their_numbers() {
        assert_eq!([0x10DE, 0x1002, 0x1022, 0x8086].map(Vendor::from_pci), [Vendor::Nvidia, Vendor::Amd, Vendor::Amd, Vendor::Intel]);
        assert_eq!(Vendor::from_pci(0x1414), Vendor::Other(0x1414));
    }

    /// Only looks.
    #[test]
    fn the_cards_of_this_pc_are_listed() {
        let cards = cards().expect("Windows lists its graphics cards");
        for card in &cards {
            println!("{} ({}, {} MB{})", card.name, card.vendor.name(), card.memory >> 20, if card.made_up { ", for made-up monitors" } else { "" });
        }
        assert!(cards.is_empty() || cards.iter().any(|card| !card.made_up), "somebody has to draw: {cards:?}");
        // The fastest one is a card of this list, unless there is none.
        let fastest = Gpu::new(AdapterChoice::Fastest, false);
        if let Ok(gpu) = fastest {
            assert!(cards.iter().any(|c| c.luid == gpu.luid) || cards.is_empty(), "{} isn't listed", gpu.name);
        }
        let software = Gpu::new(AdapterChoice::Software, false).expect("software device");
        assert!(cards.iter().all(|c| c.luid != software.luid));
    }

    #[test]
    fn every_listed_format_can_be_shared() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("software device");
        for format in &FORMATS {
            let mut request = SwapchainRequest::new(64, 32, 2, format.format);
            request.mip_count = 3;
            let images = gpu.create_shared_images(&request).unwrap_or_else(|e| panic!("{format:?}: {e}"));
            assert_eq!(images.len(), 3);
            let other = Gpu::new(AdapterChoice::Luid(gpu.luid), false);
            // The software adapter can't be found by its LUID everywhere, so
            // open it with the same device then.
            let other = other.unwrap_or_else(|_| gpu.clone());
            let opened: ID3D11Texture2D = unsafe { other.device.OpenSharedResource1(handle(images[0].handle())) }.expect("open");
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { opened.GetDesc(&mut desc) };
            assert_eq!((desc.Width, desc.Height, desc.ArraySize, desc.MipLevels), (64, 32, 2, 3));
        }
    }

    /// Which formats a card shares is asked, not assumed.  Every one that is
    /// named has to work, with views to draw and to look through.
    #[test]
    fn what_a_card_shares_is_found_out() {
        for choice in [AdapterChoice::Software, AdapterChoice::First] {
            let gpu = match Gpu::new(choice, false) {
                Ok(gpu) => gpu,
                Err(e) => {
                    eprintln!("skipped: there is no graphics card to try it on ({e})");
                    continue;
                }
            };
            let shared = gpu.shareable_formats();
            println!("{}: {shared:?}", gpu.name);
            assert!(shared.contains(&RGBA8_SRGB), "{} can't even share the usual one", gpu.name);
            for format in shared {
                assert!(gpu.create_shared_images(&SwapchainRequest::new(64, 32, 2, *format)).is_ok(), "{format} on {}", gpu.name);
            }
        }
        // A card that shares fewer says so in a way that programs understand.
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("software device");
        let poor = Gpu { shareable: Arc::new(OnceLock::from(vec![RGBA8_SRGB])), ..gpu };
        assert_eq!(poor.shareable_formats(), [RGBA8_SRGB]);
    }

    #[test]
    fn a_whole_chain_is_allocated_for_whoever_needs_it() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("software device");
        let mut request = SwapchainRequest::new(100, 60, 2, RGBA8_SRGB);
        request.mip_count = 2;
        for (usage, levels) in [(0, 2), (USAGE_ALL_MIPS, 7)] {
            request.usage = usage;
            let images = gpu.create_shared_images(&request).unwrap();
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { images[0].texture.GetDesc(&mut desc) };
            assert_eq!(desc.MipLevels, levels);
        }
    }

    #[test]
    fn impossible_textures_are_refused() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("software device");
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
    }

    #[test]
    fn the_software_renderer_is_only_taken_when_it_is_meant() {
        let software = DXGI_ADAPTER_DESC1 { Flags: DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, ..Default::default() };
        let in_place_of_a_card = DXGI_ADAPTER_DESC1 { VendorId: 0x1414, DeviceId: 0x8C, ..Default::default() };
        for choice in [AdapterChoice::First, AdapterChoice::Fastest] {
            assert!(!choice.allows(&software), "{choice:?}");
            assert!(!choice.allows(&in_place_of_a_card), "{choice:?}");
            assert!(choice.allows(&DXGI_ADAPTER_DESC1::default()), "{choice:?}");
            // On a PC without a card there is nothing to take.
            let cards = cards().expect("Windows lists the cards");
            assert!(Gpu::new(choice, false).map_or(cards.is_empty(), |gpu| cards.iter().any(|card| card.luid == gpu.luid)), "{choice:?}");
        }
        // Again after it was lost, by its number.
        assert!(AdapterChoice::Software.allows(&software) && AdapterChoice::Luid(1).allows(&software));
    }

    /// What Windows says the process has.
    fn process_class() -> i32 {
        type GetClass = unsafe extern "system" fn(HANDLE, *mut i32) -> i32;
        let mut class = -1;
        // SAFETY: as in `set_process_class`; the call fills in `class`.
        unsafe {
            let gdi = LoadLibraryW(windows::core::w!("gdi32.dll")).expect("part of Windows");
            let found = GetProcAddress(gdi, windows::core::s!("D3DKMTGetProcessSchedulingPriorityClass")).expect("part of Windows");
            let get: GetClass = std::mem::transmute(found);
            assert_eq!(get(GetCurrentProcess(), &mut class), 0);
        }
        class
    }

    #[test]
    fn the_rank_that_is_reported_is_the_one_the_process_has() {
        for wanted in [Rank::Realtime, Rank::High] {
            // A Windows that gives none says so.
            let Ok(got) = wanted.take().inspect_err(|e| println!("{wanted:?} is refused: {e}")) else { continue };
            println!("asked for {wanted:?}, got {got:?}");
            assert_eq!(process_class(), got.class());
            assert!(got == wanted || wanted == Rank::Realtime, "only the highest one has something below it");
        }
    }

    #[test]
    fn fences_report_progress() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("software device");
        let fence = gpu.create_shared_fence().unwrap();
        assert_eq!(fence.state(0), FenceState::Reached);
        assert_eq!(fence.state(1), FenceState::Pending);
        unsafe {
            gpu.context.Signal(&fence.fence, 1).unwrap();
            gpu.context.Flush();
        }
        let start = std::time::Instant::now();
        while fence.state(1) == FenceState::Pending && start.elapsed().as_secs() < 5 {
            std::thread::yield_now();
        }
        assert_eq!(fence.state(1), FenceState::Reached);
    }
}
