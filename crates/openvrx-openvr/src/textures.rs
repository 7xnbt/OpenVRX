//! Textures that a program hands over, on their way to the compositor.
//!
//! A program's own textures can't be opened by another process, so what is in
//! them is copied into textures of the session: a [`Canvas`] has those.  What
//! has to be known about a texture first (which device it is on, what its
//! numbers mean, which slice counts) is found out by [`Textures::look_at`].
//!
//! Everything here happens on the thread the program calls from, with its
//! own device: OpenVR asks programs to call where they could draw.

use std::ffi::c_void;
use std::os::windows::io::OwnedHandle;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ash::vk::{self, Handle as _};
use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::d3d12::Direct3D12;
use openvrx_client::graphics::opengl::{self, OpenGl};
use openvrx_client::graphics::vulkan::{Vulkan, VulkanHandles, VulkanImage};
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain, Source, SourceInfo};
use openvrx_client::{ClientError, Session, Swapchain};
use openvrx_core::display::PixelRect;
use openvrx_ipc::formats::{self, Format};
use openvrx_ipc::session::{AppErrorCode, SwapchainRequest, FRAME_IMAGES};
use openvrx_ipc::shared::{ImageRef, LAYER_FLIPPED, LAYER_GAMMA};
use windows::core::{IUnknown, Interface};
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::program::{lock, Program};
use crate::types::{color_space, texture_kind, Direct3D12Texture, Texture, TextureBounds, VulkanTexture, VulkanTextureArray};

/// `EVRSubmitFlags`: what `Submit` can be told about a texture.
pub mod flags {
    /// The program has undone the lens distortion itself.
    pub const DISTORTED: i32 = 1;
    /// The OpenGL name is that of a renderbuffer.
    pub const GL_RENDER_BUFFER: i32 = 2;
    /// A pose follows the texture.
    pub const WITH_POSE: i32 = 8;
    /// The Vulkan texture is a [`super::VulkanTextureArray`].
    pub const VULKAN_ARRAY: i32 = 0x40;
    /// The OpenGL name is that of an array.
    pub const GL_ARRAY: i32 = 0x80;
}

/// How long a copy waits for the compositor to let go of an image.
pub(crate) const PATIENCE: Duration = Duration::from_millis(100);
/// Devices of the program that are remembered.  Nearly all have one.
const MOST_DEVICES: usize = 4;
/// Copies in a row that need less than half of an image, after which it is
/// replaced by a smaller one.
const TOO_LARGE_FOR: u32 = 300;

/// Why a texture can't be shown.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// There is none, or it isn't what it is said to be.
    #[error("there is no usable texture: {0}")]
    Missing(String),
    /// It is on another graphics card than the compositor's.
    #[error("the texture is on another graphics card than the one the headset is connected to")]
    WrongDevice,
    /// The compositor has no textures of its format.
    #[error("textures of format {0} (DXGI) can't be shown")]
    Format(u32),
    /// It can't be passed on.
    #[error("the texture can't be passed on: {0}")]
    NotShared(String),
    /// It is fine, but it says something that OpenVRX doesn't do.
    #[error("OpenVRX can't show this: {0}")]
    Unsupported(&'static str),
    /// Every image was in use for too long.  The next time may be better.
    #[error("the compositor didn't let go of an image in time")]
    Busy,
}

impl Problem {
    fn sharing(format: u32) -> impl Fn(ClientError) -> Self {
        move |error| match error {
            ClientError::Timeout => Self::Busy,
            ClientError::Refused { code: AppErrorCode::UnsupportedFormat, .. } => Self::Format(format),
            other => Self::NotShared(other.to_string()),
        }
    }
}

/// A device is the same one as before when this is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// `ID3D11Device`.
    Direct3D11(*mut c_void),
    /// `ID3D12CommandQueue`.
    Direct3D12(*mut c_void),
    /// `VkDevice` and `VkQueue`.
    Vulkan(*mut c_void, *mut c_void),
    /// The current context, whichever that is.
    OpenGl,
}

enum Graphics {
    Direct3D11(Direct3D11),
    Direct3D12(Direct3D12),
    Vulkan(Vulkan),
    OpenGl(OpenGl),
}

/// A graphics device of the program.
pub struct Device {
    owner: Owner,
    graphics: Graphics,
}

