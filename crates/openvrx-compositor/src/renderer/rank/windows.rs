//! With the scheduler of Windows.

use super::NOT_FIRST;
use crate::gpu::{AdapterChoice, Gpu, Rank};

/// Open a graphics card for the compositor.
pub fn open(choice: AdapterChoice, debug: bool) -> windows::core::Result<Gpu> {
    Gpu::new(choice, debug)
}

/// Put the compositor's work first on the graphics card, and say so if that
/// doesn't work.
pub fn report_device(gpu: &Gpu) {
    if let Err(error) = gpu.go_first() {
        tracing::warn!("the compositor's device can't go before others on the graphics card: {error}");
    }
    report(Rank::High);
}

/// There is no panel any more that needs the highest rank.  Comes before a
/// driver is asked for anything, which may set up a video encoder.
pub fn lower() {
    if let Err(refused) = Rank::High.take() {
        // Said already when the device was made.
        tracing::debug!("no rank on the graphics card: {refused}");
    }
}

/// Take a rank on the graphics card, and say which one it became.
pub fn report(wanted: Rank) {
    match wanted.take() {
        Ok(rank) => tracing::info!(?rank, "the graphics card runs the compositor's work before that of programs"),
        Err(refused) => tracing::warn!("the compositor's work may wait behind that of programs on the graphics card ({refused}); {NOT_FIRST}"),
    }
}
