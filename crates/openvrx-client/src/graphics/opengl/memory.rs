//! Sharing with `GL_EXT_memory_object_win32` and `GL_EXT_semaphore_win32`:
//! OpenGL opens the compositor's textures and its fence itself.

use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::{Arc, Mutex};

use openvrx_ipc::formats;
use openvrx_ipc::session::SwapchainRequest;

use super::context::{Context, Gl};
use super::functions::MemoryObjectFunctions;
use super::{no_fence, refuse, Backing, Image, Way, TEXTURE_2D, TEXTURE_2D_ARRAY};
use crate::connection::lock;
use crate::graphics::copying::Texture;
use crate::ClientError;

/// `GL_DEDICATED_MEMORY_OBJECT_EXT`.
const DEDICATED: u32 = 0x9581;
/// `GL_HANDLE_TYPE_D3D11_IMAGE_EXT`.
const D3D11_IMAGE: u32 = 0x958B;
/// `GL_HANDLE_TYPE_D3D12_FENCE_EXT`, which Direct3D 11 shares as well.
const D3D12_FENCE: u32 = 0x9594;
/// `GL_D3D12_FENCE_VALUE_EXT`.
const D3D12_FENCE_VALUE: u32 = 0x9595;
/// `GL_LAYOUT_GENERAL_EXT`.
const LAYOUT_GENERAL: u32 = 0x958D;
/// `GL_DEVICE_LUID_EXT`.
const DEVICE_LUID: u32 = 0x9599;

/// Says what to do about a texture or a fence that can't be opened.
const ANOTHER_CARD: &str = "; is the program on another graphics card than the headset?";

/// See the module.
pub(super) struct MemoryObjects {
    context: Arc<Context>,
    functions: MemoryObjectFunctions,
    luid: u64,
    fence: Mutex<Option<Semaphore>>,
}

impl MemoryObjects {
    pub(super) fn new(context: &Arc<Context>, gl: &Gl<'_>) -> Result<Self, ClientError> {
        let functions: MemoryObjectFunctions = gl.functions()?;
        let mut luid = [0u8; 8];
        // SAFETY: the extension defines the LUID as eight bytes.
        unsafe { (functions.get_bytes)(DEVICE_LUID, luid.as_mut_ptr()) };
        gl.check("the driver doesn't say which graphics card it is for")?;
        Ok(Self { context: Arc::clone(context), functions, luid: u64::from_le_bytes(luid), fence: Mutex::default() })
    }

    /// Open a shared texture whose memory is said to have `size` bytes.
    fn open(&self, gl: &Gl<'_>, handle: &OwnedHandle, request: &SwapchainRequest, internal: u32, size: u64) -> Result<Image, ClientError> {
        let too_large = |_| refuse(format_args!("{request:?} is too large"));
        let [width, height, slices, levels] =
            [request.width, request.height, request.array_size, request.mip_count].map(|n| i32::try_from(n).map_err(too_large));
        let (width, height, slices, levels) = (width?, height?, slices?, levels?);
        let f = &self.functions;
        let (mut texture, mut memory) = (0, 0);
        // SAFETY: each call gets a place for one name.
        unsafe {
            (f.create_textures)(if slices > 1 { TEXTURE_2D_ARRAY } else { TEXTURE_2D }, 1, &mut texture);
            (f.create_memory_objects)(1, &mut memory);
        }
        // From here on, dropping it deletes both.
        let image = Image {
            texture,
            shape: Texture { width: request.width, height: request.height, slices: request.array_size, samples: 1, format: request.format },
            backing: Backing::Memory(Memory { context: Arc::clone(&self.context), functions: *f, texture, memory }),
        };
        // SAFETY: the handle is open, and OpenGL doesn't keep it.  It checks
        // everything else.
        unsafe {
            (f.memory_object_parameter)(memory, DEDICATED, &1);
            (f.import_memory)(memory, size, D3D11_IMAGE, handle.as_raw_handle());
            if slices > 1 {
                (f.storage_3d)(texture, levels, internal, width, height, slices, memory, 0);
            } else {
                (f.storage_2d)(texture, levels, internal, width, height, memory, 0);
            }
        }
        gl.check(&format!("cannot open a shared texture ({request:?}){ANOTHER_CARD}"))?;
        Ok(image)
    }
}