// SAFETY: the addresses in `owner` are only compared.
unsafe impl Send for Device {}
// SAFETY: as above.
unsafe impl Sync for Device {}

impl Device {
    /// What can be done with it.
    pub fn graphics(&self) -> &dyn GraphicsDevice {
        match &self.graphics {
            Graphics::Direct3D11(device) => device,
            Graphics::Direct3D12(device) => device,
            Graphics::Vulkan(device) => device,
            Graphics::OpenGl(device) => device,
        }
    }

    /// It is one of Direct3D 11.
    pub fn is_direct3d11(&self) -> bool {
        matches!(self.graphics, Graphics::Direct3D11(_))
    }

    fn is(&self, owner: Owner) -> bool {
        self.owner == owner
            && match &self.graphics {
                Graphics::OpenGl(device) => device.is_current(),
                _ => true,
            }
    }

    /// The program may have destroyed it without telling, and using its
    /// objects would crash.  The others count their references.
    fn may_be_gone(&self) -> bool {
        matches!(self.graphics, Graphics::Vulkan(_))
    }
}

/// What [`Source::texture`] is for each graphics interface.
enum Native {
    Direct3D11(ID3D11Texture2D),
    Vulkan(VulkanImage),
    Other(*mut c_void),
}

/// A texture of the program, after a first look.
pub struct Given {
    device: Arc<Device>,
    native: Native,
    slice: u32,
    info: SourceInfo,
    format: &'static Format,
    /// `LAYER_FLIPPED` and `LAYER_GAMMA`, as they apply.
    pub layer_flags: u32,
}

impl Given {
    /// The device it is on.
    pub fn device(&self) -> &Arc<Device> {
        &self.device
    }

    /// Width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        [self.info.width, self.info.height]
    }

    fn source(&self) -> Source {
        let texture = match &self.native {
            Native::Direct3D11(texture) => texture.as_raw(),
            Native::Vulkan(image) => (image as *const VulkanImage).cast_mut().cast(),
            Native::Other(texture) => *texture,
        };
        Source { texture, slice: self.slice }
    }
}

/// Which slice of a texture counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slice {
    /// This one.
    Number(u32),
    /// The one of this eye, if the texture has several: programs that draw
    /// both eyes at once hand over the same texture twice.
    OfEye(u32),
}

impl Slice {
    fn among(self, slices: u32) -> u32 {
        match self {
            Self::Number(slice) => slice,
            Self::OfEye(eye) => eye.min(slices.saturating_sub(1)),
        }
    }
}

/// The program's graphics devices.
#[derive(Default)]
pub struct Textures(Mutex<Devices>);

#[derive(Default)]
struct Devices {
    /// The fence of a session, with the session's number.
    fence: Option<(u32, OwnedHandle)>,
    /// The one used last is the last.
    devices: Vec<Arc<Device>>,
}

impl Drop for Devices {
    fn drop(&mut self) {
        // A program leaves VR before it destroys its device, but it may have
        // destroyed earlier ones.
        self.devices.pop();
        self.devices.drain(..).for_each(forget_if_gone);
    }
}

fn forget_if_gone(device: Arc<Device>) {
    if device.may_be_gone() {
        std::mem::forget(device);
    }
}

