//! Swapchains: the images a program draws into.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_client::graphics::OpenSwapchain;
use openvrx_client::ClientError;
use openvrx_ipc::formats;
use openvrx_ipc::session::{SwapchainRequest, FRAME_IMAGES, USAGE_UNORDERED};

use crate::border::{enumerate, guard, input, optional_input, Out};
use crate::error::{advise, Failure, Outcome};
use crate::extensions::Extension;
use crate::graphics::Graphics;
use crate::handles::SWAPCHAINS;
use crate::session::Session;
use crate::sys::*;
use crate::system::MAX_IMAGE_SIZE;

/// How often an endless wait looks whether the session is still there.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// Most slices the compositor allocates in a texture.
const MAX_SLICES: u32 = 8;

/// A swapchain.
pub struct Swapchain {
    /// The session it belongs to.
    pub session: Arc<Session>,
    /// The images.
    pub open: OpenSwapchain,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Array slices.
    pub slices: u32,
    /// Its images hold depth instead of colour.
    pub depth: bool,
    /// An image was waited for and not released yet.
    waited: AtomicBool,
}

impl Swapchain {
    /// The device it was made on.  There is one, else there would be no
    /// swapchain.
    fn graphics(&self) -> Outcome<&Graphics> {
        self.session.graphics.as_ref().ok_or_else(|| Failure::new(XrResult::ERROR_RUNTIME_FAILURE, "a swapchain without a graphics device"))
    }
}

fn order(text: &'static str) -> Failure {
    Failure::new(XrResult::ERROR_CALL_ORDER_INVALID, text)
}

/// `xrEnumerateSwapchainFormats`
pub unsafe extern "system" fn enumerate_formats(session: XrSession, capacity: u32, count: *mut u32, formats: *mut i64) -> XrResult {
    guard("xrEnumerateSwapchainFormats", || {
        let session = session.get()?;
        let known = session.graphics.as_ref().map(|graphics| graphics.formats(&session.instance)).unwrap_or_default();
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate(&known, capacity, count, formats) }
    })
}

