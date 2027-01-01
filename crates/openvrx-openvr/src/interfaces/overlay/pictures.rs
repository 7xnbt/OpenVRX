//! What is on overlays.

#[cfg(windows)]
mod shared;
#[cfg(not(windows))]
#[path = "pictures/none_shared.rs"]
mod shared;

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use openvrx_assets::Rgba;
use openvrx_ipc::events as kind;
use openvrx_ipc::shared::{LAYER_FLIPPED, LAYER_GAMMA};

#[cfg(windows)]
pub use self::shared::device_of;
use self::shared::{keep_fresh, Live};
pub(super) use self::shared::{get_overlay_texture, release_native_overlay_handle};
use super::looks::Shown;
use super::own::{self, Own};
use super::workshop::{self, Painting, Pixels, Workshop};
use super::{OverlayError, State};
use crate::abi::{In, Out, Text};
use crate::program::{lock, Program};
use crate::textures::{Canvas, Painted, Problem, Slice};
use crate::types::{color_space, texture_kind, Texture, TextureBounds, NO_DEVICE};

/// No graphics card has larger textures.
const LARGEST: u32 = 16384;

/// The picture of an overlay: the runtime's copy, and where it came from.
#[derive(Default)]
pub struct Picture {
    canvas: Canvas,
    painted: Option<Painted>,
    /// Width and height of the program's picture, which is in the upper left
    /// of the runtime's copy.
    size: [u32; 2],
    /// What the program said when it passed the picture.
    given: Option<(i32, i32)>,
    /// For `GetOverlayImageData`.
    pixels: Option<Pixels>,
    /// The program has changed the pixels more than once.
    changes: bool,
    /// The program draws into this without telling.
    live: Option<Live>,
    /// Views that the program has to give back.
    #[cfg(windows)]
    handed_out: Vec<usize>,
}

fn refused(problem: &Problem) -> OverlayError {
    match problem {
        Problem::Missing(_) | Problem::Format(_) => OverlayError::INVALID_TEXTURE,
        #[cfg(target_os = "linux")]
        Problem::VulkanFormat(_) => OverlayError::INVALID_TEXTURE,
        Problem::WrongDevice | Problem::NotShared(_) | Problem::Unsupported(_) | Problem::Busy => OverlayError::REQUEST_FAILED,
    }
}

impl State {
    /// The library's graphics device.
    pub fn workshop(&self, program: &Program) -> Result<Arc<Workshop>, OverlayError> {
        let mut workshop = lock(&self.workshop);
        if let Some(workshop) = workshop.as_ref() {
            return Ok(Arc::clone(workshop));
        }
        let made = Workshop::new(program.display().and_then(|display| display.adapter_luid)).map_err(|error| {
            tracing::error!("no graphics device for overlays: {error}");
            OverlayError::REQUEST_FAILED
        })?;
        Ok(Arc::clone(workshop.insert(Arc::new(made))))
    }
}