impl Textures {
    /// Look at a texture that is to be shown by `session`.
    ///
    /// # Safety
    /// `texture` must be what it says, with everything `flags` promises.
    pub unsafe fn look_at(&self, program: &Program, session: &Session, texture: &Texture, flags: i32, slice: Slice) -> Result<Given, Problem> {
        // SAFETY: passed on to the caller.
        let (native, owner, slices) = unsafe { recognize(texture, flags, slice) }?;
        let slice = slices.map_or(slice, Slice::Number);
        // SAFETY: the texture is live, and so is what made it.
        let device = unsafe { self.device(program, session, texture, flags, owner, &native) }?;
        let slices = match (&native, texture.kind) {
            (Native::Direct3D11(texture), _) => description(texture).ArraySize,
            // SAFETY: it is live; `recognize` made sure that there is one.
            (Native::Other(texture), texture_kind::DIRECT3D12) => unsafe { ID3D12Resource::from_raw_borrowed(texture) }
                // SAFETY: plain call.
                .map_or(1, |resource| u32::from(unsafe { resource.GetDesc() }.DepthOrArraySize)),
            (Native::Vulkan(image), _) => image.array_size.max(1),
            _ if flags & flags::GL_ARRAY != 0 => u32::MAX,
            _ => 1,
        };
        let slice = slice.among(slices);
        if slice >= slices {
            return Err(Problem::Missing(format!("it has {slices} slices, and none with number {slice}")));
        }
        let mut given = Given { device, native, slice, info: NOTHING, format: &formats::FORMATS[0], layer_flags: 0 };
        // SAFETY: as above.
        given.info = unsafe { given.device.graphics().describe(&given.source()) }.map_err(|error| Problem::Missing(error.to_string()))?;
        let eight_bits = matches!(given.info.format, 27..=32 | 87..=93);
        let gamma = match texture.color_space {
            color_space::GAMMA => true,
            color_space::LINEAR => false,
            _ => eight_bits,
        };
        let format = formats::for_copies_of(given.info.format, gamma).filter(|format| !format.depth);
        given.format = format.ok_or(Problem::Format(given.info.format))?;
        if gamma && !matches!(given.format.format, formats::RGBA8_SRGB | formats::BGRA8_SRGB) {
            given.layer_flags |= LAYER_GAMMA;
        }
        if given.device.graphics().is_bottom_up() {
            given.layer_flags |= LAYER_FLIPPED;
        }
        Ok(given)
    }

    /// The device a texture is on, ready to be used with `session`.
    ///
    /// # Safety
    /// The texture and what made it must be live.
    unsafe fn device(
        &self,
        program: &Program,
        session: &Session,
        texture: &Texture,
        flags: i32,
        owner: Owner,
        native: &Native,
    ) -> Result<Arc<Device>, Problem> {
        let mut devices = lock(&self.0);
        if devices.fence.as_ref().is_none_or(|(id, _)| *id != session.id()) {
            // Every session has a fence of its own, and only the first who
            // asks gets it.
            let fence = session.take_fence().map_err(|error| Problem::NotShared(error.to_string()))?;
            devices.fence = Some((session.id(), fence));
            devices.devices.drain(..).for_each(forget_if_gone);
        }
        if let Some(index) = devices.devices.iter().position(|device| device.is(owner)) {
            let device = devices.devices.remove(index);
            devices.devices.push(Arc::clone(&device));
            return Ok(device);
        }
        // SAFETY: passed on to the caller.
        let graphics = unsafe { open(texture, flags, native) }.map_err(|error| Problem::Missing(error.to_string()))?;
        let device = Device { owner, graphics };
        let (theirs, ours) = (device.graphics().adapter_luid(), program.display().and_then(|display| display.adapter_luid));
        if let (Some(theirs), Some(ours)) = (theirs, ours) {
            if theirs != ours {
                tracing::error!("the program draws on graphics card {theirs:#x}, but the headset is connected to {ours:#x}");
                return Err(Problem::WrongDevice);
            }
        }
        let fence = devices.fence.as_ref().map(|(_, fence)| fence.try_clone());
        let fence = fence.transpose().ok().flatten().ok_or_else(|| Problem::NotShared("the session's fence is lost".into()))?;
        device.graphics().import_fence(fence).map_err(|error| Problem::NotShared(error.to_string()))?;
        tracing::info!(?owner, "the program draws with a device that wasn't used before");
        if devices.devices.len() >= MOST_DEVICES {
            forget_if_gone(devices.devices.remove(0));
        }
        let device = Arc::new(device);
        devices.devices.push(Arc::clone(&device));
        Ok(device)
    }
}

const NOTHING: SourceInfo = SourceInfo { width: 0, height: 0, samples: 1, format: 0 };

fn description(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain call that fills the structure.
    unsafe { texture.GetDesc(&mut description) };
    description
}

fn missing<T>(what: &str) -> Result<T, Problem> {
    Err(Problem::Missing(what.into()))
}

