//! What is on overlays.

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use openvrx_assets::Rgba;
use openvrx_client::graphics::Source;
use openvrx_core::display::PixelRect;
use openvrx_ipc::events as kind;
use openvrx_ipc::shared::{LAYER_FLIPPED, LAYER_GAMMA, RUNTIME_DASHBOARD_OPEN};
use windows::core::{IUnknown, Interface};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceChild, ID3D11ShaderResourceView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;

use super::looks::Shown;
use super::own::{self, Own};
use super::workshop::{self, Pixels, Workshop};
use super::{OverlayError, State};
use crate::abi::{In, Out, Text};
use crate::program::{lock, Program};
use crate::textures::{Canvas, Painted, Problem, Slice};
use crate::types::{color_space, texture_kind, Texture, TextureBounds, NO_DEVICE};

/// No graphics card has larger textures.
const LARGEST: u32 = 16384;
/// How long a program may keep a shared texture to itself.
const THEIR_TURN_MS: u32 = 20;
/// Time between two looks at shared textures without a display.
const DEFAULT_PERIOD: Duration = Duration::from_millis(11);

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
    handed_out: Vec<usize>,
}

/// A texture on the library's device that others draw into.
struct Live {
    texture: ID3D11Texture2D,
    color_space: i32,
    /// It was made for `GetOverlayTexture`.
    ours: bool,
}

