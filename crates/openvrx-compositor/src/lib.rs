//! The VR compositor: it turns what programs submit, the overlays, the
//! surroundings, the boundary and the controllers into the picture of the
//! connected headset, at every refresh.
//!
//! * [`api`] is what the session manager asks of a compositor,
//! * [`gpu`] has the Direct3D 11 device, and the textures and fences that are
//!   shared with programs,
//! * `headless` (feature `testing`) is a compositor that draws nothing, for the
//!   tests of everything around it,
//! * [`timing`] knows when the display refreshes,
//! * [`reprojection`] is the maths of showing an image to a head that has moved
//!   since it was drawn, and
//! * [`lens`] builds the meshes that undo what the lenses do to the picture.
//!
//! The compositor that draws is in `renderer` (feature `renderer`).  Crates that
//! only need the interface build without it.  It needs Windows; on Linux there is
//! no picture yet, and none on macOS.

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub mod api;
#[cfg(windows)]
pub mod gpu;
#[cfg(all(target_os = "linux", any(test, feature = "testing")))]
#[path = "gpu/linux.rs"]
pub mod gpu;
#[cfg(all(any(windows, target_os = "linux"), any(test, feature = "testing")))]
pub mod headless;
#[cfg(any(all(windows, any(test, feature = "testing", feature = "renderer")), all(target_os = "linux", any(test, feature = "testing"))))]
mod ledger;
pub mod lens;
#[cfg(all(windows, feature = "renderer"))]
pub mod renderer;
pub mod reprojection;
pub mod timing;
