//! Programs that draw with Direct3D 12.

mod commands;

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::{Arc, Mutex};

use openvrx_core::display::PixelRect;
use openvrx_ipc::session::SwapchainRequest;
use windows::core::{IUnknown, Interface};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource, D3D12_BOX, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_DEPTH_WRITE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RESOLVE_DEST, D3D12_RESOURCE_STATE_RESOLVE_SOURCE, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use self::commands::{transition, Commands};
use super::copying::{self, Area, Kept, Texture};
use super::{GraphicsDevice, Source, SourceInfo, SwapchainImages};
use crate::connection::lock;
use crate::ClientError;

/// A program's Direct3D 12 device and the queue it draws on.
///
/// Any thread may use a queue at any time, so this can be called from
/// anywhere.  What [`GraphicsDevice::signal`], [`GraphicsDevice::copy`] and
/// the images' functions have the GPU do comes after everything the program
/// gave this queue before the call, and before everything it gives it later.
///
/// Images are in the states OpenXR promises: `RENDER_TARGET` for colours,
/// `DEPTH_WRITE` for depth.  A [`Source`] has to be in
/// `PIXEL_SHADER_RESOURCE`, as OpenVR demands it, and is so again after the
/// copy.
pub struct Direct3D12 {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    commands: Arc<Mutex<Commands>>,
    fence: Mutex<Option<ID3D12Fence>>,
    /// Where multisampled textures are resolved to.
    resolved: Kept<ID3D12Resource>,
}

fn failed(what: &str) -> impl Fn(windows::core::Error) -> ClientError + '_ {
    move |error| ClientError::Graphics(format!("Direct3D 12: {what}: {error}"))
}

/// The object behind a pointer of the program, with a reference of our own.
///
/// # Safety
/// `pointer` must be null or point to a live COM object.
unsafe fn object<T: Interface>(pointer: *mut c_void, what: &str) -> Result<T, ClientError> {
    let unknown = IUnknown::from_raw_borrowed(&pointer);
    let unknown = unknown.ok_or_else(|| ClientError::Graphics(format!("Direct3D 12: the program passed no {what}")))?;
    unknown.cast().map_err(failed(&format!("what the program passed is not a {what}")))
}

fn describe(texture: &ID3D12Resource) -> D3D12_RESOURCE_DESC {
    // SAFETY: plain COM call.
    unsafe { texture.GetDesc() }
}

/// What [`copying::check`] wants to know.
fn shape(desc: &D3D12_RESOURCE_DESC) -> Result<Texture, ClientError> {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
        return Err(ClientError::Graphics("Direct3D 12: what the program passed is not a two-dimensional texture".into()));
    }
    Ok(Texture {
        width: u32::try_from(desc.Width).unwrap_or(u32::MAX),
        height: desc.Height,
        slices: u32::from(desc.DepthOrArraySize),
        samples: desc.SampleDesc.Count,
        format: desc.Format.0 as u32,
    })
}

fn location(texture: &ID3D12Resource, subresource: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: copies the pointer without taking a reference, and nothing
        // gives one back.  It is used while `texture` is borrowed.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: subresource },
    }
}

impl Direct3D12 {
    /// For the program's device and command queue.  The device may be null:
    /// OpenVR programs only pass the queue, which knows its device.
    ///
    /// # Safety
    /// Both must be live `ID3D12Device` and `ID3D12CommandQueue` pointers;
    /// only `device` may be null.
    pub unsafe fn new(device: *mut c_void, queue: *mut c_void) -> Result<Self, ClientError> {
        let queue: ID3D12CommandQueue = object(queue, "command queue")?;
        if queue.GetDesc().Type != D3D12_COMMAND_LIST_TYPE_DIRECT {
            return Err(ClientError::Graphics("Direct3D 12: the command queue has to be one for graphics (D3D12_COMMAND_LIST_TYPE_DIRECT)".into()));
        }
        let device: ID3D12Device = if device.is_null() {
            let mut own = None;
            queue.GetDevice(&mut own).map_err(failed("a command queue without a device"))?;
            own.ok_or_else(|| ClientError::Graphics("Direct3D 12: a command queue without a device".into()))?
        } else {
            object(device, "device")?
        };
        let commands = Commands::new(device.clone(), queue.clone()).map_err(failed("cannot make a fence"))?;
        Ok(Self { device, queue, commands: Arc::new(Mutex::new(commands)), fence: Mutex::new(None), resolved: Kept::new() })
    }

