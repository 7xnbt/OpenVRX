//! The methods of `IVROverlayView`, which deal with the same overlays.

#[cfg(windows)]
mod textures;
#[cfg(not(windows))]
#[path = "views/no_textures.rs"]
mod textures;

pub use self::textures::acquire_overlay_view;
use self::textures::let_go;
use super::{own, OverlayError};
use crate::abi::{In, Out};
use crate::program::Program;
use crate::types::overlay::OverlayView;
use crate::types::{Event, Texture};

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
    cfg!(windows) && own::find(program, handle).is_ok()
}
