//! Programs that draw with OpenGL.
//!
//! Everything goes through the `opengl32.dll` the program has loaded, in the
//! program's own context.  There are two ways to share the compositor's
//! textures, see [`Sharing`].  A driver that has neither is refused, as is
//! Microsoft's software renderer.

mod choice;
mod context;
mod copies;
mod formats;
mod functions;
mod interop;
mod memory;

use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::io::OwnedHandle;
use std::sync::{Arc, Mutex, Weak};

use openvrx_core::display::PixelRect;
use openvrx_ipc::session::SwapchainRequest;

use self::choice::Chosen;
use self::context::{Context, Gl};
use self::copies::Picture;
use self::formats::to_opengl;
use super::copying::{self, Texture};
use super::{GraphicsDevice, Source, SourceInfo, SwapchainImages};
use crate::connection::lock;
use crate::ClientError;

/// `GL_TEXTURE_2D`.
const TEXTURE_2D: u32 = 0x0DE1;
/// `GL_TEXTURE_2D_ARRAY`.
const TEXTURE_2D_ARRAY: u32 = 0x8C1A;

/// Set in [`Source::texture`] when the name is a renderbuffer's: textures and
/// renderbuffers are numbered separately.
const RENDER_BUFFER: usize = 1 << 32;

/// A texture of the program, for [`Source::texture`].  It may be a
/// `GL_TEXTURE_2D`, a `GL_TEXTURE_RECTANGLE`, an array, or multisampled.
pub fn texture(name: u32) -> *mut c_void {
    name as usize as *mut c_void
}

/// A renderbuffer of the program, for [`Source::texture`].
pub fn render_buffer(name: u32) -> *mut c_void {
    (name as usize | RENDER_BUFFER) as *mut c_void
}

fn refuse(message: impl std::fmt::Display) -> ClientError {
    ClientError::Graphics(format!("OpenGL: {message}"))
}

fn no_fence() -> ClientError {
    ClientError::Graphics("the session's fence isn't open".into())
}

/// How the compositor's textures get into the program's context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sharing {
    /// With `GL_EXT_memory_object_win32` and `GL_EXT_semaphore_win32`.
    /// OpenGL opens them itself.  The program draws right into them, and sees
    /// what the compositor draws there.
    MemoryObjects,
    /// With `WGL_NV_DX_interop2`, which drivers had earlier.  The program
    /// draws into textures of a Direct3D 11 device that belongs to this
    /// library, and [`GraphicsDevice::signal`] copies them.  Nothing copies
    /// the other way, so what the compositor draws, the program can't see.
    Interop,
}

/// A way to share textures.  What gets a [`Gl`] runs in that context.
trait Way: Send + Sync {
    /// LUID of the graphics card.
    fn luid(&self) -> Option<u64>;