/// What a texture is, whose it is, and which slice counts if it says so
/// itself.
///
/// # Safety
/// `texture` must be what it says.
unsafe fn recognize(texture: &Texture, flags: i32, slice: Slice) -> Result<(Native, Owner, Option<u32>), Problem> {
    if texture.handle.is_null() {
        return missing("the program passed none");
    }
    // SAFETY: for all of this function: the caller says what it is.
    unsafe {
        match texture.kind {
            texture_kind::DIRECT3D => {
                let object = IUnknown::from_raw_borrowed(&texture.handle).expect("it isn't null");
                let Ok(texture) = object.cast::<ID3D11Texture2D>() else { return missing("it isn't one of Direct3D 11") };
                let Ok(device) = texture.GetDevice() else { return missing("it has no device") };
                Ok((Native::Direct3D11(texture), Owner::Direct3D11(device.as_raw()), None))
            }
            texture_kind::DIRECT3D12 => {
                let data = texture.handle.cast::<Direct3D12Texture>().read_unaligned();
                if data.resource.is_null() || data.queue.is_null() {
                    return missing("the program passed no resource or no queue");
                }
                Ok((Native::Other(data.resource), Owner::Direct3D12(data.queue), None))
            }
            texture_kind::VULKAN => {
                let (data, index, size) = if flags & flags::VULKAN_ARRAY != 0 {
                    let array = texture.handle.cast::<VulkanTextureArray>().read_unaligned();
                    (array.texture, array.index, array.size)
                } else {
                    (texture.handle.cast::<VulkanTexture>().read_unaligned(), 0, 1)
                };
                let image = VulkanImage {
                    image: vk::Image::from_raw(data.image),
                    format: vk::Format::from_raw(data.format as i32),
                    width: data.width,
                    height: data.height,
                    array_size: size,
                    samples: data.samples,
                    layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                };
                let index = if let Slice::Number(number) = slice { number } else { index };
                Ok((Native::Vulkan(image), Owner::Vulkan(data.device, data.queue), Some(index)))
            }
            texture_kind::OPENGL => {
                let name = texture.handle as usize as u32;
                let native = if flags & flags::GL_RENDER_BUFFER != 0 { opengl::render_buffer(name) } else { opengl::texture(name) };
                Ok((Native::Other(native), Owner::OpenGl, None))
            }
            other => Err(Problem::Missing(format!("OpenVRX doesn't know textures of kind {other}"))),
        }
    }
}

/// Make use of the device a texture is on.
///
/// # Safety
/// The texture and what made it must be live.
unsafe fn open(texture: &Texture, flags: i32, native: &Native) -> Result<Graphics, ClientError> {
    // SAFETY: passed on to the caller.
    unsafe {
        Ok(match (native, texture.kind) {
            (Native::Direct3D11(texture), _) => Graphics::Direct3D11(Direct3D11::of_texture(texture.as_raw())?),
            (_, texture_kind::DIRECT3D12) => {
                let data = texture.handle.cast::<Direct3D12Texture>().read_unaligned();
                Graphics::Direct3D12(Direct3D12::new(std::ptr::null_mut(), data.queue)?)
            }
            (Native::Vulkan(_), _) => {
                // The array has the same beginning.
                debug_assert!(flags & flags::VULKAN_ARRAY == 0 || std::mem::offset_of!(VulkanTextureArray, texture) == 0);
                let data = texture.handle.cast::<VulkanTexture>().read_unaligned();
                Graphics::Vulkan(Vulkan::new(VulkanHandles {
                    instance: vk::Instance::from_raw(data.instance as u64),
                    physical_device: vk::PhysicalDevice::from_raw(data.physical_device as u64),
                    device: vk::Device::from_raw(data.device as u64),
                    queue: vk::Queue::from_raw(data.queue as u64),
                    queue_family: data.queue_family,
                })?)
            }
            _ => Graphics::OpenGl(OpenGl::current()?),
        })
    }
}

/// The pixels that count, and where the edges of `bounds` are in them: left,
/// top, right, bottom.  Bounds may be the wrong way round, which mirrors the
/// picture, and may lie between pixels or outside of the texture.
fn part(bounds: &TextureBounds, [width, height]: [u32; 2]) -> (PixelRect, [f32; 4]) {
    // A hundredth of a pixel more or less is an inaccuracy of the program.
    const NEARLY: f64 = 0.01;
    let axis = |from: f32, to: f32, size: u32| {
        let (from, to, size) = (f64::from(from) * f64::from(size), f64::from(to) * f64::from(size), f64::from(size));
        let low = (from.min(to) + NEARLY).floor().clamp(0.0, size - 1.0);
        let high = (from.max(to) - NEARLY).ceil().clamp(low + 1.0, size);
        (low as i32, (high - low) as u32, (from - low) as f32, (to - low) as f32)
    };
    let (x, columns, left, right) = axis(bounds.u_min, bounds.u_max, width.max(1));
    let (y, rows, top, bottom) = axis(bounds.v_min, bounds.v_max, height.max(1));
    (PixelRect { x, y, width: columns, height: rows }, [left, top, right, bottom])
}

