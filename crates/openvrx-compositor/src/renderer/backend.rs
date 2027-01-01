//! What the renderer draws with, under names of its own: Direct3D 11 on Windows,
//! Vulkan (`openvrx_vulkan`) on Linux.
//!
//! On Windows every name here is a type of Direct3D itself, so nothing is
//! between the drawing code and the driver.  On Linux they are what fits best:
//!
//! | here            | Windows                    | Linux                        |
//! |-----------------|----------------------------|------------------------------|
//! | [`Texture`]     | `ID3D11Texture2D`          | `Arc<Image>`                 |
//! | [`TargetView`]  | `ID3D11RenderTargetView`   | `View`                       |
//! | [`DepthView`]   | `ID3D11DepthStencilView`   | `View`                       |
//! | [`ImageView`]   | `ID3D11ShaderResourceView` | `View`                       |
//! | [`Format`]      | `DXGI_FORMAT`              | `vk::Format`                 |
//! | [`Bind`]        | `D3D11_BIND_*`             | `ImageUsageFlags`            |
//! | [`Error`]       | `windows::core::Error`     | `openvrx_vulkan::Error`      |
//!
//! Code that uses only these, and the tools of [`super::paint::tools`], is the
//! same for both.  What needs more has a `windows.rs` and a `linux.rs` beside it.
//!
//! One thing differs and has to be thought of: Direct3D reports most mistakes at
//! once, while with Vulkan drawing never fails; the first thing that went wrong
//! comes out when the work is handed over ([`hand_over`]).

#[cfg_attr(windows, path = "backend/windows.rs")]
#[cfg_attr(target_os = "linux", path = "backend/linux.rs")]
mod system;

pub use system::*;
