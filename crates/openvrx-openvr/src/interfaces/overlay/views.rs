//! The methods of `IVROverlayView`, which deal with the same overlays.

use std::ffi::c_void;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

use super::{own, pictures, workshop, OverlayError};
use crate::abi::{In, Out};
use crate::program::{lock, Program};
use crate::types::overlay::{NativeDevice, OverlayView};
use crate::types::{texture_kind, Event, Texture};

/// `DeviceType_DirectX11`.
const DIRECT3D11: i32 = 0;

/// A copy of the overlay's picture as it is now, on the program's device.
/// Whoever wants a newer one asks again with the same view.
pub fn acquire_overlay_view(program: &Program, handle: u64, device: In<NativeDevice>, view: Out<OverlayView>, size: u32) -> OverlayError {
    if !view.is_wanted() || size as usize != size_of::<OverlayView>() {
        return OverlayError::INVALID_PARAMETER;
    }
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    // SAFETY: the program passes a live device or nothing.
    let given = device.read().filter(|device| device.kind == DIRECT3D11);
    let device = given.and_then(|device| pictures::device_of(device.handle));
    let Some(device) = device else {
        tracing::warn!("views of overlays are only made for Direct3D 11");
        return OverlayError::REQUEST_FAILED;
    };
    let copied = match program.states.overlay.workshop(program) {
        Ok(workshop) => lock(&own.picture).copy_out(&workshop),
        Err(code) => Err(code),
    };
    let texture = match copied.map(|copy| on(&device, &copy)) {
        Ok(Ok(texture)) => texture.into_raw(),
        // There is no picture yet.
        Err(OverlayError::INVALID_TEXTURE) => std::ptr::null_mut(),
        Ok(Err(error)) => {
            tracing::warn!(overlay = own.id(), "the overlay's texture can't be used on the program's device: {error}");
            return OverlayError::REQUEST_FAILED;
        }
        Err(code) => return code,
    };
    let looks = own.looks();
    // The address is only compared with those that were handed out.
    if let Some(old) = view.read() {
        let_go(program, old.texture.handle);
    }
    if !texture.is_null() {
        lock(&program.states.overlay.views).insert(texture as usize);
    }
    view.write(OverlayView {
        overlay: handle,
        texture: Texture { handle: texture, kind: texture_kind::DIRECT3D, color_space: looks.color_space },
        bounds: looks.bounds,
    });
    OverlayError::NONE
}

fn on(device: &ID3D11Device, texture: &ID3D11Texture2D) -> windows::core::Result<ID3D11Texture2D> {
    workshop::open(device, workshop::handle_of(texture)?)
}

/// Let go of a texture that was handed out.  Says whether it was.
fn let_go(program: &Program, texture: *mut c_void) -> bool {
    let known = lock(&program.states.overlay.views).remove(&(texture as usize));
    if known {
        // SAFETY: it is the reference that the program got.
        drop(unsafe { ID3D11Texture2D::from_raw(texture) });
    }
    known
}

/// Afterwards the view has no texture.
pub fn release_overlay_view(program: &Program, view: Out<OverlayView>) -> OverlayError {
    let Some(old) = view.read() else { return OverlayError::INVALID_PARAMETER };
    if !old.texture.handle.is_null() && !let_go(program, old.texture.handle) {
        return OverlayError::INVALID_PARAMETER;
    }
    view.write(OverlayView { texture: Texture { handle: std::ptr::null_mut(), ..old.texture }, ..old });
    OverlayError::NONE
}

/// Programs can send events to their own overlays.
pub fn post_overlay_event(program: &Program, handle: u64, event: In<Event>) {
    let Some(event) = event.read() else { return };
    match own::find(program, handle) {
        Ok(own) => program.events.add(event.kind, event.device, own.id(), event.data),
        Err(code) => tracing::warn!(code = code.0, kind = event.kind, "events can't be sent to this overlay"),
    }
}

/// Whether [`acquire_overlay_view`] would work.
pub fn is_viewing_permitted(program: &Program, handle: u64) -> bool {
    own::find(program, handle).is_ok()
}