/// What to ask the compositor for.
fn request(info: &XrSwapchainCreateInfo, graphics: &Graphics, input_attachments: bool) -> Outcome<SwapchainRequest> {
    let unsupported = |text: String| Failure::new(XrResult::ERROR_FEATURE_UNSUPPORTED, text);
    const CREATE_FLAGS: u64 = XR_SWAPCHAIN_CREATE_PROTECTED_CONTENT_BIT | XR_SWAPCHAIN_CREATE_STATIC_IMAGE_BIT;
    if info.create_flags & !CREATE_FLAGS != 0 {
        return Err(Failure::invalid(format!("createFlags is {:#x}; only {CREATE_FLAGS:#x} are defined", info.create_flags)));
    }
    if info.create_flags & XR_SWAPCHAIN_CREATE_PROTECTED_CONTENT_BIT != 0 {
        return Err(unsupported("images can't be protected against being read".into()));
    }
    let numbers = [
        ("sampleCount", info.sample_count),
        ("width", info.width),
        ("height", info.height),
        ("arraySize", info.array_size),
        ("mipCount", info.mip_count),
    ];
    if let Some((name, _)) = numbers.iter().find(|(_, value)| *value == 0) {
        return Err(Failure::invalid(format!("{name} is 0")));
    }
    if info.width > MAX_IMAGE_SIZE || info.height > MAX_IMAGE_SIZE {
        let text = format!("images of {}x{} pixels are too large; {MAX_IMAGE_SIZE} is the limit", info.width, info.height);
        return Err(Failure::invalid(text));
    }
    let most_mips = 32 - info.width.max(info.height).leading_zeros();
    if info.mip_count > most_mips {
        return Err(Failure::invalid(format!("{} mip levels; images of this size have {most_mips}", info.mip_count)));
    }
    match info.face_count {
        1 => {}
        6 => return Err(unsupported("cube maps can't be shared between programs".into())),
        other => return Err(Failure::invalid(format!("faceCount is {other}"))),
    }
    if info.sample_count > 1 {
        return Err(unsupported(format!("images with {} samples per pixel can't be shared between programs", info.sample_count)));
    }
    if info.array_size > MAX_SLICES {
        return Err(unsupported(format!("images with {} slices; {MAX_SLICES} is the limit", info.array_size)));
    }
    let format = graphics.device.format_of(info.format).and_then(formats::find).ok_or_else(|| {
        let text = format!("the format {} is not among those xrEnumerateSwapchainFormats lists", info.format);
        Failure::new(XrResult::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED, text)
    })?;
    let usage = info.usage_flags;
    const KNOWN: u64 = 0x7f;
    let known = if input_attachments { KNOWN | XR_SWAPCHAIN_USAGE_INPUT_ATTACHMENT_BIT_KHR } else { KNOWN };
    if usage & !known != 0 {
        advise("xrCreateSwapchain", "usage", &format!("usageFlags {:#x} mean nothing without an extension", usage & !known));
    }
    let (wrong, kind) = if format.depth {
        (XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT | XR_SWAPCHAIN_USAGE_UNORDERED_ACCESS_BIT, "a depth")
    } else {
        (XR_SWAPCHAIN_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT, "a colour")
    };
    if usage & wrong != 0 {
        return Err(unsupported(format!("images of {kind} format can't be used like this (usageFlags {:#x})", usage & wrong)));
    }
    Ok(SwapchainRequest {
        width: info.width,
        height: info.height,
        array_size: info.array_size,
        mip_count: info.mip_count,
        format: format.format,
        usage: if usage & XR_SWAPCHAIN_USAGE_UNORDERED_ACCESS_BIT != 0 { USAGE_UNORDERED } else { 0 },
        images: if info.create_flags & XR_SWAPCHAIN_CREATE_STATIC_IMAGE_BIT != 0 { 1 } else { FRAME_IMAGES },
    })
}

/// `xrCreateSwapchain`
pub unsafe extern "system" fn create(session: XrSession, info: *const XrSwapchainCreateInfo, swapchain: *mut XrSwapchain) -> XrResult {
    guard("xrCreateSwapchain", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(swapchain, "swapchain")?) };
        let code = session.code()?;
        let Some(graphics) = &session.graphics else {
            let text = "a session without graphics has no swapchains";
            return Err(Failure::new(XrResult::ERROR_FEATURE_UNSUPPORTED, text));
        };
        let enabled = session.instance.enabled;
        let input_attachments = enabled.has(Extension::InputAttachment) || enabled.has(Extension::InputAttachmentMnd);
        let request = request(info, graphics, input_attachments)?;
        let open = session
            .client
            .open_swapchain(graphics.device.as_ref(), request)
            .map_err(|error| Failure::runtime("cannot create the swapchain", &error))?;
        tracing::info!(
            swapchain = open.swapchain.id(),
            width = request.width,
            height = request.height,
            slices = request.array_size,
            mips = request.mip_count,
            format = info.format,
            usage = format!("{:#x}", info.usage_flags),
            "a swapchain"
        );
        let depth = formats::find(request.format).is_some_and(|format| format.depth);
        let (handle, _) = SWAPCHAINS.insert_with(|_| Swapchain {
            session,
            open,
            width: request.width,
            height: request.height,
            slices: request.array_size,
            depth,
            waited: AtomicBool::new(false),
        })?;
        out.set(XrSwapchain(handle));
        Ok(code)
    })
}

/// `xrDestroySwapchain`
pub unsafe extern "system" fn destroy(swapchain: XrSwapchain) -> XrResult {
    guard("xrDestroySwapchain", || {
        drop(SWAPCHAINS.remove(swapchain.0)?);
        Ok(XrResult::SUCCESS)
    })
}