    /// A single-sampled texture like `desc`: an earlier one if it fits.
    fn resolve_target(&self, desc: &D3D12_RESOURCE_DESC) -> Result<ID3D12Resource, ClientError> {
        let wanted = D3D12_RESOURCE_DESC {
            Alignment: 0,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(copying::typed(desc.Format.0 as u32) as i32),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..*desc
        };
        let fits = |texture: &ID3D12Resource| {
            let desc = describe(texture);
            (desc.Width, desc.Height, desc.Format) == (wanted.Width, wanted.Height, wanted.Format)
        };
        let make = || {
            let mut texture: Option<ID3D12Resource> = None;
            // SAFETY: plain COM calls whose results are checked.
            unsafe {
                let node = self.queue.GetDesc().NodeMask;
                let heap = D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    CreationNodeMask: node,
                    VisibleNodeMask: node,
                    ..Default::default()
                };
                self.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &wanted, D3D12_RESOURCE_STATE_RESOLVE_DEST, None, &mut texture)
                    .map_err(failed("cannot make a texture"))?;
            }
            texture.ok_or_else(|| ClientError::Graphics("Direct3D 12 made no texture".into()))
        };
        self.resolved.get(fits, make)
    }
}

struct Images {
    textures: Vec<ID3D12Resource>,
    native: Vec<u64>,
    /// Only when the images need barriers to change hands.
    commands: Option<Arc<Mutex<Commands>>>,
}

impl Images {
    /// Take all of an image from a state to another.
    fn change(&self, image: u32, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> Result<(), ClientError> {
        let Some(commands) = &self.commands else { return Ok(()) };
        let texture = self.textures.get(image as usize).ok_or_else(|| ClientError::Graphics(format!("the swapchain has no image {image}")))?;
        lock(commands).run(vec![texture.clone()], |list| {
            // SAFETY: the list is open, and keeps the texture alive.
            unsafe { list.ResourceBarrier(&[transition(texture, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, from, to)]) }
        })
    }
}

impl SwapchainImages for Images {
    fn native(&self) -> &[u64] {
        &self.native
    }

    fn changes_hands(&self) -> bool {
        self.commands.is_some()
    }

    fn hand_out(&self, image: u32) -> Result<(), ClientError> {
        self.change(image, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_DEPTH_WRITE)
    }

    fn take_back(&self, image: u32) -> Result<(), ClientError> {
        self.change(image, D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COMMON)
    }
}

impl GraphicsDevice for Direct3D12 {
    fn adapter_luid(&self) -> Option<u64> {
        // SAFETY: plain COM call.
        let luid = unsafe { self.device.GetAdapterLuid() };
        Some((luid.HighPart as u32 as u64) << 32 | u64::from(luid.LowPart))
    }

    fn import_fence(&self, fence: OwnedHandle) -> Result<(), ClientError> {
        let mut opened: Option<ID3D12Fence> = None;
        // SAFETY: the handle is valid during the call.
        unsafe { self.device.OpenSharedHandle(HANDLE(fence.as_raw_handle()), &mut opened) }
            .map_err(failed("cannot open the fence; is the program on another graphics card than the headset?"))?;
        *lock(&self.fence) = opened;
        Ok(())
    }

    fn signal(&self, value: u64) -> Result<(), ClientError> {
        let fence = lock(&self.fence);
        let fence = fence.as_ref().ok_or_else(|| ClientError::Graphics("the session's fence isn't open".into()))?;
        // SAFETY: plain COM call.  Should this object go before the GPU gets
        // there, the fence is signalled all the same, and the debug layer
        // has nothing against it.  Textures are another matter.
        unsafe { self.queue.Signal(fence, value) }.map_err(failed("cannot signal the fence"))
    }

    fn import_images(&self, images: Vec<OwnedHandle>, _request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError> {
        let mut textures = Vec::with_capacity(images.len());
        for image in &images {
            let mut texture: Option<ID3D12Resource> = None;
            // SAFETY: the handle is valid during the call; the resource keeps
            // the memory alive afterwards.
            unsafe { self.device.OpenSharedHandle(HANDLE(image.as_raw_handle()), &mut texture) }
                .map_err(failed("cannot open a shared texture; is the program on another graphics card than the headset?"))?;
            textures.push(texture.ok_or_else(|| ClientError::Graphics("Direct3D 12 opened no texture".into()))?);
        }
        // Textures that several devices may use at once have no state between
        // command lists: each list finds them in whatever state it uses them
        // in first.  Windows shares colour textures that way and depth
        // textures not.
        let stateless = textures.iter().all(|t| describe(t).Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS));
        let native = textures.iter().map(|t| t.as_raw() as u64).collect();
        Ok(Box::new(Images { textures, native, commands: (!stateless).then(|| Arc::clone(&self.commands)) }))
    }