/// Show a texture.  `library` is the library's device, if it is on that one.
///
/// # Safety
/// The texture must be what it says.
unsafe fn show(program: &Program, own: &Own, picture: &mut Picture, texture: &Texture, library: Option<&Workshop>) -> Result<(), OverlayError> {
    let mut texture = *texture;
    if !matches!(texture.color_space, color_space::GAMMA | color_space::LINEAR) {
        texture.color_space = own.looks().color_space;
    }
    let session = own.client().session();
    let failed = |problem: Problem| {
        tracing::warn!(overlay = own.id(), "the picture can't be shown: {problem}");
        refused(&problem)
    };
    let _ours = library.map(Workshop::reserve);
    // SAFETY: passed on to the caller.
    let given = unsafe { program.textures.look_at(program, session, &texture, 0, Slice::Number(0)) }.map_err(failed)?;
    let painted = picture.canvas.paint(session, &given, &TextureBounds::default()).map_err(failed)?;
    if painted.layer_flags & LAYER_GAMMA != 0 {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if !TOLD.swap(true, Ordering::Relaxed) {
            tracing::warn!("pictures of overlays with more than eight bits per colour count as linear, so this one will look too bright");
        }
    }
    let ready = match library {
        // The session has one fence for all devices.  Values from this one
        // could overtake those of the program's, so it isn't used.
        Some(workshop) => workshop.finish().map(|()| 0).map_err(|error| error.to_string()),
        None => session.signal(painted.device.graphics()).map_err(|error| error.to_string()),
    };
    let shown = ready.and_then(|value| {
        own.client().set_image(&painted.swapchain, painted.image.image, painted.image.slice, value).map_err(|error| error.to_string())
    });
    shown.map_err(|error| {
        tracing::warn!(overlay = own.id(), "the picture can't be handed over: {error}");
        OverlayError::REQUEST_FAILED
    })?;
    let request = painted.swapchain.request();
    let shown = Shown {
        size: given.size(),
        image_size: [request.width, request.height],
        area: painted.bounds,
        bottom_up: painted.layer_flags & LAYER_FLIPPED != 0,
    };
    own.with_looks(|looks| {
        looks.picture = Some(shown);
        looks.cleared = false;
    });
    picture.painted = Some(painted);
    picture.size = given.size();
    Ok(())
}

/// Show a texture of the library's device.
fn show_own(
    program: &Program,
    own: &Own,
    picture: &mut Picture,
    texture: &Painting,
    space: i32,
    workshop: &Workshop,
) -> Result<(), OverlayError> {
    let texture = Texture { handle: workshop::address_of(texture), kind: workshop::PAINTING, color_space: space };
    // SAFETY: it is borrowed for the call.
    unsafe { show(program, own, picture, &texture, Some(workshop)) }
}

/// Do something with the picture of an overlay, and tell the runtime what
/// its size means.
fn with_picture(program: &Program, handle: u64, work: impl FnOnce(&Arc<Own>, &mut Picture) -> Result<(), OverlayError>) -> OverlayError {
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let before = own.looks().picture;
    let done = work(&own, &mut lock(&own.picture));
    if done.is_ok() && own.looks().picture == before {
        return OverlayError::NONE;
    }
    done.and_then(|()| own::apply(program, &own)).err().unwrap_or(OverlayError::NONE)
}

pub(super) fn set_overlay_texture(program: &Program, handle: u64, texture: In<Texture>) -> OverlayError {
    let Some(texture) = texture.read() else { return OverlayError::INVALID_TEXTURE };
    let mut live = false;
    let code = with_picture(program, handle, |own, picture| {
        match texture.kind {
            texture_kind::DXGI_SHARED_HANDLE => {
                picture.show_shared(program, own, &texture)?;
                live = true;
            }
            texture_kind::SHARED_HANDLE => {
                tracing::warn!("textures of IVRIPCResourceManager can't be shown");
                return Err(OverlayError::INVALID_TEXTURE);
            }
            _ => {
                // SAFETY: that is what the program promises.
                unsafe { show(program, own, picture, &texture, None) }?;
                picture.live = None;
            }
        }
        picture.given = Some((texture.kind, texture.color_space));
        picture.pixels = None;
        Ok(())
    });
    if live && code == OverlayError::NONE {
        keep_fresh(program);
    }
    code
}

/// Show pixels, and tell the program when they are there.
fn show_pixels(program: &Program, handle: u64, pixels: Pixels, once: bool) -> OverlayError {
    let code = with_picture(program, handle, |own, picture| {
        let workshop = program.states.overlay.workshop(program)?;
        let [width, height] = pixels.size;
        let texture = workshop.paint(width, height, &pixels.bytes).map_err(|error| {
            tracing::warn!(width, height, "the picture can't be made into a texture: {error}");
            OverlayError::REQUEST_FAILED
        })?;
        // Many overlays get one picture and keep it, so it isn't there three
        // times until it has changed.
        if once || picture.pixels.is_none() {
            picture.canvas = Canvas::still();
            picture.changes = false;
        } else if !picture.changes {
            picture.canvas = Canvas::default();
            picture.changes = true;
        }
        show_own(program, own, picture, &texture, color_space::AUTO, &workshop)?;
        picture.live = None;
        picture.given = Some((workshop::PAINTING, color_space::AUTO));
        picture.pixels = Some(pixels);
        Ok(())
    });
    if code == OverlayError::NONE {
        tell(program, handle, kind::IMAGE_LOADED);
    }
    code
}