/// `xrEnumerateSwapchainImages`
pub unsafe extern "system" fn enumerate_images(
    swapchain: XrSwapchain,
    capacity: u32,
    count: *mut u32,
    images: *mut XrSwapchainImageBaseHeader,
) -> XrResult {
    guard("xrEnumerateSwapchainImages", || {
        let swapchain = swapchain.get()?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { swapchain.graphics()?.enumerate_images(swapchain.open.images.native(), capacity, count, images) }
    })
}

/// `xrAcquireSwapchainImage`
pub unsafe extern "system" fn acquire(swapchain: XrSwapchain, info: *const XrSwapchainImageAcquireInfo, index: *mut u32) -> XrResult {
    guard("xrAcquireSwapchainImage", || {
        let swapchain = swapchain.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let out = unsafe {
            optional_input(info, "acquireInfo")?;
            Out::new(index, "index")?
        };
        let code = swapchain.session.code()?;
        match swapchain.open.acquire() {
            Ok(Some(image)) => out.set(image),
            Ok(None) if swapchain.open.swapchain.image_count() == 1 => {
                return Err(order("the image of a static swapchain can be acquired only once"));
            }
            Ok(None) => return Err(order("every image of the swapchain is acquired already")),
            // Nothing is shown any more; the program is told by the code.
            Err(ClientError::Disconnected(_)) if code != XrResult::SUCCESS => out.set(0),
            Err(error) => return Err(Failure::runtime("cannot hand an image to the program", &error)),
        }
        Ok(code)
    })
}

/// `xrWaitSwapchainImage`
pub unsafe extern "system" fn wait(swapchain: XrSwapchain, info: *const XrSwapchainImageWaitInfo) -> XrResult {
    guard("xrWaitSwapchainImage", || {
        let swapchain = swapchain.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let info = unsafe { input(info, "waitInfo") }?;
        let mut code = swapchain.session.code()?;
        if swapchain.waited.load(Ordering::Acquire) {
            return Err(order("an image was waited for already; it has to be released first"));
        }
        // Less than no time is no time.
        let timeout = Duration::from_nanos(info.timeout.max(0) as u64);
        let start = Instant::now();
        loop {
            let left = timeout.saturating_sub(start.elapsed());
            match swapchain.open.wait(left.min(LOOK_INTERVAL)) {
                Ok(Some(_)) => {
                    swapchain.waited.store(true, Ordering::Release);
                    return Ok(code);
                }
                Ok(None) => return Err(order("there is no acquired image to wait for")),
                Err(ClientError::Timeout) if start.elapsed() >= timeout => return Ok(XrResult::TIMEOUT_EXPIRED),
                Err(ClientError::Timeout) => code = swapchain.session.code()?,
                // Nobody shows the image any more, so nobody minds.
                Err(ClientError::Disconnected(_)) => {
                    let code = swapchain.session.code()?;
                    swapchain.waited.store(true, Ordering::Release);
                    return Ok(code);
                }
                Err(error) => return Err(Failure::runtime("cannot wait for an image", &error)),
            }
        }
    })
}

/// `xrReleaseSwapchainImage`
pub unsafe extern "system" fn release(swapchain: XrSwapchain, info: *const XrSwapchainImageReleaseInfo) -> XrResult {
    guard("xrReleaseSwapchainImage", || {
        let swapchain = swapchain.get()?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { optional_input(info, "releaseInfo") }?;
        let code = swapchain.session.code()?;
        if !swapchain.waited.load(Ordering::Acquire) {
            return Err(order("no image was waited for with xrWaitSwapchainImage"));
        }
        match swapchain.open.release() {
            Ok(Some(_)) => {}
            // Only after the runtime ended while the program was waiting.
            Ok(None) if code != XrResult::SUCCESS => {}
            Ok(None) => return Err(order("there is no image to release")),
            Err(error) => return Err(Failure::runtime("cannot take the image back", &error)),
        }
        swapchain.waited.store(false, Ordering::Release);
        Ok(code)
    })
}