fn refused(problem: &Problem) -> OverlayError {
    match problem {
        Problem::Missing(_) | Problem::Format(_) => OverlayError::INVALID_TEXTURE,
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
    texture: &ID3D11Texture2D,
    space: i32,
    workshop: &Workshop,
) -> Result<(), OverlayError> {
    let texture = Texture { handle: texture.as_raw(), kind: texture_kind::DIRECT3D, color_space: space };
    // SAFETY: it is borrowed for the call.
    unsafe { show(program, own, picture, &texture, Some(workshop)) }
}

/// Show what is in a shared texture now.
fn refresh(program: &Program, own: &Own, picture: &mut Picture, workshop: &Workshop) -> Result<(), OverlayError> {
    let Some(Live { texture, color_space, .. }) = &picture.live else { return Ok(()) };
    let (texture, color_space) = (texture.clone(), *color_space);
    // Some textures have a lock that says whose turn it is.
    let turn = texture.cast::<IDXGIKeyedMutex>().ok();
    if let Some(turn) = &turn {
        // SAFETY: plain call; waiting too long is an error as well.
        if unsafe { turn.AcquireSync(0, THEIR_TURN_MS) }.is_err() {
            tracing::debug!(overlay = own.id(), "the program keeps its shared texture to itself");
            return Err(OverlayError::REQUEST_FAILED);
        }
    }
    let result = show_own(program, own, picture, &texture, color_space, workshop);
    if let Some(turn) = turn {
        // SAFETY: it was acquired above.
        if let Err(error) = unsafe { turn.ReleaseSync(0) } {
            tracing::warn!("a shared texture can't be given back: {error}");
        }
    }
    result
}

/// Overlays whose texture a program draws into at any time are looked at as
/// often as the display shows a picture.
fn keep_fresh(program: &Program) {
    let state = &program.states.overlay;
    if state.refreshing.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(shared) = crate::program::current().filter(|current| std::ptr::eq(Arc::as_ptr(current), program)) else {
        state.refreshing.store(false, Ordering::Release);
        return;
    };
    let program = Arc::downgrade(&shared);
    let thread = std::thread::Builder::new().name("openvrx overlays".into()).spawn(move || while refresh_all(&program) {});
    if let Err(error) = thread {
        tracing::error!("shared textures of overlays won't be kept up to date: {error}");
        state.refreshing.store(false, Ordering::Release);
    }
}

/// Says whether to go on.
fn refresh_all(program: &Weak<Program>) -> bool {
    let Some(program) = program.upgrade().filter(|program| !program.is_ending()) else { return false };
    let state = &program.states.overlay;
    let dashboard = program.has_flag(RUNTIME_DASHBOARD_OPEN);
    let mut any = false;
    for own in state.all_own() {
        let mut picture = lock(&own.picture);
        if picture.live.is_none() {
            continue;
        }
        any = true;
        let looks = own.looks();
        let seen = if looks.in_dashboard() { dashboard } else { looks.shown };
        // It says itself what goes wrong, and the next time may be better.
        if let Some(workshop) = seen.then(|| state.workshop(&program).ok()).flatten() {
            let _ = refresh(&program, &own, &mut picture, &workshop);
        }
        drop(picture);
        // The first copy is of another size than the program's picture was.
        if own.looks().picture != looks.picture && own::apply(&program, &own).is_err() {
            tracing::debug!(overlay = own.id(), "an overlay has the size of its last picture");
        }
    }
    if !any {
        state.refreshing.store(false, Ordering::Release);
        // Somebody may have added one since.
        if !state.all_own().iter().any(|own| lock(&own.picture).live.is_some()) || state.refreshing.swap(true, Ordering::AcqRel) {
            return false;
        }
    }
    let rate = program.display().map(|display| display.geometry.refresh_hz).filter(|rate| rate.is_finite() && *rate >= 1.0);
    drop(program);
    std::thread::sleep(rate.map_or(DEFAULT_PERIOD, |rate| Duration::from_secs_f32(1.0 / rate)));
    true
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
                let workshop = program.states.overlay.workshop(program)?;
                let opened = workshop.open(texture.handle).map_err(|error| {
                    tracing::warn!(overlay = own.id(), "a shared texture can't be opened: {error}");
                    OverlayError::INVALID_TEXTURE
                })?;
                picture.live = Some(Live { texture: opened, color_space: texture.color_space, ours: false });
                refresh(program, own, picture, &workshop).inspect_err(|_| picture.live = None)?;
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
        picture.given = Some((texture_kind::DIRECT3D, color_space::AUTO));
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

/// The device of a Direct3D 11 object, or the object itself.
pub fn device_of(object: *mut c_void) -> Option<ID3D11Device> {
    // SAFETY: the program passes a live object or nothing.
    let object = unsafe { IUnknown::from_raw_borrowed(&object) }?;
    // SAFETY: plain call.
    let of_child = || object.cast::<ID3D11DeviceChild>().and_then(|child| unsafe { child.GetDevice() });
    object.cast::<ID3D11Device>().or_else(|_| of_child()).ok()
}

/// A view of a texture for the program, and the texture's size and format.
pub fn view_on(device: &ID3D11Device, texture: &ID3D11Texture2D) -> windows::core::Result<ID3D11ShaderResourceView> {
    let opened = workshop::open(device, workshop::handle_of(texture)?)?;
    let mut view = None;
    // SAFETY: the texture is on this device.
    unsafe { device.CreateShaderResourceView(&opened, None, Some(&mut view)) }?;
    view.ok_or_else(|| windows::Win32::Foundation::E_FAIL.into())
}

impl Picture {
    /// A texture on the library's device that others may draw into from now
    /// on, with what is on the overlay.
    fn open_up(&mut self, workshop: &Workshop) -> Result<ID3D11Texture2D, OverlayError> {
        if let Some(live) = &self.live {
            return Ok(live.texture.clone());
        }
        let texture = self.copy_out(workshop)?;
        self.live = Some(Live { texture: texture.clone(), color_space: color_space::AUTO, ours: true });
        Ok(texture)
    }

    /// A copy of what is on the overlay, on the library's device.
    pub fn copy_out(&self, workshop: &Workshop) -> Result<ID3D11Texture2D, OverlayError> {
        let failed = |error: &dyn std::fmt::Display| {
            tracing::warn!("an overlay's texture can't be handed out: {error}");
            OverlayError::REQUEST_FAILED
        };
        let (painted, image) = self.painted.as_ref().zip(self.canvas.native_image()).ok_or(OverlayError::INVALID_TEXTURE)?;
        if painted.device.graphics().is_bottom_up() || !painted.device.is_direct3d11() {
            return Err(failed(&"only textures of Direct3D 11 can"));
        }
        let [width, height] = self.size;
        let texture = workshop.shared_texture(width, height, painted.swapchain.request().format).map_err(|error| failed(&error))?;
        let their_image = image as *mut c_void;
        let device = device_of(their_image).ok_or(OverlayError::REQUEST_FAILED)?;
        let target = workshop::handle_of(&texture).and_then(|handle| workshop::open(&device, handle)).map_err(|error| failed(&error))?;
        let region = PixelRect { x: 0, y: 0, width, height };
        // SAFETY: both textures are live and on the same device.
        unsafe { painted.device.graphics().copy(&Source { texture: their_image, slice: 0 }, region, target.as_raw() as u64, 0) }
            .map_err(|error| failed(&error))?;
        // SAFETY: plain calls.
        if let Ok(context) = unsafe { device.GetImmediateContext() } {
            // SAFETY: as above.
            unsafe { context.Flush() };
        }
        Ok(texture)
    }
}

/// A view of the overlay's texture on the device of `object`.  Programs draw
/// into the texture, so from now on it is looked at for every frame.
#[allow(clippy::too_many_arguments)] // as many as the method has
pub(super) fn get_overlay_texture(
    program: &Program,
    handle: u64,
    view: Out<*mut c_void>,
    object: *mut c_void,
    width: Out<u32>,
    height: Out<u32>,
    format: Out<u32>,
    api: Out<i32>,
    space: Out<i32>,
    bounds: Out<TextureBounds>,
) -> OverlayError {
    let mut live = false;
    let code = with_picture(program, handle, |own, picture| {
        let looks = own.looks();
        let shown = looks.picture.ok_or(OverlayError::INVALID_TEXTURE)?;
        if view.is_wanted() {
            let device = device_of(object).ok_or(OverlayError::INVALID_PARAMETER)?;
            let workshop = program.states.overlay.workshop(program)?;
            let texture = picture.open_up(&workshop)?;
            let made = view_on(&device, &texture).map_err(|error| {
                tracing::warn!(overlay = own.id(), "the overlay's texture can't be used on the program's device: {error}");
                OverlayError::REQUEST_FAILED
            })?;
            let description = workshop::describe(&texture);
            format.write(description.Format.0 as u32);
            // The reference is the program's now.
            let address = made.into_raw();
            picture.handed_out.push(address as usize);
            view.write(address);
            live = true;
        } else if let Some(painted) = &picture.painted {
            format.write(painted.swapchain.request().format);
        }
        width.write(shown.size[0]);
        height.write(shown.size[1]);
        let (_, given_space) = picture.given.unwrap_or_default();
        api.write(texture_kind::DIRECT3D);
        space.write(if given_space == color_space::AUTO { looks.color_space } else { given_space });
        bounds.write(looks.bounds);
        Ok(())
    });
    if live && code == OverlayError::NONE {
        keep_fresh(program);
    }
    code
}

/// The program won't draw into it any more.
pub(super) fn release_native_overlay_handle(program: &Program, handle: u64, view: *mut c_void) -> OverlayError {
    with_picture(program, handle, |own, picture| {
        let position = picture.handed_out.iter().position(|address| *address == view as usize);
        picture.handed_out.swap_remove(position.ok_or(OverlayError::INVALID_PARAMETER)?);
        // SAFETY: it is a reference that the program got from
        // `GetOverlayTexture` and hasn't given back yet.
        drop(unsafe { ID3D11ShaderResourceView::from_raw(view) });
        if picture.handed_out.is_empty() && picture.live.as_ref().is_some_and(|live| live.ours) {
            let workshop = program.states.overlay.workshop(program)?;
            // What it has drawn last stays.
            refresh(program, own, picture, &workshop)?;
            picture.live = None;
        }
        Ok(())
    })
}