    unsafe fn describe(&self, source: &Source) -> Result<SourceInfo, ClientError> {
        let texture = shape(&describe(&object(source.texture, "texture")?))?;
        Ok(SourceInfo { width: texture.width, height: texture.height, samples: texture.samples, format: texture.format })
    }

    unsafe fn copy(&self, source: &Source, region: PixelRect, target: u64, slice: u32) -> Result<(), ClientError> {
        let from: ID3D12Resource = object(source.texture, "texture")?;
        let to: ID3D12Resource = object(target as *mut c_void, "swapchain image")?;
        let (from_desc, to_desc) = (describe(&from), describe(&to));
        let area = copying::check(&shape(&from_desc)?, source.slice, region, &shape(&to_desc)?, slice)?;
        let copy = Copy {
            from_index: source.slice * u32::from(from_desc.MipLevels),
            to_index: slice * u32::from(to_desc.MipLevels),
            // Depth can only be copied without saying which part.
            area: (!copying::is_depth(to_desc.Format.0 as u32)).then_some(area),
            from,
            to,
        };
        let mut uses = vec![copy.from.clone(), copy.to.clone()];
        if from_desc.SampleDesc.Count > 1 {
            let resolved = self.resolve_target(&from_desc)?;
            uses.push(resolved.clone());
            let format = describe(&resolved).Format;
            lock(&self.commands).run(uses, |list| copy.resolved(list, &resolved, format))
        } else {
            lock(&self.commands).run(uses, |list| copy.direct(list))
        }
    }
}

/// A copy from a texture of the program into an image.
struct Copy {
    from: ID3D12Resource,
    from_index: u32,
    to: ID3D12Resource,
    to_index: u32,
    /// `None` for everything.
    area: Option<Area>,
}

impl Copy {
    /// Record the copy of `area` out of `from`.
    fn region(&self, list: &ID3D12GraphicsCommandList, from: &ID3D12Resource, from_index: u32) {
        let part = self.area.map(|a| D3D12_BOX { left: a.left, top: a.top, front: 0, right: a.right, bottom: a.bottom, back: 1 });
        let part = part.as_ref().map(|part| part as *const _);
        // SAFETY: the list is open and its owner keeps both textures alive;
        // `copying::check` made sure that the area lies inside of them.
        unsafe { list.CopyTextureRegion(&location(&self.to, self.to_index), 0, 0, 0, &location(from, from_index), part) }
    }

    /// Record a copy of a texture with one sample per pixel.
    fn direct(&self, list: &ID3D12GraphicsCommandList) {
        let barriers = |source: [D3D12_RESOURCE_STATES; 2], target: [D3D12_RESOURCE_STATES; 2]| {
            // SAFETY: as in `region`.
            unsafe {
                list.ResourceBarrier(&[
                    transition(&self.from, self.from_index, source[0], source[1]),
                    transition(&self.to, self.to_index, target[0], target[1]),
                ]);
            }
        };
        barriers(
            [D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_SOURCE],
            [D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST],
        );
        self.region(list, &self.from, self.from_index);
        barriers(
            [D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE],
            [D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON],
        );
    }

    /// Record a copy of a multisampled texture by way of `resolved`, which is
    /// in the state `RESOLVE_DEST` before and after.
    fn resolved(&self, list: &ID3D12GraphicsCommandList, resolved: &ID3D12Resource, format: DXGI_FORMAT) {
        // SAFETY: as in `region`.
        unsafe {
            list.ResourceBarrier(&[transition(
                &self.from,
                self.from_index,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_RESOLVE_SOURCE,
            )]);
            list.ResolveSubresource(resolved, 0, &self.from, self.from_index, format);
            list.ResourceBarrier(&[
                transition(&self.from, self.from_index, D3D12_RESOURCE_STATE_RESOLVE_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
                transition(resolved, 0, D3D12_RESOURCE_STATE_RESOLVE_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE),
                transition(&self.to, self.to_index, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST),
            ]);
            self.region(list, resolved, 0);
            list.ResourceBarrier(&[
                transition(resolved, 0, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RESOLVE_DEST),
                transition(&self.to, self.to_index, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON),
            ]);
        }
    }
}