    /// Open the session's fence.
    fn open_fence(&self, gl: &Gl<'_>, fence: &OwnedHandle) -> Result<(), ClientError>;

    /// Open an image of a swapchain.  `internal` is the internal format for
    /// the one in `request`.
    fn open_image(&self, gl: &Gl<'_>, image: &OwnedHandle, request: &SwapchainRequest, internal: u32) -> Result<Image, ClientError>;

    /// Have the GPU set the fence to `value` after everything it was given
    /// before, with the content of the `changed` images ready for the
    /// compositor.
    fn signal(&self, gl: &Gl<'_>, value: u64, changed: &[Arc<Image>]) -> Result<(), ClientError>;
}

/// An image of a swapchain.
struct Image {
    /// Name of the texture.
    texture: u32,
    /// What [`copying::check`] wants to know.
    shape: Texture,
    backing: Backing,
}

/// What an [`Image`] consists of.  Dropping it deletes the texture.
enum Backing {
    /// Only dropped.
    Memory(#[allow(dead_code)] memory::Memory),
    Lent(interop::Lent),
}

impl Image {
    fn lent(&self) -> Option<&interop::Lent> {
        match &self.backing {
            Backing::Memory(_) => None,
            Backing::Lent(lent) => Some(lent),
        }
    }
}

/// A program's OpenGL context.
///
/// # Threads
///
/// A context can be current on one thread at a time.  These functions need
/// the program's: [`OpenGl::new`], [`GraphicsDevice::import_fence`],
/// [`GraphicsDevice::import_images`] and so [`Session::open_swapchain`],
/// [`GraphicsDevice::signal`], [`GraphicsDevice::describe`] and
/// [`GraphicsDevice::copy`].  It may be current on the thread that calls
/// them, or on none; then it is current there only during the call, and
/// afterwards the thread has again what it had before.  While it is current
/// on another thread, they fail.
///
/// For OpenXR that fits `xrCreateSession`, `xrCreateSwapchain` and
/// `xrEndFrame`: a program may not have the context current elsewhere while
/// it calls them.  For OpenVR it is current on the thread that calls
/// `IVRCompositor::Submit` or shows a texture on an overlay.
///
/// Acquiring, waiting for and releasing images doesn't need the context.
/// Neither does dropping a swapchain or this object: what can't be deleted
/// right away is deleted during the next of the calls above.
///
/// # What stays as it is
///
/// All the program's bindings and other state.  Only errors it has not asked
/// for are gone: `glGetError` returns none afterwards.
///
/// [`GraphicsDevice::copy`] doesn't belong between `glBeginConditionalRender`
/// and `glEndConditionalRender`.  The driver may leave the copy out there, and
/// neither says so nor has a way to ask.
///
/// # Images
///
/// Swapchain images are names of `GL_TEXTURE_2D` textures, or of
/// `GL_TEXTURE_2D_ARRAY` if they have several slices.  OpenGL's first row is
/// the bottom one, see [`GraphicsDevice::is_bottom_up`].  That also goes for
/// the region of a copy, which counts rows the way they are stored.
///
/// [`Session::open_swapchain`]: crate::session::Session::open_swapchain
pub struct OpenGl {
    context: Arc<Context>,
    way: Mutex<Chosen>,
    /// The swapchain images there are, by name.
    images: Mutex<HashMap<u32, Weak<Image>>>,
    /// Those that have been drawn into since the last signal.
    changed: Changed,
}

/// Images with new content that the compositor can't rely on yet.
type Changed = Arc<Mutex<Vec<Arc<Image>>>>;

/// Remember an image for the next signal.
fn mark(changed: &Changed, image: &Arc<Image>) {
    let mut changed = lock(changed);
    if !changed.iter().any(|other| Arc::ptr_eq(other, image)) {
        changed.push(Arc::clone(image));
    }
}

impl OpenGl {
    /// For the program's device context (`HDC`) and rendering context
    /// (`HGLRC`).
    ///
    /// # Safety
    /// Both must be live, and the context current on the calling thread or
    /// on none.
    pub unsafe fn new(device_context: *mut c_void, context: *mut c_void) -> Result<Self, ClientError> {
        Self::open(Context::new(device_context, context, None)?, true)
    }

    /// As [`OpenGl::new`], but only in this way.  `new` takes the best one the
    /// driver has, and the other one if that turns out not to work.
    ///
    /// # Safety
    /// As for [`OpenGl::new`].
    pub unsafe fn with_sharing(device_context: *mut c_void, context: *mut c_void, sharing: Sharing) -> Result<Self, ClientError> {
        Self::open(Context::new(device_context, context, Some(sharing))?, false)
    }

    /// As [`OpenGl::new`] with a driver that promises memory objects and then
    /// opens nothing with them.  For tests: nobody has such a driver at hand.
    ///
    /// # Safety
    /// As for [`OpenGl::new`].
    #[doc(hidden)]
    pub unsafe fn with_empty_promises(device_context: *mut c_void, context: *mut c_void) -> Result<Self, ClientError> {
        let context = Arc::new(Context::new(device_context, context, None)?);
        let way = Chosen::empty_promise(&context, &context.enter()?)?;
        Ok(Self { context, way: Mutex::new(way), images: Mutex::default(), changed: Changed::default() })
    }

    /// For the context that is current on the calling thread.
    pub fn current() -> Result<Self, ClientError> {
        Self::open(Context::current()?, true)
    }

    /// Whether the context is current on the calling thread.  OpenVR programs
    /// don't say which one they use.  When this turns false, the program has
    /// probably made a new one, and everything has to be opened again there.
    pub fn is_current(&self) -> bool {
        self.context.is_current()
    }

    /// How textures are shared.  It can only change while the fence or the
    /// first swapchain is opened.
    pub fn sharing(&self) -> Sharing {
        lock(&self.way).sharing()
    }

    fn open(context: Context, may_change: bool) -> Result<Self, ClientError> {
        let context = Arc::new(context);
        let way = Chosen::new(&context, &context.enter()?, may_change)?;
        Ok(Self { context, way: Mutex::new(way), images: Mutex::default(), changed: Changed::default() })
    }

    /// The way in use.  Not to be held while OpenGL works: it is the
    /// program's thread that calls, but nothing says that it's only one.
    fn way(&self) -> Arc<dyn Way> {
        lock(&self.way).way()
    }

    /// Whether a swapchain is open.
    fn has_images(&self) -> bool {
        lock(&self.images).values().any(|image| image.strong_count() > 0)
    }
}

struct Images {
    images: Vec<Arc<Image>>,
    native: Vec<u64>,
    changed: Changed,
}

impl SwapchainImages for Images {
    fn native(&self) -> &[u64] {
        &self.native
    }

    /// Only takes a note, because the program may have the context current on
    /// another thread than this one.
    fn take_back(&self, image: u32) -> Result<(), ClientError> {
        let image = self.images.get(image as usize).ok_or_else(|| refuse(format_args!("the swapchain has no image {image}")))?;
        mark(&self.changed, image);
        Ok(())
    }
}

impl GraphicsDevice for OpenGl {
    fn adapter_luid(&self) -> Option<u64> {
        self.way().luid()
    }

    fn import_fence(&self, fence: OwnedHandle) -> Result<(), ClientError> {
        let gl = self.context.enter()?;
        lock(&self.way).open_fence(&self.context, &gl, fence)
    }

    fn signal(&self, value: u64) -> Result<(), ClientError> {
        let gl = self.context.enter()?;
        let changed = std::mem::take(&mut *lock(&self.changed));
        self.way().signal(&gl, value, &changed).inspect_err(|_| {
            // The next signal has to make up for it: an image may be shown
            // for longer than one frame.
            changed.iter().for_each(|image| mark(&self.changed, image));
        })
    }

    fn native_format(&self, format: u32) -> Option<i64> {
        to_opengl(format).map(i64::from)
    }

    fn is_bottom_up(&self) -> bool {
        true
    }

    fn adapt_request(&self, request: SwapchainRequest) -> SwapchainRequest {
        super::with_matching_slices(request)
    }

    fn import_images(&self, images: Vec<OwnedHandle>, request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError> {
        let internal = to_opengl(request.format);
        let internal = internal.ok_or_else(|| refuse(format_args!("there is no internal format like DXGI_FORMAT {}", request.format)))?;
        let gl = self.context.enter()?;
        let open_all = |way: &dyn Way| {
            let open = |image| way.open_image(&gl, image, request, internal).map(Arc::new);
            images.iter().map(open).collect::<Result<Vec<_>, _>>()
        };
        let images = match open_all(&*self.way()) {
            // Images of both kinds at once can't be signalled together.
            Err(error) if !self.has_images() => {
                lock(&self.way).change(&self.context, &gl, &error)?;
                // Then it's the first way's problem that is worth telling.
                open_all(&*self.way()).map_err(|_| error)?
            }
            other => other?,
        };
        let mut known = lock(&self.images);
        known.retain(|_, image| image.strong_count() > 0);
        known.extend(images.iter().map(|image| (image.texture, Arc::downgrade(image))));
        let native = images.iter().map(|image| u64::from(image.texture)).collect();
        Ok(Box::new(Images { images, native, changed: Arc::clone(&self.changed) }))
    }

    unsafe fn describe(&self, source: &Source) -> Result<SourceInfo, ClientError> {
        let shape = Picture::of_program(&self.context.enter()?, source.texture)?.shape;
        Ok(SourceInfo { width: shape.width, height: shape.height, samples: shape.samples, format: shape.format })
    }

    unsafe fn copy(&self, source: &Source, region: PixelRect, target: u64, slice: u32) -> Result<(), ClientError> {
        let image = u32::try_from(target).ok().and_then(|name| lock(&self.images).get(&name).and_then(Weak::upgrade));
        let image = image.ok_or_else(|| refuse("that is no image of a swapchain"))?;
        let gl = self.context.enter()?;
        let from = Picture::of_program(&gl, source.texture)?;
        let area = copying::check(&from.shape, source.slice, region, &image.shape, slice)?;
        copies::copy(&gl, &from, source.slice, &area, &Picture::of_swapchain(image.texture, image.shape), slice)?;
        mark(&self.changed, &image);
        Ok(())
    }
}