/// A copy, ready to be shown once the GPU has made it.
#[derive(Clone)]
pub struct Painted {
    /// The session's textures it is in.
    pub swapchain: Arc<Swapchain>,
    /// Where it is.
    pub image: ImageRef,
    /// The part of the image that counts, with the edges where the program
    /// wants them: left, top, right, bottom.
    pub bounds: [f32; 4],
    /// `LAYER_FLIPPED` and `LAYER_GAMMA`, as they apply.
    pub layer_flags: u32,
    /// The device that makes the copy.
    pub device: Arc<Device>,
}

/// Textures of the session for copies of one of the program's.
pub struct Canvas {
    images: u32,
    open: Option<Open>,
}

struct Open {
    device: Arc<Device>,
    chain: OpenSwapchain,
    /// Copies in a row that needed much less.
    too_large: u32,
}

impl Default for Canvas {
    fn default() -> Self {
        Self { images: 3, open: None }
    }
}

impl Canvas {
    /// For what a program draws at every refresh.
    pub fn for_frames() -> Self {
        Self { images: FRAME_IMAGES, open: None }
    }

    /// For a picture that is shown once and never changes.
    pub fn still() -> Self {
        Self { images: 1, open: None }
    }

    /// Copy the part of a texture that counts.  The copy is made on the GPU,
    /// along with everything else the program has asked of it.
    pub fn paint(&mut self, session: &Arc<Session>, given: &Given, bounds: &TextureBounds) -> Result<Painted, Problem> {
        self.paint_within(PATIENCE, session, given, bounds)
    }

    /// The same, but wait no longer than this for an image to copy to.
    pub fn paint_within(&mut self, patience: Duration, session: &Arc<Session>, given: &Given, bounds: &TextureBounds) -> Result<Painted, Problem> {
        let (region, edges) = part(bounds, given.size());
        self.make_room(session, given, &region)?;
        let Some(open) = &self.open else { return Err(Problem::NotShared("there are no images".into())) };
        let request = open.chain.swapchain.request();
        let image = open.chain.swapchain.next_image(patience).map_err(Problem::sharing(given.info.format))?;
        let target = open.chain.images.native().get(image as usize).copied().unwrap_or_default();
        // SAFETY: `look_at` was promised that the texture is live, and the
        // target is an image of the swapchain.
        unsafe { given.device.graphics().copy(&given.source(), region, target, 0) }.map_err(Problem::sharing(given.info.format))?;
        let (width, height) = (request.width as f32, request.height as f32);
        Ok(Painted {
            image: open.chain.swapchain.image_ref(image, 0),
            swapchain: Arc::clone(&open.chain.swapchain),
            bounds: [edges[0] / width, edges[1] / height, edges[2] / width, edges[3] / height],
            layer_flags: given.layer_flags,
            device: Arc::clone(&given.device),
        })
    }

    /// The image that was painted last, as [`Device::graphics`] knows it.
    pub fn native_image(&self) -> Option<u64> {
        let open = self.open.as_ref()?;
        open.chain.images.native().get(open.chain.swapchain.latest()? as usize).copied()
    }

