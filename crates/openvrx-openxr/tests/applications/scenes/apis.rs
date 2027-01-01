//! The drawing scenes with every graphics API.

use openvrx_compositor::gpu::AdapterChoice;
use openvrx_sessions::testing::TestOptions;

use super::{drawing, swapchains};
use crate::host::{play, Setup};
use crate::painter::Drawing;

/// Windows' software renderer has neither Vulkan nor OpenGL that could share
/// textures with it.  Mesa's on Linux is Vulkan.
#[cfg(windows)]
pub const CARD: AdapterChoice = AdapterChoice::First;
/// Mesa's software renderer.
#[cfg(not(windows))]
pub const CARD: AdapterChoice = AdapterChoice::Software;

/// A runtime whose compositor uses this graphics card.
fn on(adapter: AdapterChoice) -> Setup {
    Setup { runtime: TestOptions { adapter, ..Default::default() }, ..Default::default() }
}

/// The scenes that concern what an API does differently from others.
macro_rules! scenes_with {
    ($api:ident, $drawing:expr, $adapter:expr) => {
        mod $api {
            use super::*;

            #[test]
            fn both_eyes_arrive() {
                play(on($adapter), |world| drawing::both_eyes(world, $drawing));
            }

            #[test]
            fn parts_of_images_arrive() {
                play(on($adapter), |world| drawing::parts_of_images(world, $drawing));
            }

            #[test]
            fn depth_arrives() {
                play(on($adapter), |world| drawing::depth(world, $drawing));
            }

            #[test]
            fn every_format_shows_the_same_colour() {
                play(on($adapter), |world| swapchains::every_format(world, $drawing));
            }

            #[test]
            fn images_have_slices_and_levels() {
                play(on($adapter), |world| swapchains::slices_and_levels(world, $drawing));
            }
        }
    };
}

#[cfg(windows)]
scenes_with!(direct3d_11, Drawing::Direct3D11, AdapterChoice::Software);
#[cfg(windows)]
scenes_with!(direct3d_11_on_a_card, Drawing::Direct3D11, AdapterChoice::First);
#[cfg(windows)]
scenes_with!(direct3d_12, Drawing::Direct3D12, AdapterChoice::Software);
#[cfg(windows)]
scenes_with!(direct3d_12_on_a_card, Drawing::Direct3D12, AdapterChoice::First);
scenes_with!(vulkan, Drawing::Vulkan, CARD);
scenes_with!(vulkan_2, Drawing::Vulkan2, CARD);
#[cfg(windows)]
scenes_with!(opengl, Drawing::OpenGl, AdapterChoice::First);