impl Way for MemoryObjects {
    fn luid(&self) -> Option<u64> {
        Some(self.luid)
    }

    fn open_fence(&self, gl: &Gl<'_>, fence: &OwnedHandle) -> Result<(), ClientError> {
        let f = &self.functions;
        let mut name = 0;
        // SAFETY: there is a place for one name.
        unsafe { (f.create_semaphores)(1, &mut name) };
        let semaphore = Semaphore { context: Arc::clone(&self.context), functions: *f, name };
        // SAFETY: the handle is open, and OpenGL doesn't keep it.
        unsafe { (f.import_semaphore)(name, D3D12_FENCE, fence.as_raw_handle()) };
        gl.check(&format!("cannot open the fence{ANOTHER_CARD}"))?;
        *lock(&self.fence) = Some(semaphore);
        Ok(())
    }

    fn open_image(&self, gl: &Gl<'_>, image: &OwnedHandle, request: &SwapchainRequest, internal: u32) -> Result<Image, ClientError> {
        // OpenGL wants to know the size of the memory, and Windows doesn't
        // tell.  NVIDIA's driver refuses too little and doesn't mind too
        // much.  Four times the pixels is more than any padding, but for tiny
        // textures.  A driver that minds may take 0, which it can't mistake
        // for a size.
        let bytes = formats::find(request.format).map_or(0, |format| u64::from(format.bytes));
        let pixels = u64::from(request.width) * u64::from(request.height) * u64::from(request.array_size);
        let generous = 4 * pixels * bytes + (1 << 20);
        self.open(gl, image, request, internal, generous).or_else(|error| self.open(gl, image, request, internal, 0).map_err(|_| error))
    }

    fn signal(&self, gl: &Gl<'_>, value: u64, changed: &[Arc<Image>]) -> Result<(), ClientError> {
        let fence = lock(&self.fence);
        let fence = fence.as_ref().ok_or_else(no_fence)?;
        let textures: Vec<u32> = changed.iter().map(|image| image.texture).collect();
        let layouts = vec![LAYOUT_GENERAL; textures.len()];
        let count = u32::try_from(textures.len()).map_err(|_| refuse("too many images at once"))?;
        // SAFETY: both lists have `count` entries.
        unsafe {
            (self.functions.semaphore_parameter)(fence.name, D3D12_FENCE_VALUE, &value);
            (self.functions.signal_semaphore)(fence.name, 0, std::ptr::null(), count, textures.as_ptr(), layouts.as_ptr());
            // Otherwise the driver might wait until the program shows
            // something in its window.
            (gl.flush)();
        }
        gl.check("cannot signal the fence")
    }
}

/// The memory of a shared texture, and OpenGL's texture in it.
pub(super) struct Memory {
    context: Arc<Context>,
    functions: MemoryObjectFunctions,
    texture: u32,
    memory: u32,
}

impl Drop for Memory {
    fn drop(&mut self) {
        let Self { functions: f, texture, memory, .. } = *self;
        self.context.discard(move |gl| {
            // SAFETY: each call gets one name, which is ours.
            unsafe {
                (gl.delete_textures)(1, &texture);
                (f.delete_memory_objects)(1, &memory);
            }
        });
    }
}

/// The session's fence.
struct Semaphore {
    context: Arc<Context>,
    functions: MemoryObjectFunctions,
    name: u32,
}

impl Drop for Semaphore {
    fn drop(&mut self) {
        let Self { functions: f, name, .. } = *self;
        self.context.discard(move |_| {
            // SAFETY: as for `Memory`.
            unsafe { (f.delete_semaphores)(1, &name) };
        });
    }
}
