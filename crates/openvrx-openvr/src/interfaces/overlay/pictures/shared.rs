//! Textures of overlays that programs draw into without telling: shared ones
//! of their own, and what `GetOverlayTexture` hands out.

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use openvrx_client::graphics::Source;
use openvrx_core::display::PixelRect;
use openvrx_ipc::shared::RUNTIME_DASHBOARD_OPEN;
use windows::core::{IUnknown, Interface};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceChild, ID3D11ShaderResourceView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;

use super::super::own::{self, Own};
use super::super::workshop::{self, Workshop};
use super::super::OverlayError;
use super::{show_own, with_picture, Picture};
use crate::abi::Out;
use crate::program::{lock, Program};
use crate::types::{color_space, texture_kind, Texture, TextureBounds};

/// How long a program may keep a shared texture to itself.
const THEIR_TURN_MS: u32 = 20;
/// Time between two looks at shared textures without a display.
const DEFAULT_PERIOD: Duration = Duration::from_millis(11);

/// A texture on the library's device that others draw into.
pub(super) struct Live {
    texture: ID3D11Texture2D,
    color_space: i32,
    /// It was made for `GetOverlayTexture`.
    ours: bool,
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
pub(super) fn keep_fresh(program: &Program) {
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

/// The device of a Direct3D 11 object, or the object itself.
pub fn device_of(object: *mut c_void) -> Option<ID3D11Device> {
    // SAFETY: the program passes a live object or nothing.
    let object = unsafe { IUnknown::from_raw_borrowed(&object) }?;
    // SAFETY: plain call.
    let of_child = || object.cast::<ID3D11DeviceChild>().and_then(|child| unsafe { child.GetDevice() });
    object.cast::<ID3D11Device>().or_else(|_| of_child()).ok()
}

/// A view of a texture for the program, and the texture's size and format.
fn view_on(device: &ID3D11Device, texture: &ID3D11Texture2D) -> windows::core::Result<ID3D11ShaderResourceView> {
    let opened = workshop::open(device, workshop::handle_of(texture)?)?;
    let mut view = None;
    // SAFETY: the texture is on this device.
    unsafe { device.CreateShaderResourceView(&opened, None, Some(&mut view)) }?;
    view.ok_or_else(|| windows::Win32::Foundation::E_FAIL.into())
}

impl Picture {
    /// Show a texture that the program goes on drawing into.
    pub(super) fn show_shared(&mut self, program: &Program, own: &Own, texture: &Texture) -> Result<(), OverlayError> {
        let workshop = program.states.overlay.workshop(program)?;
        let opened = workshop.open(texture.handle).map_err(|error| {
            tracing::warn!(overlay = own.id(), "a shared texture can't be opened: {error}");
            OverlayError::INVALID_TEXTURE
        })?;
        self.live = Some(Live { texture: opened, color_space: texture.color_space, ours: false });
        refresh(program, own, self, &workshop).inspect_err(|_| self.live = None)
    }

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
pub(in crate::interfaces::overlay) fn get_overlay_texture(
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
pub(in crate::interfaces::overlay) fn release_native_overlay_handle(program: &Program, handle: u64, view: *mut c_void) -> OverlayError {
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