    /// See to it that there are images the region fits into.
    ///
    /// Programs change the size of their pictures while they run, some a
    /// little with every frame, so one that is too large is good enough for a
    /// while.
    fn make_room(&mut self, session: &Arc<Session>, given: &Given, region: &PixelRect) -> Result<(), Problem> {
        let mut size = [region.width, region.height];
        if let Some(open) = &mut self.open {
            let has = open.chain.swapchain.request();
            let same_kind = Arc::ptr_eq(&open.device, &given.device) && has.format == given.format.format;
            let fits = same_kind && size[0] <= has.width && size[1] <= has.height;
            let pixels = |width: u32, height: u32| u64::from(width) * u64::from(height);
            let wasteful = pixels(size[0], size[1]) * 2 < pixels(has.width, has.height);
            open.too_large = if wasteful { open.too_large + 1 } else { 0 };
            if fits && open.too_large < TOO_LARGE_FOR {
                return Ok(());
            }
            if same_kind && !fits {
                // It grows; it may go on doing so.
                let whole = given.size();
                size = [0, 1].map(|side| (size[side] + size[side] / 4).min(whole[side]).max(size[side]));
            }
        }
        // The old ones first, so that both are never there at the same time.
        self.close(Some(&given.device));
        let request = SwapchainRequest { images: self.images, ..SwapchainRequest::new(size[0], size[1], 1, given.format.format) };
        let chain = session.open_swapchain(given.device.graphics(), request).map_err(Problem::sharing(given.info.format))?;
        tracing::debug!(swapchain = chain.swapchain.id(), ?size, format = given.format.format, "new images for the program's pictures");
        self.open = Some(Open { device: Arc::clone(&given.device), chain, too_large: 0 });
        Ok(())
    }

    /// Let go of the images.  What is shown stays until it is replaced.
    /// `next` is the device the program uses now.
    fn close(&mut self, next: Option<&Arc<Device>>) {
        let Some(Open { device, chain, .. }) = self.open.take() else { return };
        if device.may_be_gone() && next.is_some_and(|next| !Arc::ptr_eq(next, &device)) {
            std::mem::forget(chain.images);
            std::mem::forget(device);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.close(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(u_min: f32, v_min: f32, u_max: f32, v_max: f32) -> TextureBounds {
        TextureBounds { u_min, v_min, u_max, v_max }
    }

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect { x, y, width, height }
    }

    #[test]
    fn the_whole_texture_is_the_whole_texture() {
        assert_eq!(part(&TextureBounds::default(), [1512, 1680]), (rect(0, 0, 1512, 1680), [0.0, 0.0, 1512.0, 1680.0]));
    }

    #[test]
    fn half_a_texture_is_copied_and_no_more() {
        // Both eyes next to each other.
        let right = part(&bounds(0.5, 0.0, 1.0, 1.0), [2000, 1000]);
        assert_eq!(right, (rect(1000, 0, 1000, 1000), [0.0, 0.0, 1000.0, 1000.0]));
        // Inaccurate numbers don't add a line of the other eye.
        let (region, _) = part(&bounds(0.500_000_1, 0.0, 1.0, 0.999_999_9), [2000, 1000]);
        assert_eq!(region, rect(1000, 0, 1000, 1000));
    }

    #[test]
    fn edges_between_pixels_stay_where_they_are() {
        let (region, edges) = part(&bounds(0.125, 0.25, 0.875, 1.0), [100, 100]);
        assert_eq!(region, rect(12, 25, 76, 75));
        assert_eq!(edges, [0.5, 0.0, 75.5, 75.0]);
    }

    #[test]
    fn mirrored_pictures_stay_mirrored() {
        let (region, edges) = part(&bounds(0.0, 1.0, 1.0, 0.0), [64, 32]);
        assert_eq!((region, edges), (rect(0, 0, 64, 32), [0.0, 32.0, 64.0, 0.0]));
    }

    #[test]
    fn what_lies_outside_is_never_copied() {
        for wild in [bounds(-100.0, -100.0, 100.0, 100.0), bounds(2.0, 2.0, 3.0, 3.0), bounds(-3.0, 0.0, -2.0, 0.1)] {
            let (region, _) = part(&wild, [64, 32]);
            assert!(region.x >= 0 && region.y >= 0 && region.width > 0 && region.height > 0, "{region:?}");
            assert!(region.x as u32 + region.width <= 64 && region.y as u32 + region.height <= 32, "{region:?}");
        }
        // A picture that is larger than the texture keeps its size.
        let (_, edges) = part(&bounds(-0.5, 0.0, 1.5, 1.0), [64, 32]);
        assert_eq!(edges, [-32.0, 0.0, 96.0, 32.0]);
    }

    #[test]
    fn each_eye_has_its_slice_where_there_are_two() {
        assert_eq!([0, 1].map(|eye| Slice::OfEye(eye).among(2)), [0, 1]);
        assert_eq!([0, 1].map(|eye| Slice::OfEye(eye).among(1)), [0, 0]);
        assert_eq!(Slice::Number(3).among(2), 3, "a wrong number is refused later");
    }
}
