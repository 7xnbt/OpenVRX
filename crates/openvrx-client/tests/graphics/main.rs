//! Programs of every graphics API against a whole runtime.
//!
//! Each of them opens the compositor's textures, draws into them or copies
//! its own ones, and signals the fence; then the colours are read back on
//! the compositor's side.  The APIs' own validation runs along where it is
//! installed, and what it finds wrong fails the test.
//!
//! An API that this computer doesn't have is left out with a message.  The
//! same goes for Vulkan and OpenGL without a real graphics card: Microsoft's
//! software renderer, which the Direct3D tests use as well, can't share
//! textures with them.  On Linux there is only Vulkan, and Mesa's software
//! renderer does.

mod checks;
#[cfg(windows)]
mod d3d11;
#[cfg(windows)]
mod d3d12;
#[cfg(windows)]
mod messages;
#[cfg(windows)]
mod opengl;
mod pixels;
mod stage;
mod vulkan;

#[cfg(windows)]
use openvrx_compositor::gpu::AdapterChoice;

/// Say why a test did nothing.
fn skipped(why: &str) {
    eprintln!("skipped: {why}");
}

/// Run a Direct3D test on Microsoft's software renderer, which every Windows
/// has, and on the first graphics card.
#[cfg(windows)]
fn on_both_adapters(key: &str, test: impl Fn(&stage::Stage, AdapterChoice)) {
    for (kind, adapter) in [("software", AdapterChoice::Software), ("card", AdapterChoice::First)] {
        let stage = stage::Stage::open(&format!("{key}.{kind}"), adapter);
        test(&stage, adapter);
    }
}
