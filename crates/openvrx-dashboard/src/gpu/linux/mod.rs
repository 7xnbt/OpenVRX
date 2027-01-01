//! With Vulkan, through `openvrx-vulkan`.
//!
//! What is drawn goes to the graphics card with [`Gpu::flush`], and whatever went
//! wrong until then comes out there too.

mod canvas;
mod painter;
mod shaders;

use std::ffi::CStr;
use std::sync::Arc;

use openvrx_vulkan::ash::{khr, vk};
use openvrx_vulkan::{
    Blend, CardChoice, Context, Device, DeviceRequest, Error, Instance, InstanceRequest, Marks, Program, ProgramRequest, Shader, TargetKind,
    Vertices,
};

#[cfg(test)]
pub use canvas::testing;
pub use canvas::{Canvas, Target};
pub use painter::Painter;

use super::Adapter;

/// How a canvas stores colours: as they are.
const PLAIN: vk::Format = vk::Format::R8G8B8A8_UNORM;
/// The same bytes for whoever wants light.
const GAMMA: vk::Format = vk::Format::R8G8B8A8_SRGB;

/// The compositor's textures come as files.
const TO_SHARE: &[&CStr] = &[khr::external_memory_fd::NAME];

/// Vulkan failed.
#[derive(Debug, Clone, thiserror::Error)]
#[error("Vulkan can't draw the dashboard: {0}")]
pub struct GpuError(#[from] pub openvrx_vulkan::Error);

impl GpuError {
    /// The device is gone.
    pub(crate) fn lost() -> Self {
        Self(Error::Vulkan { what: "going on", result: vk::Result::ERROR_DEVICE_LOST })
    }
}

/// A device with everything that painting needs.  Used by one thread.
pub struct Gpu {
    /// What draws, on a device of its own.
    pub context: Arc<Context>,
    to_linear: Arc<Program>,
}

/// A program that draws colours over a target of one kind, ready to be used.
fn program(
    context: &Context,
    [vertex, pixel]: [(&str, &[u8]); 2],
    blend: Blend,
    vertices: Option<Vertices<'_>>,
    format: vk::Format,
) -> Result<Arc<Program>, GpuError> {
    let shader = |(entry, code): (&str, &[u8])| Shader::new(context.device(), code, entry);
    let program = context.program(ProgramRequest {
        name: pixel.0,
        vertex: shader(vertex)?,
        pixel: Some(shader(pixel)?),
        blend,
        depth: None,
        marks: Marks::Ignored,
        vertices,
        strip: false,
    });
    program.prepare(TargetKind { color: Some(format), depth: None, samples: 1 })?;
    Ok(program)
}

impl Gpu {
    /// Create a device.
    pub fn new(adapter: Adapter) -> Result<Self, GpuError> {
        let choice = match adapter {
            Adapter::Luid(number) => CardChoice::Number(number),
            Adapter::Software => CardChoice::Software,
        };
        let instance = Instance::new(&InstanceRequest { name: c"OpenVRX dashboard", ..Default::default() })?;
        let device = Device::open(&instance, choice, &DeviceRequest { needed: TO_SHARE, ..Default::default() })?;
        let context = Context::new(&device)?;
        let to_linear = program(&context, [shaders::FULL_VERTEX, shaders::TO_LINEAR_PIXEL], Blend::Replace, None, GAMMA)?;
        Ok(Self { context, to_linear })
    }

    /// Number of its card, which has the place of the LUID on Windows.
    pub fn luid(&self) -> u64 {
        self.context.device().card().number
    }

    /// False once the device is gone: the driver crashed, or the card was
    /// removed.  Everything made with it is useless then.
    pub fn is_alive(&self) -> bool {
        !self.context.device().is_lost()
    }

    /// Whether `error` means that the device is gone.
    pub fn is_lost(error: &GpuError) -> bool {
        error.0.is_lost()
    }

    /// Convert a finished canvas into a shared texture, with all its mip
    /// levels.
    pub fn publish(&self, canvas: &Canvas, target: &Target) {
        let ([width, height], context) = (target.size(), &self.context);
        context.target(Some(target.view()), None, [0.0, 0.0, width as f32, height as f32]);
        context.use_program(&self.to_linear);
        context.image(0, Some(canvas.view()));
        context.draw(3, 1);
        context.image(0, None);
        // The texture itself says that it is encoded, so light is averaged.
        context.make_mips(target.image());
    }

    /// Hand everything that was drawn to the card.
    pub fn flush(&self) -> Result<(), GpuError> {
        self.context.flush()?;
        Ok(())
    }
}
