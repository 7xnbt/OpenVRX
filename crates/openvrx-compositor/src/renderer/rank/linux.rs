//! With what Vulkan's driver allows.

use super::NOT_FIRST;
use crate::gpu::{AdapterChoice, Gpu, GpuRequest, Rank};
use crate::renderer::backend;
use crate::renderer::output::{OF_DEVICE, OF_INSTANCE};

/// Open a graphics card for the compositor, with what displays need and the
/// highest rank that the driver gives.
pub fn open(choice: AdapterChoice, debug: bool) -> backend::Result<Gpu> {
    Gpu::open(choice, &GpuRequest { debug, first: true, of_instance: OF_INSTANCE, of_device: OF_DEVICE })
}

/// Say which rank a device has got.
pub fn report_device(gpu: &Gpu) {
    match gpu.rank() {
        Rank::Usual => tracing::warn!(
            "the compositor's work may wait behind that of programs on the graphics card, because its driver gives nobody a rank or not to this \
             user; {NOT_FIRST}"
        ),
        rank => tracing::info!(?rank, "the graphics card runs the compositor's work before that of programs"),
    }
}

/// The device keeps its rank as long as it exists.
pub fn lower() {}

/// The device has the highest rank already that it can get.
pub fn report(_wanted: Rank) {}
