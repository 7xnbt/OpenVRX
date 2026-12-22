//! `IVROverlayView`: overlays as textures, for programs that show them
//! somewhere else.
//!
//! A program can look at its own.  The runtime hands the pictures of others
//! to nobody but the compositor, so for those the answer is that it isn't
//! permitted.

use super::overlay::views;
use crate::abi::{method, Method};

/// The methods.
pub const METHODS: &[Method] = &[
    method("AcquireOverlayView", views::acquire_overlay_view),
    method("ReleaseOverlayView", views::release_overlay_view),
    method("PostOverlayEvent", views::post_overlay_event),
    method("IsViewingPermitted", views::is_viewing_permitted),
];
