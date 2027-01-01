//! A small, safe layer over Vulkan for the parts of OpenVRX that draw on Linux:
//! the compositor, the dashboard and the libraries inside programs.
//!
//! It follows how Direct3D 11 is used on Windows, so that the drawing code above
//! it can be the same: things are reference counted, a [`Context`] draws at once
//! as far as its user can tell, and images are brought into the right state by
//! themselves.
//!
//! ```no_run
//! use ash::vk;
//! use openvrx_vulkan::{CardChoice, Context, Device, DeviceRequest, Image, ImageRequest, Instance, InstanceRequest, Place};
//!
//! # fn main() -> openvrx_vulkan::Result<()> {
//! let instance = Instance::new(&InstanceRequest { name: c"example", ..Default::default() })?;
//! let device = Device::open(&instance, CardChoice::Fastest, &DeviceRequest::default())?;
//! let context = Context::new(&device)?;
//! let usage = vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC;
//! let image = Image::new(&device, &ImageRequest::new([64, 64], vk::Format::R8G8B8A8_UNORM, usage))?;
//! context.fill(&image, [1.0, 0.0, 0.0, 1.0]);
//! assert_eq!(context.read(&image, Place::default(), [1, 1])?, [255, 0, 0, 255]);
//! # Ok(())
//! # }
//! ```
//!
//! What it needs: Vulkan 1.1 with `VK_KHR_dynamic_rendering` (part of 1.3) to
//! draw, and `VK_KHR_external_memory_fd` to share images with other processes.
//! Everything else is taken when it is there.
//!
//! The crate itself knows nothing of Linux except for [`share`] and
//! [`announcer`].  It builds and draws on Windows too, where nothing uses it but
//! its tests: Khronos' validation layer and real graphics cards are there.

#[cfg(target_os = "linux")]
pub mod announcer;
pub mod buffer;
pub mod card;
pub mod clock;
pub mod context;
pub mod device;
pub mod error;
pub mod formats;
pub mod image;
pub mod instance;
pub mod program;
#[cfg(target_os = "linux")]
pub mod share;

pub use ash;
pub use buffer::{Buffer, Reach};
pub use card::{Card, CardChoice, DeviceFile, Kind};
pub use clock::Clock;
pub use context::{Context, Place, Reading, Submit, Written};
pub use device::{Device, DeviceRequest, Rank};
pub use error::{Error, Result, Tried};
pub use image::{Image, ImageRequest, Use, View, ViewRequest};
pub use instance::{Instance, InstanceRequest};
pub use program::{Blend, Edge, Marks, Program, ProgramRequest, Sampler, SamplerRequest, Shader, TargetKind, Vertices};