fn tell(program: &Program, handle: u64, kind: u32) {
    let overlay = crate::handles::overlay_id(handle).unwrap_or(0);
    program.events.add(kind, NO_DEVICE, overlay, [handle, 0, 0, 0, 0, 0]);
}

/// Pixels are red, green, blue and alpha with eight bits each.  SteamVR
/// takes nothing else either.
pub(super) fn set_overlay_raw(program: &Program, handle: u64, buffer: *mut c_void, width: u32, height: u32, depth: u32) -> OverlayError {
    if let Err(code) = own::find(program, handle) {
        return code;
    }
    if buffer.is_null() || depth != 4 || !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) {
        return OverlayError::INVALID_PARAMETER;
    }
    let length = width as usize * height as usize * 4;
    // SAFETY: the program says that there are as many bytes.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), length) }.to_vec();
    show_pixels(program, handle, Pixels { size: [width, height], bytes }, false)
}

/// PNG, JPEG, TGA and BMP.  The file is read before this returns; the event
/// comes all the same.
pub(super) fn set_overlay_from_file(program: &Program, handle: u64, path: Text) -> OverlayError {
    if let Err(code) = own::find(program, handle) {
        return code;
    }
    let Some(path) = path.get() else { return OverlayError::INVALID_PARAMETER };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(path, "the picture can't be read: {error}");
            return OverlayError::UNABLE_TO_LOAD_FILE;
        }
    };
    match Rgba::decode(&bytes, Path::new(path)) {
        Ok(image) if (1..=LARGEST).contains(&image.width) && (1..=LARGEST).contains(&image.height) => {
            show_pixels(program, handle, Pixels { size: [image.width, image.height], bytes: image.pixels }, true)
        }
        result => {
            tracing::warn!(path, error = ?result.err(), "the file holds no picture that can be shown");
            tell(program, handle, kind::IMAGE_FAILED);
            OverlayError::UNABLE_TO_LOAD_FILE
        }
    }
}

/// The runtime keeps the last picture, but nothing of it is seen.
pub(super) fn clear_overlay_texture(program: &Program, handle: u64) -> OverlayError {
    with_picture(program, handle, |own, picture| {
        picture.live = None;
        picture.pixels = None;
        picture.given = None;
        picture.painted = None;
        own.with_looks(|looks| {
            looks.cleared |= looks.picture.is_some();
            looks.picture = None;
        });
        Ok(())
    })
}

/// Only pictures that came as pixels or as a file can be read back.
pub(super) fn get_overlay_image_data(
    program: &Program,
    handle: u64,
    buffer: *mut c_void,
    room: u32,
    width: Out<u32>,
    height: Out<u32>,
) -> OverlayError {
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let picture = lock(&own.picture);
    let Some(pixels) = &picture.pixels else { return OverlayError::INVALID_TEXTURE };
    width.write(pixels.size[0]);
    height.write(pixels.size[1]);
    if buffer.is_null() || (room as usize) < pixels.bytes.len() {
        return OverlayError::ARRAY_TOO_SMALL;
    }
    // SAFETY: the program has room for that many bytes.
    unsafe { std::ptr::copy_nonoverlapping(pixels.bytes.as_ptr(), buffer.cast::<u8>(), pixels.bytes.len()) };
    OverlayError::NONE
}

pub(super) fn get_overlay_texture_size(program: &Program, handle: u64, width: Out<u32>, height: Out<u32>) -> OverlayError {
    own::look(program, handle, |looks| match looks.picture {
        Some(shown) => {
            width.write(shown.size[0]);
            height.write(shown.size[1]);
            OverlayError::NONE
        }
        // SteamVR's answer, although the handle is fine.
        None => OverlayError::INVALID_HANDLE,
    })
}
